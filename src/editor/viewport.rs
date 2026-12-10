use glam::{Mat4, Quat, Vec3};

use crate::camera::Camera;
use crate::math::Transform;
use crate::scene::{LocalLight, LocalLightKind, ObjectComponent, ObjectId, World};

use super::SceneEdit;
use super::SceneSelection;
use super::selection::{selected_parent_world_matrix, selected_transform};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum GizmoMode {
    Move,
    Rotate,
    Scale,
}

#[derive(Clone)]
pub(super) struct GizmoDrag {
    pub(super) mode: GizmoMode,
    pub(super) axis: usize,
    pub(super) screen_direction: egui::Vec2,
    pub(super) world_per_pixel: f32,
    pub(super) last_pointer: egui::Pos2,
    pub(super) accumulated_amount: f32,
    pub(super) rotation_pivot: Option<Vec3>,
    pub(super) initial_selection_transform: Option<(SceneSelection, Transform)>,
    pub(super) initial_multi_transforms: Vec<(ObjectId, Transform)>,
}

#[derive(Clone, Copy)]
pub(super) struct MarqueeSelection {
    pub(super) start: egui::Pos2,
    pub(super) end: egui::Pos2,
}

#[derive(Clone)]
pub(super) struct MultiDrag {
    pub(super) start_pointer: egui::Pos2,
    pub(super) world_right: Vec3,
    pub(super) world_up: Vec3,
    pub(super) world_per_pixel: f32,
    pub(super) initial_transforms: Vec<(ObjectId, Transform)>,
}

pub(super) fn project_to_screen(
    position: Vec3,
    view_projection: Mat4,
    screen_rect: egui::Rect,
) -> Option<egui::Pos2> {
    let clip = view_projection * position.extend(1.0);
    if !clip.is_finite() || clip.w <= 0.0 || clip.z < 0.0 || clip.z > clip.w {
        return None;
    }
    let ndc = clip.truncate().truncate() / clip.w;
    if !ndc.is_finite() {
        return None;
    }
    Some(egui::pos2(
        screen_rect.left() + (ndc.x + 1.0) * 0.5 * screen_rect.width(),
        screen_rect.top() + (1.0 - ndc.y) * 0.5 * screen_rect.height(),
    ))
}

fn collider_wireframe_segments(world_matrix: Mat4, component: ObjectComponent) -> Vec<[Vec3; 2]> {
    let axis_x = world_matrix.x_axis.truncate();
    let axis_y = world_matrix.y_axis.truncate();
    let axis_z = world_matrix.z_axis.truncate();
    let mut segments = Vec::new();
    match component {
        ObjectComponent::BoxCollider {
            center,
            half_extents,
        } => {
            let center = world_matrix.transform_point3(Vec3::from_array(center));
            let local_half_extents = Vec3::from_array(half_extents);
            let half_extents = Vec3::new(
                axis_x.x.abs() * local_half_extents.x
                    + axis_y.x.abs() * local_half_extents.y
                    + axis_z.x.abs() * local_half_extents.z,
                axis_x.y.abs() * local_half_extents.x
                    + axis_y.y.abs() * local_half_extents.y
                    + axis_z.y.abs() * local_half_extents.z,
                axis_x.z.abs() * local_half_extents.x
                    + axis_y.z.abs() * local_half_extents.y
                    + axis_z.z.abs() * local_half_extents.z,
            );
            let corners = (0..8)
                .map(|index| {
                    center
                        + Vec3::new(
                            if index & 1 == 0 { -1.0 } else { 1.0 } * half_extents.x,
                            if index & 2 == 0 { -1.0 } else { 1.0 } * half_extents.y,
                            if index & 4 == 0 { -1.0 } else { 1.0 } * half_extents.z,
                        )
                })
                .collect::<Vec<_>>();
            for index in 0..8 {
                for bit in [1, 2, 4] {
                    if index & bit == 0 {
                        segments.push([corners[index], corners[index | bit]]);
                    }
                }
            }
        }
        ObjectComponent::SphereCollider { center, radius } => {
            let center = world_matrix.transform_point3(Vec3::from_array(center));
            let radius = radius * axis_x.length().max(axis_y.length()).max(axis_z.length());
            append_circle_segments(&mut segments, center, Vec3::X, Vec3::Y, radius);
            append_circle_segments(&mut segments, center, Vec3::X, Vec3::Z, radius);
            append_circle_segments(&mut segments, center, Vec3::Y, Vec3::Z, radius);
        }
        ObjectComponent::CapsuleCollider {
            center,
            radius,
            half_height,
        } => {
            let center = world_matrix.transform_point3(Vec3::from_array(center));
            let vertical_axis = axis_y.normalize_or_zero();
            if vertical_axis.length_squared() <= f32::EPSILON
                || vertical_axis.x.abs() > 1e-4
                || vertical_axis.z.abs() > 1e-4
            {
                return segments;
            }
            let radius = radius * axis_x.length().max(axis_z.length());
            let half_height = half_height * axis_y.length();
            if half_height <= f32::EPSILON {
                append_circle_segments(&mut segments, center, Vec3::X, Vec3::Y, radius);
                append_circle_segments(&mut segments, center, Vec3::X, Vec3::Z, radius);
                append_circle_segments(&mut segments, center, Vec3::Y, Vec3::Z, radius);
                return segments;
            }
            for y in [-half_height, 0.0, half_height] {
                append_circle_segments(
                    &mut segments,
                    center + Vec3::Y * y,
                    Vec3::X,
                    Vec3::Z,
                    radius,
                );
            }
            for side in 0..8 {
                let angle = std::f32::consts::TAU * side as f32 / 8.0;
                let radial = Vec3::new(angle.cos(), 0.0, angle.sin()) * radius;
                let lower_center = center - Vec3::Y * half_height;
                let mut previous = lower_center - Vec3::Y * radius;
                for step in 1..=8 {
                    let angle = -std::f32::consts::FRAC_PI_2
                        + std::f32::consts::FRAC_PI_2 * step as f32 / 8.0;
                    let point =
                        lower_center + radial * angle.cos() + Vec3::Y * (radius * angle.sin());
                    segments.push([previous, point]);
                    previous = point;
                }
                segments.push([
                    center - Vec3::Y * half_height + radial,
                    center + Vec3::Y * half_height + radial,
                ]);
                let upper_center = center + Vec3::Y * half_height;
                previous = upper_center + radial;
                for step in 1..=8 {
                    let angle = std::f32::consts::FRAC_PI_2 * step as f32 / 8.0;
                    let point =
                        upper_center + radial * angle.cos() + Vec3::Y * (radius * angle.sin());
                    segments.push([previous, point]);
                    previous = point;
                }
            }
        }
        _ => {}
    }
    segments
}

fn append_circle_segments(
    segments: &mut Vec<[Vec3; 2]>,
    center: Vec3,
    axis_u: Vec3,
    axis_v: Vec3,
    radius: f32,
) {
    const CIRCLE_SEGMENTS: usize = 24;
    for index in 0..CIRCLE_SEGMENTS {
        let angle_a = std::f32::consts::TAU * index as f32 / CIRCLE_SEGMENTS as f32;
        let angle_b = std::f32::consts::TAU * (index + 1) as f32 / CIRCLE_SEGMENTS as f32;
        let point = |angle: f32| center + (axis_u * angle.cos() + axis_v * angle.sin()) * radius;
        segments.push([point(angle_a), point(angle_b)]);
    }
}

fn paint_selected_colliders(
    ui: &egui::Ui,
    viewport_rect: egui::Rect,
    screen_rect: egui::Rect,
    camera: &Camera,
    world: &World,
    selected: Option<SceneSelection>,
) {
    let (world_matrix, components) = match selected {
        Some(SceneSelection::Model(id)) => {
            let Some(components) = world.model_group_components(id) else {
                return;
            };
            (world.model_group_world_matrix(id), components)
        }
        Some(SceneSelection::Part(id) | SceneSelection::Object(id)) => {
            let Some(object) = world.get_object(id) else {
                return;
            };
            (world.group_model_matrix(object), object.components())
        }
        Some(SceneSelection::Light(_)) | None => return,
    };
    let view_projection = camera.build_view_projection_matrix();
    let painter = ui.painter().with_clip_rect(viewport_rect);
    let stroke = egui::Stroke::new(1.5_f32, egui::Color32::from_rgb(40, 225, 255));
    for component in components.iter().cloned() {
        for [start, end] in collider_wireframe_segments(world_matrix, component) {
            if let (Some(start), Some(end)) = (
                project_to_screen(start, view_projection, screen_rect),
                project_to_screen(end, view_projection, screen_rect),
            ) {
                painter.line_segment([start, end], stroke);
            }
        }
    }
}

pub(super) fn axis_vector(axis: usize) -> Vec3 {
    match axis {
        0 => Vec3::X,
        1 => Vec3::Y,
        _ => Vec3::Z,
    }
}

pub(super) fn gizmo_axis_increment(
    previous_pointer: egui::Pos2,
    pointer: egui::Pos2,
    screen_direction: egui::Vec2,
    world_per_pixel: f32,
) -> f32 {
    let screen_delta = pointer - previous_pointer;
    let amount = screen_delta.dot(screen_direction) * world_per_pixel;
    if amount.is_finite() { amount } else { 0.0 }
}

pub(super) fn rotate_object_transform_around_pivot(
    world: &World,
    object_id: ObjectId,
    initial_transform: Transform,
    pivot: Vec3,
    world_rotation: Quat,
) -> Option<Transform> {
    let parent_matrix =
        selected_parent_world_matrix(world, Some(SceneSelection::Object(object_id)));
    let determinant = parent_matrix.determinant();
    if !determinant.is_finite() || determinant.abs() <= f32::EPSILON {
        return None;
    }

    let (_, parent_rotation, _) = parent_matrix.to_scale_rotation_translation();
    let inverse_parent = parent_matrix.inverse();
    let world_position = parent_matrix.transform_point3(initial_transform.position);
    let rotated_world_position = pivot + world_rotation * (world_position - pivot);
    let local_position = inverse_parent.transform_point3(rotated_world_position);
    let local_rotation =
        parent_rotation.inverse() * world_rotation * parent_rotation * initial_transform.rotation;
    if !local_position.is_finite() || !local_rotation.is_finite() {
        return None;
    }

    Some(Transform {
        position: local_position,
        rotation: local_rotation.normalize(),
        scale: initial_transform.scale,
    })
}

pub(super) fn rotation_ring_basis(axis: usize) -> (Vec3, Vec3) {
    match axis {
        0 => (Vec3::Y, Vec3::Z),
        1 => (Vec3::Z, Vec3::X),
        _ => (Vec3::X, Vec3::Y),
    }
}

fn selected_world_position(world: &World, selected: Option<SceneSelection>) -> Option<Vec3> {
    match selected {
        Some(SceneSelection::Model(id)) => world.model_group(id).map(|_| {
            world
                .model_group_world_matrix(id)
                .transform_point3(Vec3::ZERO)
        }),
        Some(SceneSelection::Part(id) | SceneSelection::Object(id)) => {
            world.get_object(id).map(|object| {
                world
                    .group_model_matrix(object)
                    .transform_point3(Vec3::ZERO)
            })
        }
        Some(SceneSelection::Light(index)) => world.local_light_world_position(index),
        None => None,
    }
}

pub(super) fn multi_selection_world_position(world: &World, ids: &[ObjectId]) -> Option<Vec3> {
    let mut sum = Vec3::ZERO;
    let mut count = 0;
    for id in ids {
        let Some(object) = world.get_object(*id) else {
            continue;
        };
        sum += world
            .group_model_matrix(object)
            .transform_point3(Vec3::ZERO);
        count += 1;
    }
    (count > 0).then(|| sum / count as f32)
}

pub(super) fn gizmo_world_position(
    world: &World,
    selected: Option<SceneSelection>,
    ids: &[ObjectId],
) -> Option<Vec3> {
    if ids.len() > 1 {
        multi_selection_world_position(world, ids)
    } else {
        selected_world_position(world, selected)
    }
}

pub(super) const LOCAL_LIGHT_ICON_PICK_RADIUS: f32 = 12.0;

pub(super) fn pick_local_light_icon(
    pointer: egui::Pos2,
    viewport_rect: egui::Rect,
    screen_rect: egui::Rect,
    camera: &Camera,
    world: &World,
) -> Option<usize> {
    let view_projection = camera.build_view_projection_matrix();
    world
        .local_lights()
        .iter()
        .enumerate()
        .filter_map(|(index, _)| {
            let position = world.local_light_world_position(index)?;
            let center = project_to_screen(position, view_projection, screen_rect)?;
            if !viewport_rect.contains(center) {
                return None;
            }
            let distance_squared = pointer.distance_sq(center);
            (distance_squared <= LOCAL_LIGHT_ICON_PICK_RADIUS.powi(2)).then_some((
                index,
                distance_squared,
                camera.eye.distance_squared(position),
            ))
        })
        .min_by(|left, right| {
            left.1
                .total_cmp(&right.1)
                .then_with(|| left.2.total_cmp(&right.2))
        })
        .map(|(index, _, _)| index)
}

pub(super) fn pick_scene_object(
    pointer: egui::Pos2,
    screen_rect: egui::Rect,
    camera: &Camera,
    world: &World,
) -> Option<SceneSelection> {
    let view_projection = camera.build_view_projection_matrix();
    world
        .objects()
        .iter()
        .enumerate()
        .filter_map(|(index, object)| {
            let model_matrix = world.group_model_matrix(object);
            let position = model_matrix.transform_point3(Vec3::ZERO);
            let screen = project_to_screen(position, view_projection, screen_rect)?;
            let distance_squared = screen.distance_sq(pointer);
            let world_scale = model_matrix
                .to_scale_rotation_translation()
                .0
                .abs()
                .max_element();
            let radius = (screen_rect.height() * 1.207 * world_scale
                / camera.eye.distance(position).max(0.1))
            .clamp(18.0, 120.0);
            (distance_squared <= radius * radius)
                .then(|| world.object_id_at(index))
                .flatten()
                .map(|id| (distance_squared, SceneSelection::Part(id)))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, selection)| selection)
}

pub(super) fn object_id(selection: SceneSelection) -> Option<ObjectId> {
    match selection {
        SceneSelection::Part(id) | SceneSelection::Object(id) => Some(id),
        SceneSelection::Model(_) | SceneSelection::Light(_) => None,
    }
}

pub(super) fn normalized_selection_rect(start: egui::Pos2, end: egui::Pos2) -> egui::Rect {
    egui::Rect::from_two_pos(start, end)
}

pub(super) fn marquee_scene_objects(
    rect: egui::Rect,
    screen_rect: egui::Rect,
    camera: &Camera,
    world: &World,
) -> Vec<ObjectId> {
    let view_projection = camera.build_view_projection_matrix();
    world
        .objects()
        .iter()
        .enumerate()
        .filter_map(|(index, object)| {
            let model_matrix = world.group_model_matrix(object);
            let position = model_matrix.transform_point3(Vec3::ZERO);
            let screen = project_to_screen(position, view_projection, screen_rect)?;
            rect.contains(screen)
                .then(|| world.object_id_at(index))
                .flatten()
        })
        .collect()
}

pub(super) fn distance_to_segment(point: egui::Pos2, start: egui::Pos2, end: egui::Pos2) -> f32 {
    let segment = end - start;
    let length_squared = segment.length_sq();
    if length_squared <= f32::EPSILON {
        return point.distance(start);
    }
    let t = ((point - start).dot(segment) / length_squared).clamp(0.0, 1.0);
    point.distance(start + segment * t)
}

pub(super) fn rotation_ring_points(
    position: Vec3,
    axis: usize,
    radius: f32,
    view_projection: Mat4,
    screen_rect: egui::Rect,
) -> Option<Vec<egui::Pos2>> {
    let (u, v) = rotation_ring_basis(axis);
    (0..=96)
        .map(|step| {
            let angle = std::f32::consts::TAU * step as f32 / 96.0;
            let point = position + (u * angle.cos() + v * angle.sin()) * radius;
            project_to_screen(point, view_projection, screen_rect)
        })
        .collect()
}

pub(super) fn drag_local_light(
    world: &World,
    lights: &mut [LocalLight],
    index: usize,
    mode: GizmoMode,
    axis: usize,
    amount: f32,
) -> bool {
    if amount == 0.0 {
        return false;
    }
    let Some(light) = lights.get_mut(index) else {
        return false;
    };
    let parent_matrix = light.parent().map_or(Mat4::IDENTITY, |parent| {
        world.model_group_world_matrix(parent)
    });
    let determinant = parent_matrix.determinant();
    if !determinant.is_finite() || determinant.abs() <= f32::EPSILON {
        return false;
    }
    let inverse_parent = parent_matrix.inverse();
    match mode {
        GizmoMode::Move => {
            let local_delta = inverse_parent.transform_vector3(axis_vector(axis) * amount);
            if !local_delta.is_finite() {
                return false;
            }
            let position = Vec3::from_array(light.position) + local_delta;
            if !position.is_finite() {
                return false;
            }
            light.position = position.to_array();
            true
        }
        GizmoMode::Rotate => {
            let direction = parent_matrix
                .transform_vector3(Vec3::from_array(light.direction))
                .normalize_or_zero();
            let rotated = Quat::from_axis_angle(axis_vector(axis), amount) * direction;
            let local_direction = inverse_parent
                .transform_vector3(rotated)
                .normalize_or_zero();
            if !local_direction.is_finite() || local_direction.length_squared() <= f32::EPSILON {
                return false;
            }
            light.direction = local_direction.to_array();
            true
        }
        GizmoMode::Scale => {
            light.range = (light.range + amount).clamp(0.1, 1000.0);
            true
        }
    }
}

pub(super) fn paint_local_light_icons(
    ui: &egui::Ui,
    viewport_rect: egui::Rect,
    screen_rect: egui::Rect,
    camera: &Camera,
    world: &World,
    selected: Option<SceneSelection>,
    pointer: Option<egui::Pos2>,
) {
    let view_projection = camera.build_view_projection_matrix();
    let painter = ui.painter().with_clip_rect(viewport_rect);
    for (index, light) in world.local_lights().iter().enumerate() {
        let Some(position) = world.local_light_world_position(index) else {
            continue;
        };
        let Some(center) = project_to_screen(position, view_projection, screen_rect) else {
            continue;
        };
        if !viewport_rect.contains(center) {
            continue;
        }

        let selected_light = selected == Some(SceneSelection::Light(index));
        let hovered = pointer.is_some_and(|pointer| {
            viewport_rect.contains(pointer)
                && pointer.distance_sq(center) <= (LOCAL_LIGHT_ICON_PICK_RADIUS + 2.0).powi(2)
        });
        let icon_rgb = if light.enabled {
            [
                (light.color[0] * 255.0).round() as u8,
                (light.color[1] * 255.0).round() as u8,
                (light.color[2] * 255.0).round() as u8,
            ]
        } else {
            [130, 130, 130]
        };
        let color = egui::Color32::from_rgba_unmultiplied(
            icon_rgb[0],
            icon_rgb[1],
            icon_rgb[2],
            if light.enabled { 190 } else { 125 },
        );

        if light.kind == LocalLightKind::Spot
            && let Some(direction) = world.local_light_world_direction(index)
        {
            let world_length = camera.eye.distance(position).max(0.1) * 0.828_427 * 42.0
                / screen_rect.height().max(1.0);
            if let Some(direction_end) = project_to_screen(
                position + direction * world_length,
                view_projection,
                screen_rect,
            ) {
                let projected_direction = direction_end - center;
                if projected_direction.length_sq() > 1.0 {
                    let axis = projected_direction.normalized();
                    let side = egui::vec2(-axis.y, axis.x);
                    let base_center = center + axis * 6.0;
                    let tip = center + axis * 30.0;
                    let base_width = side * 4.0;
                    let tip_width = side * 9.0;
                    let fill = egui::Color32::from_rgba_unmultiplied(
                        icon_rgb[0],
                        icon_rgb[1],
                        icon_rgb[2],
                        if light.enabled { 36 } else { 22 },
                    );
                    painter.add(egui::Shape::convex_polygon(
                        vec![
                            base_center - base_width,
                            tip - tip_width,
                            tip + tip_width,
                            base_center + base_width,
                        ],
                        fill,
                        egui::Stroke::new(
                            1.0_f32,
                            egui::Color32::from_rgba_unmultiplied(
                                icon_rgb[0],
                                icon_rgb[1],
                                icon_rgb[2],
                                if light.enabled { 150 } else { 80 },
                            ),
                        ),
                    ));
                }
            }
        }

        if light.kind == LocalLightKind::Point {
            for ray in 0..8 {
                let angle = ray as f32 * std::f32::consts::TAU / 8.0;
                let direction = egui::Vec2::angled(angle);
                painter.line_segment(
                    [center + direction * 8.0, center + direction * 11.0],
                    egui::Stroke::new(1.5_f32, color),
                );
            }
        }
        painter.circle_filled(center, 5.5, color);
        painter.circle_stroke(
            center,
            6.5,
            egui::Stroke::new(
                if selected_light { 2.0_f32 } else { 1.0_f32 },
                if selected_light {
                    egui::Color32::YELLOW
                } else {
                    egui::Color32::from_white_alpha(220)
                },
            ),
        );
        if hovered && !selected_light {
            painter.circle_stroke(
                center,
                10.0,
                egui::Stroke::new(1.5_f32, egui::Color32::from_white_alpha(180)),
            );
        }
        if selected_light || hovered {
            let label_color = if light.enabled {
                egui::Color32::WHITE
            } else {
                egui::Color32::LIGHT_GRAY
            };
            painter.text(
                center + egui::vec2(13.0, 0.0),
                egui::Align2::LEFT_CENTER,
                &light.name,
                egui::FontId::proportional(12.0),
                label_color,
            );
        }
    }
}

#[allow(clippy::too_many_arguments, clippy::collapsible_if)]
pub(super) fn paint_scene_gizmo(
    ui: &egui::Ui,
    viewport_rect: egui::Rect,
    screen_rect: egui::Rect,
    camera: &Camera,
    world: &World,
    local_lights: &mut [LocalLight],
    selected: &mut Option<SceneSelection>,
    multi_selection: &mut Vec<ObjectId>,
    marquee_selection: &mut Option<MarqueeSelection>,
    multi_drag: &mut Option<MultiDrag>,
    mode: GizmoMode,
    drag_state: &mut Option<GizmoDrag>,
) -> Option<SceneEdit> {
    let mut scene_edit = None;
    let context = ui.ctx();
    let pointer = context.input(|input| input.pointer.latest_pos());
    let primary_pressed =
        context.input(|input| input.pointer.button_pressed(egui::PointerButton::Primary));
    let primary_down =
        context.input(|input| input.pointer.button_down(egui::PointerButton::Primary));
    let primary_released =
        context.input(|input| input.pointer.button_released(egui::PointerButton::Primary));
    let union_modifier = context.input(|input| input.modifiers.ctrl || input.modifiers.shift);
    let view_projection = camera.build_view_projection_matrix();
    let pointer_is_in_viewport = pointer.is_some_and(|position| viewport_rect.contains(position));

    paint_selected_colliders(ui, viewport_rect, screen_rect, camera, world, *selected);

    if primary_pressed && pointer_is_in_viewport {
        if let Some(pointer_position) = pointer {
            if let Some(index) =
                pick_local_light_icon(pointer_position, viewport_rect, screen_rect, camera, world)
            {
                *selected = Some(SceneSelection::Light(index));
                *drag_state = None;
            } else {
                let selected_center = gizmo_world_position(world, *selected, multi_selection)
                    .and_then(|position| project_to_screen(position, view_projection, screen_rect));
                let mut hit_axis = None;
                if let Some(center) = selected_center {
                    if mode == GizmoMode::Rotate {
                        if let Some(position) =
                            gizmo_world_position(world, *selected, multi_selection)
                        {
                            let ring_radius =
                                camera.eye.distance(position).max(0.1) * 0.828_427 * 72.0
                                    / screen_rect.height().max(1.0);
                            for axis in 0..3 {
                                let Some(points) = rotation_ring_points(
                                    position,
                                    axis,
                                    ring_radius,
                                    view_projection,
                                    screen_rect,
                                ) else {
                                    continue;
                                };
                                for segment in points.windows(2) {
                                    let tangent = segment[1] - segment[0];
                                    let distance = distance_to_segment(
                                        pointer_position,
                                        segment[0],
                                        segment[1],
                                    );
                                    if distance <= 14.0 {
                                        hit_axis = Some((
                                            axis,
                                            tangent.normalized(),
                                            1.0 / pointer_position.distance(center).max(10.0),
                                        ));
                                        break;
                                    }
                                }
                                if hit_axis.is_some() {
                                    break;
                                }
                            }
                        }
                    } else if let Some(position) =
                        gizmo_world_position(world, *selected, multi_selection)
                    {
                        let world_length =
                            camera.eye.distance(position).max(0.1) * 0.828_427 * 72.0
                                / screen_rect.height().max(1.0);
                        for axis in 0..3 {
                            let direction = axis_vector(axis);
                            let Some(end) = project_to_screen(
                                position + direction * world_length,
                                view_projection,
                                screen_rect,
                            ) else {
                                continue;
                            };
                            let projected_axis = end - center;
                            let projected_length = projected_axis.length();
                            if projected_length < 1.0 {
                                continue;
                            }
                            if pointer_position.distance(center) >= 14.0
                                && distance_to_segment(pointer_position, center, end) <= 10.0
                            {
                                hit_axis = Some((
                                    axis,
                                    projected_axis / projected_length,
                                    world_length / projected_length,
                                ));
                                break;
                            }
                        }
                    }
                }

                if let Some((axis, screen_direction, world_per_pixel)) = hit_axis {
                    let rotation_pivot = (mode == GizmoMode::Rotate)
                        .then(|| gizmo_world_position(world, *selected, multi_selection))
                        .flatten();
                    let initial_selection_transform = (*selected).and_then(|selection| {
                        selected_transform(world, selection)
                            .copied()
                            .map(|transform| (selection, transform))
                    });
                    let initial_multi_transforms = if multi_selection.len() > 1 {
                        multi_selection
                            .iter()
                            .filter_map(|object_id| {
                                world
                                    .get_object(*object_id)
                                    .map(|object| (*object_id, object.transform))
                            })
                            .collect()
                    } else {
                        Vec::new()
                    };
                    *drag_state = Some(GizmoDrag {
                        mode,
                        axis,
                        screen_direction,
                        world_per_pixel,
                        last_pointer: pointer_position,
                        accumulated_amount: 0.0,
                        rotation_pivot,
                        initial_selection_transform,
                        initial_multi_transforms,
                    });
                } else if let Some(selection) =
                    pick_scene_object(pointer_position, screen_rect, camera, world)
                {
                    if let Some(id) = object_id(selection)
                        && multi_selection.len() > 1
                        && multi_selection.contains(&id)
                        && !union_modifier
                    {
                        let forward = Vec3::new(
                            camera.yaw.cos() * camera.pitch.cos(),
                            camera.pitch.sin(),
                            camera.yaw.sin() * camera.pitch.cos(),
                        )
                        .normalize();
                        let right = forward.cross(camera.up).normalize();
                        let up = right.cross(forward).normalize();
                        let center = world
                            .get_object(id)
                            .map(|object| {
                                world
                                    .group_model_matrix(object)
                                    .transform_point3(Vec3::ZERO)
                            })
                            .unwrap_or(camera.eye + forward);
                        let distance = camera.eye.distance(center).max(1.0);
                        let world_per_pixel = distance * (45.0_f32.to_radians() * 0.5).tan() * 2.0
                            / screen_rect.height().max(1.0);
                        *multi_drag = Some(MultiDrag {
                            start_pointer: pointer_position,
                            world_right: right,
                            world_up: up,
                            world_per_pixel,
                            initial_transforms: multi_selection
                                .iter()
                                .filter_map(|object_id| {
                                    world
                                        .get_object(*object_id)
                                        .map(|object| (*object_id, object.transform))
                                })
                                .collect(),
                        });
                        *drag_state = None;
                    } else if union_modifier {
                        if let Some(id) = object_id(selection) {
                            if let Some(index) = multi_selection
                                .iter()
                                .position(|selected_id| *selected_id == id)
                            {
                                multi_selection.remove(index);
                                *selected =
                                    multi_selection.first().copied().map(SceneSelection::Part);
                            } else {
                                multi_selection.push(id);
                                *selected = Some(selection);
                            }
                        } else {
                            *selected = Some(selection);
                        }
                    } else {
                        multi_selection.clear();
                        if let Some(id) = object_id(selection) {
                            multi_selection.push(id);
                        }
                        *selected = Some(selection);
                    }
                    *drag_state = None;
                } else {
                    *marquee_selection = Some(MarqueeSelection {
                        start: pointer_position,
                        end: pointer_position,
                    });
                    *drag_state = None;
                }
            }
        }
    }

    if let Some(mut marquee) = *marquee_selection {
        if let Some(pointer_position) = pointer
            && pointer_is_in_viewport
        {
            marquee.end = pointer_position;
        }
        if primary_released {
            let rect = normalized_selection_rect(marquee.start, marquee.end);
            if rect.width().abs() >= 4.0 && rect.height().abs() >= 4.0 {
                let selected_ids = marquee_scene_objects(rect, screen_rect, camera, world);
                if union_modifier {
                    for id in selected_ids {
                        if !multi_selection.contains(&id) {
                            multi_selection.push(id);
                        }
                    }
                } else {
                    multi_selection.clear();
                    multi_selection.extend(selected_ids);
                }
                *selected = multi_selection.first().copied().map(SceneSelection::Part);
            } else if !union_modifier {
                multi_selection.clear();
                *selected = None;
            }
            *marquee_selection = None;
        } else {
            *marquee_selection = Some(marquee);
        }
    }

    if let Some(drag) = multi_drag.clone() {
        if let Some(pointer_position) = pointer
            && primary_down
        {
            let delta = pointer_position - drag.start_pointer;
            let world_delta = drag.world_right * delta.x * drag.world_per_pixel
                - drag.world_up * delta.y * drag.world_per_pixel;
            if world_delta.is_finite() {
                let mut transforms = Vec::with_capacity(multi_selection.len());
                for (object_id, initial_transform) in drag.initial_transforms.iter().copied() {
                    let mut transform = initial_transform;
                    transform.position += world_delta;
                    transforms.push((object_id, transform));
                }
                if !transforms.is_empty() {
                    scene_edit = Some(SceneEdit::SetMultipleTransforms(transforms));
                }
            }
            *multi_drag = Some(drag);
        }
        if primary_released {
            *multi_drag = None;
        }
    }

    if let (Some(pointer_position), Some(mut drag)) = (pointer, drag_state.clone()) {
        if primary_down {
            let increment = gizmo_axis_increment(
                drag.last_pointer,
                pointer_position,
                drag.screen_direction,
                drag.world_per_pixel,
            );
            if increment.is_finite() {
                drag.accumulated_amount += increment;
            }
            let cumulative_amount = drag.accumulated_amount;
            let amount = increment;
            drag.last_pointer = pointer_position;
            let parent_matrix = matches!(drag.mode, GizmoMode::Move | GizmoMode::Rotate)
                .then(|| selected_parent_world_matrix(world, *selected));
            if let Some(SceneSelection::Light(index)) = *selected {
                drag_local_light(world, local_lights, index, drag.mode, drag.axis, amount);
            } else if multi_selection.len() > 1 {
                let mut changed = false;
                let mut transforms = Vec::with_capacity(drag.initial_multi_transforms.len());
                for (object_id, initial_multi_transform) in
                    drag.initial_multi_transforms.iter().copied()
                {
                    let mut multi_transform = initial_multi_transform;
                    match drag.mode {
                        GizmoMode::Move => {
                            let object_selection = SceneSelection::Object(object_id);
                            let object_parent =
                                selected_parent_world_matrix(world, Some(object_selection));
                            let determinant = object_parent.determinant();
                            if cumulative_amount.is_finite()
                                && determinant.is_finite()
                                && determinant.abs() > f32::EPSILON
                            {
                                let local_delta = object_parent
                                    .inverse()
                                    .transform_vector3(axis_vector(drag.axis) * cumulative_amount);
                                if local_delta.is_finite() {
                                    multi_transform.position =
                                        initial_multi_transform.position + local_delta;
                                    changed = true;
                                }
                            }
                        }
                        GizmoMode::Rotate => {
                            if cumulative_amount.is_finite()
                                && let Some(pivot) = drag.rotation_pivot
                            {
                                let rotation = Quat::from_axis_angle(
                                    axis_vector(drag.axis),
                                    cumulative_amount,
                                );
                                if let Some(rotated) = rotate_object_transform_around_pivot(
                                    world,
                                    object_id,
                                    initial_multi_transform,
                                    pivot,
                                    rotation,
                                ) {
                                    multi_transform = rotated;
                                    changed = true;
                                }
                            }
                        }
                        GizmoMode::Scale => {
                            if cumulative_amount.is_finite() {
                                multi_transform.scale[drag.axis] =
                                    (initial_multi_transform.scale[drag.axis] + cumulative_amount)
                                        .clamp(-1_000.0, 1_000.0);
                                changed = true;
                            }
                        }
                    }
                    transforms.push((object_id, multi_transform));
                }
                if changed {
                    scene_edit = Some(SceneEdit::SetMultipleTransforms(transforms));
                }
            } else if let Some((selection, initial_transform)) = drag.initial_selection_transform {
                let mut transform = initial_transform;
                let mut changed = false;
                match drag.mode {
                    GizmoMode::Move => {
                        let parent_matrix = parent_matrix.unwrap_or(Mat4::IDENTITY);
                        let determinant = parent_matrix.determinant();
                        if cumulative_amount.is_finite()
                            && determinant.is_finite()
                            && determinant.abs() > f32::EPSILON
                        {
                            let local_delta = parent_matrix
                                .inverse()
                                .transform_vector3(axis_vector(drag.axis) * cumulative_amount);
                            if local_delta.is_finite() {
                                transform.position = initial_transform.position + local_delta;
                                changed = true;
                            }
                        }
                    }
                    GizmoMode::Rotate => {
                        if cumulative_amount.is_finite() {
                            let parent_matrix = parent_matrix.unwrap_or(Mat4::IDENTITY);
                            let (_, parent_rotation, _) =
                                parent_matrix.to_scale_rotation_translation();
                            let world_rotation =
                                Quat::from_axis_angle(axis_vector(drag.axis), cumulative_amount);
                            transform.rotation = parent_rotation.inverse()
                                * world_rotation
                                * parent_rotation
                                * initial_transform.rotation;
                            changed = transform.rotation.is_finite();
                        }
                    }
                    GizmoMode::Scale => {
                        if cumulative_amount.is_finite() {
                            transform.scale[drag.axis] = (initial_transform.scale[drag.axis]
                                + cumulative_amount)
                                .clamp(-1_000.0, 1_000.0);
                            changed = true;
                        }
                    }
                }
                if changed {
                    scene_edit = Some(SceneEdit::SetTransform(selection, transform));
                }
            }
            *drag_state = Some(drag);
        }
    }
    if primary_released || !primary_down {
        *drag_state = None;
    }

    let painter = ui.painter().with_clip_rect(viewport_rect);
    if let Some(marquee) = *marquee_selection {
        let rect = normalized_selection_rect(marquee.start, marquee.end);
        painter.rect_filled(
            rect,
            0.0,
            egui::Color32::from_rgba_unmultiplied(70, 140, 255, 35),
        );
        let stroke = egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(90, 160, 255));
        painter.line_segment([rect.left_top(), rect.right_top()], stroke);
        painter.line_segment([rect.right_top(), rect.right_bottom()], stroke);
        painter.line_segment([rect.right_bottom(), rect.left_bottom()], stroke);
        painter.line_segment([rect.left_bottom(), rect.left_top()], stroke);
    }
    paint_local_light_icons(
        ui,
        viewport_rect,
        screen_rect,
        camera,
        world,
        *selected,
        pointer,
    );

    let Some(position) = gizmo_world_position(world, *selected, multi_selection) else {
        return scene_edit;
    };
    let Some(center) = project_to_screen(position, view_projection, screen_rect) else {
        return scene_edit;
    };
    if !viewport_rect.contains(center) {
        return scene_edit;
    }

    let painter = ui.painter().with_clip_rect(viewport_rect);
    let colors = [
        egui::Color32::from_rgb(235, 75, 65),
        egui::Color32::from_rgb(110, 220, 100),
        egui::Color32::from_rgb(75, 145, 245),
    ];
    if mode == GizmoMode::Rotate {
        let ring_radius = camera.eye.distance(position).max(0.1) * 0.828_427 * 72.0
            / screen_rect.height().max(1.0);
        for (axis, color) in colors.into_iter().enumerate() {
            if let Some(points) =
                rotation_ring_points(position, axis, ring_radius, view_projection, screen_rect)
            {
                painter.add(egui::Shape::line(points, egui::Stroke::new(2.5_f32, color)));
            }
        }
        return scene_edit;
    }

    let world_length =
        camera.eye.distance(position).max(0.1) * 0.828_427 * 72.0 / screen_rect.height().max(1.0);
    for (axis, color) in colors.into_iter().enumerate() {
        let Some(end) = project_to_screen(
            position + axis_vector(axis) * world_length,
            view_projection,
            screen_rect,
        ) else {
            continue;
        };
        let offset = end - center;
        if offset.length_sq() < 1.0 {
            continue;
        }
        let direction = offset.normalized();
        painter.line_segment([center, end], egui::Stroke::new(3.0_f32, color));
        if mode == GizmoMode::Move {
            let tip = end;
            let base = tip - direction * 12.0;
            let side = egui::vec2(-direction.y, direction.x) * 5.0;
            painter.add(egui::Shape::convex_polygon(
                vec![tip, base + side, base - side],
                color,
                egui::Stroke::NONE,
            ));
        } else {
            painter.rect_filled(
                egui::Rect::from_center_size(end, egui::vec2(10.0, 10.0)),
                1.0,
                color,
            );
        }
    }
    painter.circle_filled(center, 4.0, egui::Color32::WHITE);
    scene_edit
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capsule_wireframe_matches_radius_and_total_half_height() {
        let segments = collider_wireframe_segments(
            Mat4::IDENTITY,
            ObjectComponent::CapsuleCollider {
                center: [0.0, 1.5, 0.0],
                radius: 0.5,
                half_height: 1.0,
            },
        );
        let points = segments.into_iter().flatten().collect::<Vec<_>>();
        let min = points.iter().copied().reduce(Vec3::min).unwrap();
        let max = points.iter().copied().reduce(Vec3::max).unwrap();

        assert!(min.abs_diff_eq(Vec3::new(-0.5, 0.0, -0.5), 1e-5));
        assert!(max.abs_diff_eq(Vec3::new(0.5, 3.0, 0.5), 1e-5));
    }

    #[test]
    fn box_collider_wireframe_has_twelve_edges() {
        let segments = collider_wireframe_segments(
            Mat4::IDENTITY,
            ObjectComponent::BoxCollider {
                center: [0.0, 1.0, 0.0],
                half_extents: [0.5, 1.0, 0.25],
            },
        );

        assert_eq!(segments.len(), 12);
        assert!(segments.iter().flatten().all(|point| point.is_finite()));
    }
}
