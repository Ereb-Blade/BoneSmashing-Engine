use crate::math::Transform;
use crate::renderer::mesh::Mesh;
use crate::scene::{ModelGroupId, ObjectComponent, ObjectId, World};
use glam::{Mat4, Vec3};
use std::{collections::HashMap, path::Path};

use super::super::{
    ComponentTarget, SceneSelection, edit_transform, show_local_light_tree, show_model_group_tree,
};

pub(in crate::editor) struct ScenePanelContext<'a> {
    pub(in crate::editor) ui: &'a mut egui::Ui,
    pub(in crate::editor) world: &'a World,
    pub(in crate::editor) meshes: &'a [Mesh],
    pub(in crate::editor) scene_path: &'a str,
    pub(in crate::editor) scene_dirty: bool,
    pub(in crate::editor) scene_loading: bool,
    pub(in crate::editor) scene_load_dialog: bool,
    pub(in crate::editor) scene_save_dialog: bool,
    pub(in crate::editor) scene_status: &'a Option<Result<String, String>>,
    pub(in crate::editor) trigger_event_log: &'a [String],
    pub(in crate::editor) asset_path: &'a str,
    pub(in crate::editor) asset_dialog: bool,
    pub(in crate::editor) asset_import: bool,
    pub(in crate::editor) asset_status: &'a Option<Result<String, String>>,
    pub(in crate::editor) stored_selection: &'a mut Option<SceneSelection>,
    pub(in crate::editor) selected_scene_item: &'a mut Option<SceneSelection>,
    pub(in crate::editor) multi_selection: &'a [ObjectId],
    pub(in crate::editor) morph_filter: &'a mut String,
    pub(in crate::editor) parent_change: &'a mut Option<(ModelGroupId, Option<ModelGroupId>)>,
    pub(in crate::editor) name_change: &'a mut Option<(SceneSelection, String)>,
    pub(in crate::editor) transform_change: &'a mut Option<(SceneSelection, Transform)>,
    pub(in crate::editor) component_change: &'a mut Option<(ComponentTarget, Vec<ObjectComponent>)>,
}

fn fit_box_to_bounds(parts: impl IntoIterator<Item = (Vec3, Vec3, Mat4)>) -> Option<(Vec3, Vec3)> {
    let mut bounds_min = Vec3::splat(f32::MAX);
    let mut bounds_max = Vec3::splat(f32::MIN);
    let mut found_part = false;

    for (local_min, local_max, transform) in parts {
        if !local_min.is_finite()
            || !local_max.is_finite()
            || !transform
                .to_cols_array()
                .iter()
                .all(|value| value.is_finite())
        {
            return None;
        }
        for x in [local_min.x, local_max.x] {
            for y in [local_min.y, local_max.y] {
                for z in [local_min.z, local_max.z] {
                    let point = transform.transform_point3(Vec3::new(x, y, z));
                    if !point.is_finite() {
                        return None;
                    }
                    bounds_min = bounds_min.min(point);
                    bounds_max = bounds_max.max(point);
                }
            }
        }
        found_part = true;
    }

    if !found_part {
        return None;
    }
    let half_extents = ((bounds_max - bounds_min) * 0.5).max(Vec3::splat(0.001));
    Some(((bounds_min + bounds_max) * 0.5, half_extents))
}

fn fitted_box_collider(
    world: &World,
    meshes: &[Mesh],
    current_object: Option<ObjectId>,
    current_model_group: Option<ModelGroupId>,
) -> Option<(Vec3, Vec3)> {
    if let Some(object_id) = current_object {
        let object = world.get_object(object_id)?;
        let mesh = meshes.get(object.mesh_id.0)?;
        if mesh.num_indices == 0 {
            return None;
        }
        return fit_box_to_bounds([(mesh.bounds_min, mesh.bounds_max, Mat4::IDENTITY)]);
    }

    let group_id = current_model_group?;
    let group = world.model_group(group_id)?;
    let group_matrix = world.model_group_world_matrix(group_id);
    let determinant = group_matrix.determinant();
    if !determinant.is_finite() || determinant.abs() <= f32::EPSILON {
        return None;
    }
    let group_inverse = group_matrix.inverse();
    let mut parts = Vec::new();
    for object_id in &group.objects {
        let object = world.get_object(*object_id)?;
        let mesh = meshes.get(object.mesh_id.0)?;
        if mesh.num_indices == 0 {
            continue;
        }
        let object_matrix = world.group_model_matrix_for_id(*object_id)?;
        parts.push((
            mesh.bounds_min,
            mesh.bounds_max,
            group_inverse * object_matrix,
        ));
    }
    fit_box_to_bounds(parts)
}

fn edit_components(
    ui: &mut egui::Ui,
    world: &World,
    meshes: &[Mesh],
    current_object: Option<ObjectId>,
    current_model_group: Option<ModelGroupId>,
    components: &mut Vec<ObjectComponent>,
    default_target: [f32; 3],
) -> bool {
    let mut changed = false;
    let target_objects = world
        .standalone_objects()
        .iter()
        .filter(|id| Some(**id) != current_object)
        .filter_map(|id| {
            let object_index = world.object_index(*id)?;
            let object = world.get_object(*id)?;
            let display_name = if object.name.trim().is_empty() {
                format!("Object {}", object_index + 1)
            } else {
                object.name.clone()
            };
            Some((object_index, object.name.clone(), display_name))
        })
        .collect::<Vec<_>>();
    let target_model_groups = world
        .model_group_ids()
        .iter()
        .filter(|id| world.model_group_parent(**id).is_none())
        .filter(|id| {
            !current_model_group
                .is_some_and(|owner| world.is_model_group_descendant_of(owner, **id))
        })
        .filter_map(|id| {
            let group = world.model_group(*id)?;
            group.source_path.as_ref()?;
            Some((world.model_group_index(*id)?, group.name.clone()))
        })
        .collect::<Vec<_>>();
    let capsule_profiles = components
        .iter()
        .filter_map(|component| match component {
            ObjectComponent::CapsuleCollider {
                center,
                radius,
                half_height,
            } => Some((*center, *radius, *half_height)),
            _ => None,
        })
        .collect::<Vec<_>>();
    let has_body = components
        .iter()
        .any(|component| matches!(component, ObjectComponent::PhysicsBody { .. }));
    let has_kinematic_motion = components.iter().any(|component| {
        matches!(
            component,
            ObjectComponent::Move { .. } | ObjectComponent::MoveTo { .. }
        )
    });
    let can_add_body = !has_body
        && !has_kinematic_motion
        && (capsule_profiles.is_empty()
            || (capsule_profiles.len() == 1
                && (capsule_profiles[0].0[0]).abs() <= 1e-4
                && (capsule_profiles[0].0[1]).abs() <= 1e-4
                && (capsule_profiles[0].0[2]).abs() <= 1e-4));
    ui.menu_button("+ Add component", |ui| {
        if ui.button("Spin").clicked() {
            components.push(ObjectComponent::Spin {
                axis: [0.0, 1.0, 0.0],
                degrees_per_second: 60.0,
            });
            changed = true;
            ui.close();
        }
        if ui.button("Move to").clicked() {
            components.push(ObjectComponent::MoveTo {
                target_position: default_target,
                speed: 1.0,
            });
            changed = true;
            ui.close();
        }
        if ui.button("Box collider").clicked() {
            let (center, half_extents) =
                fitted_box_collider(world, meshes, current_object, current_model_group)
                    .unwrap_or((Vec3::ZERO, Vec3::splat(0.5)));
            components.push(ObjectComponent::BoxCollider {
                center: center.to_array(),
                half_extents: half_extents.to_array(),
            });
            changed = true;
            ui.close();
        }
        if ui.button("Sphere collider").clicked() {
            components.push(ObjectComponent::SphereCollider {
                center: [0.0; 3],
                radius: 0.5,
            });
            changed = true;
            ui.close();
        }
        if ui.button("Capsule collider").clicked() {
            components.push(ObjectComponent::CapsuleCollider {
                center: [0.0; 3],
                radius: 0.25,
                half_height: 0.5,
            });
            changed = true;
            ui.close();
        }
        if ui.button("Trigger").clicked() {
            components.push(ObjectComponent::Trigger);
            changed = true;
            ui.close();
        }
        let action_enabled = !world.local_lights().is_empty();
        if ui
            .add_enabled(action_enabled, egui::Button::new("Trigger light action"))
            .on_disabled_hover_text("Add a local light to the scene first")
            .clicked()
        {
            let (target_light_index, target_light_name) = world
                .local_lights()
                .first()
                .map(|light| (0, light.name.clone()))
                .unwrap_or_default();
            components.push(ObjectComponent::TriggerLightAction {
                target_light_index,
                target_light_name,
                enabled_on_start: false,
                enabled_on_enter: true,
                enabled_on_exit: false,
            });
            changed = true;
            ui.close();
        }
        let object_action_enabled = !target_objects.is_empty() || !target_model_groups.is_empty();
        if ui
            .add_enabled(
                object_action_enabled,
                egui::Button::new("Trigger object action"),
            )
            .on_disabled_hover_text("Add another object or import a model first")
            .clicked()
        {
            let default_target = target_objects
                .first()
                .map(|(index, name, _)| (*index, name.clone(), false))
                .or_else(|| {
                    target_model_groups
                        .first()
                        .map(|(index, name)| (*index, name.clone(), true))
                })
                .unwrap_or_default();
            let (target_index, target_name, target_is_model_group) = default_target;
            components.push(ObjectComponent::TriggerObjectAction {
                target_index,
                target_name,
                target_is_model_group,
                active_on_start: true,
                active_on_enter: false,
                active_on_exit: true,
            });
            changed = true;
            ui.close();
        }
        let body_button = ui
            .add_enabled(can_add_body, egui::Button::new("Physics body"))
            .on_hover_text("Requires one upright capsule on a root entity with unit scale");
        if body_button.clicked() {
            if capsule_profiles.is_empty() {
                components.push(ObjectComponent::CapsuleCollider {
                    center: [0.0; 3],
                    radius: 0.35,
                    half_height: 0.15,
                });
            }
            components.push(ObjectComponent::PhysicsBody {
                velocity: [0.0; 3],
                gravity: 9.81,
                grounded: false,
            });
            changed = true;
            ui.close();
        }
    });

    let mut remove_index = None;
    for (index, component) in components.iter_mut().enumerate() {
        ui.push_id(index, |ui| {
            ui.horizontal(|ui| {
                let name = match component {
                    ObjectComponent::Spin { .. } => "Spin",
                    ObjectComponent::Move { .. } => "Move (legacy)",
                    ObjectComponent::MoveTo { .. } => "Move to",
                    ObjectComponent::BoxCollider { .. } => "Box collider",
                    ObjectComponent::SphereCollider { .. } => "Sphere collider",
                    ObjectComponent::CapsuleCollider { .. } => "Capsule collider",
                    ObjectComponent::PhysicsBody { .. } => "Physics body",
                    ObjectComponent::Trigger => "Trigger",
                    ObjectComponent::TriggerLightAction { .. } => "Trigger light action",
                    ObjectComponent::TriggerObjectAction { .. } => "Trigger object action",
                };
                ui.strong(name);
                if ui.small_button("Remove").clicked() {
                    remove_index = Some(index);
                }
            });
            match component {
                ObjectComponent::Spin {
                    axis,
                    degrees_per_second,
                } => {
                    ui.horizontal(|ui| {
                        ui.label("Axis");
                        for value in axis {
                            changed |= ui
                                .add(egui::DragValue::new(value).speed(0.1).range(-1.0..=1.0))
                                .changed();
                        }
                    });
                    changed |= ui
                        .add(
                            egui::DragValue::new(degrees_per_second)
                                .speed(1.0)
                                .range(-3600.0..=3600.0)
                                .suffix(" deg/s"),
                        )
                        .changed();
                }
                ObjectComponent::Move { velocity } => {
                    ui.horizontal(|ui| {
                        ui.label("Legacy velocity");
                        for value in velocity {
                            changed |= ui
                                .add(
                                    egui::DragValue::new(value)
                                        .speed(0.1)
                                        .range(-10_000.0..=10_000.0),
                                )
                                .changed();
                        }
                    });
                }
                ObjectComponent::MoveTo {
                    target_position,
                    speed,
                } => {
                    ui.horizontal(|ui| {
                        ui.label("Target");
                        for value in target_position {
                            changed |= ui
                                .add(
                                    egui::DragValue::new(value)
                                        .speed(0.1)
                                        .range(-100_000.0..=100_000.0),
                                )
                                .changed();
                        }
                    });
                    changed |= ui
                        .add(
                            egui::DragValue::new(speed)
                                .speed(0.1)
                                .range(0.0..=10_000.0)
                                .suffix(" units/s"),
                        )
                        .changed();
                }
                ObjectComponent::BoxCollider {
                    center,
                    half_extents,
                } => {
                    if ui.small_button("Fit to model").clicked() {
                        if let Some((fitted_center, fitted_half_extents)) =
                            fitted_box_collider(world, meshes, current_object, current_model_group)
                        {
                            *center = fitted_center.to_array();
                            *half_extents = fitted_half_extents.to_array();
                            changed = true;
                        } else {
                            ui.colored_label(
                                egui::Color32::LIGHT_RED,
                                "No mesh bounds available to fit this collider",
                            );
                        }
                    }
                    ui.horizontal(|ui| {
                        ui.label("Local center");
                        for value in center {
                            changed |= ui
                                .add(
                                    egui::DragValue::new(value)
                                        .speed(0.1)
                                        .range(-100_000.0..=100_000.0),
                                )
                                .changed();
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Local half extents");
                        for value in half_extents {
                            changed |= ui
                                .add(
                                    egui::DragValue::new(value)
                                        .speed(0.1)
                                        .range(0.001..=100_000.0),
                                )
                                .changed();
                        }
                    });
                }
                ObjectComponent::SphereCollider { center, radius } => {
                    ui.horizontal(|ui| {
                        ui.label("Local center");
                        for value in center {
                            changed |= ui
                                .add(
                                    egui::DragValue::new(value)
                                        .speed(0.1)
                                        .range(-100_000.0..=100_000.0),
                                )
                                .changed();
                        }
                    });
                    changed |= ui
                        .add(
                            egui::DragValue::new(radius)
                                .speed(0.1)
                                .range(0.001..=100_000.0)
                                .suffix(" radius"),
                        )
                        .changed();
                }
                ObjectComponent::CapsuleCollider {
                    center,
                    radius,
                    half_height,
                } => {
                    ui.horizontal(|ui| {
                        ui.label("Local center");
                        for value in center {
                            changed |= ui
                                .add(
                                    egui::DragValue::new(value)
                                        .speed(0.1)
                                        .range(-100_000.0..=100_000.0),
                                )
                                .changed();
                        }
                    });
                    changed |= ui
                        .add(
                            egui::DragValue::new(radius)
                                .speed(0.1)
                                .range(0.001..=100_000.0)
                                .suffix(" radius"),
                        )
                        .changed();
                    changed |= ui
                        .add(
                            egui::DragValue::new(half_height)
                                .speed(0.1)
                                .range(0.0..=100_000.0)
                                .suffix(" half height"),
                        )
                        .changed();
                }
                ObjectComponent::PhysicsBody {
                    velocity,
                    gravity,
                    grounded,
                } => {
                    ui.horizontal(|ui| {
                        ui.label("Velocity");
                        for value in velocity {
                            changed |= ui
                                .add(
                                    egui::DragValue::new(value)
                                        .speed(0.1)
                                        .range(-10_000.0..=10_000.0),
                                )
                                .changed();
                        }
                    });
                    changed |= ui
                        .add(
                            egui::DragValue::new(gravity)
                                .speed(0.1)
                                .range(0.0..=10_000.0)
                                .suffix(" gravity"),
                        )
                        .changed();
                    ui.label(if *grounded { "Grounded" } else { "Airborne" });
                }
                ObjectComponent::Trigger => {
                    ui.label("Needs a collider on this entity and another collider to overlap");
                }
                ObjectComponent::TriggerLightAction {
                    target_light_index,
                    target_light_name,
                    enabled_on_start,
                    enabled_on_enter,
                    enabled_on_exit,
                } => {
                    ui.label("Needs Trigger + collider on this entity");
                    let selected_light = world
                        .local_lights()
                        .get(*target_light_index)
                        .filter(|light| light.name == *target_light_name)
                        .map(|light| format!("{} · {}", *target_light_index + 1, light.name))
                        .or_else(|| {
                            let mut matches = world
                                .local_lights()
                                .iter()
                                .enumerate()
                                .filter(|(_, light)| light.name == *target_light_name);
                            let (light_index, light) = matches.next()?;
                            matches
                                .next()
                                .is_none()
                                .then(|| format!("{} · {}", light_index + 1, light.name))
                        })
                        .unwrap_or_else(|| "Missing light".to_owned());
                    egui::ComboBox::from_id_salt(("trigger-light", index))
                        .selected_text(selected_light.as_str())
                        .show_ui(ui, |ui| {
                            for (light_index, light) in world.local_lights().iter().enumerate() {
                                let label = format!("{} · {}", light_index + 1, light.name);
                                if ui
                                    .selectable_value(target_light_index, light_index, label)
                                    .clicked()
                                {
                                    *target_light_name = light.name.clone();
                                    changed = true;
                                }
                            }
                        });
                    if selected_light == "Missing light" {
                        ui.colored_label(
                            egui::Color32::LIGHT_RED,
                            "Light missing or renamed — select a replacement",
                        );
                    }
                    changed |= ui
                        .checkbox(enabled_on_start, "Light enabled at Play start")
                        .changed();
                    changed |= ui
                        .checkbox(enabled_on_enter, "Light enabled on enter")
                        .changed();
                    changed |= ui
                        .checkbox(enabled_on_exit, "Light enabled on exit")
                        .changed();
                }
                ObjectComponent::TriggerObjectAction {
                    target_index,
                    target_name,
                    target_is_model_group,
                    active_on_start,
                    active_on_enter,
                    active_on_exit,
                } => {
                    ui.label("Needs Trigger + collider on this entity");
                    let selected_target = if *target_is_model_group {
                        target_model_groups
                            .iter()
                            .find(|(group_index, name)| {
                                group_index == target_index && name == target_name
                            })
                            .map(|(group_index, name)| {
                                format!("Model {} · {}", group_index + 1, name)
                            })
                            .or_else(|| {
                                let mut matching = target_model_groups
                                    .iter()
                                    .filter(|(_, name)| name == target_name);
                                let (group_index, name) = matching.next()?;
                                matching
                                    .next()
                                    .is_none()
                                    .then(|| format!("Model {} · {}", group_index + 1, name))
                            })
                    } else {
                        target_objects
                            .iter()
                            .find(|(object_index, name, _)| {
                                object_index == target_index && name == target_name
                            })
                            .map(|(object_index, _, display_name)| {
                                format!("Object {} · {}", object_index + 1, display_name)
                            })
                            .or_else(|| {
                                let mut matching = target_objects
                                    .iter()
                                    .filter(|(_, name, _)| name == target_name);
                                let (object_index, _, display_name) = matching.next()?;
                                matching.next().is_none().then(|| {
                                    format!("Object {} · {}", object_index + 1, display_name)
                                })
                            })
                    }
                    .unwrap_or_else(|| "Missing target".to_owned());
                    egui::ComboBox::from_id_salt(("trigger-object", index))
                        .selected_text(selected_target.as_str())
                        .show_ui(ui, |ui| {
                            for (object_index, object_name, display_name) in &target_objects {
                                let label =
                                    format!("Object {} · {}", object_index + 1, display_name);
                                if ui
                                    .selectable_value(target_index, *object_index, label)
                                    .clicked()
                                {
                                    *target_name = object_name.clone();
                                    *target_is_model_group = false;
                                    changed = true;
                                }
                            }
                            for (group_index, group_name) in &target_model_groups {
                                let label = format!("Model {} · {}", group_index + 1, group_name);
                                if ui
                                    .selectable_value(target_index, *group_index, label)
                                    .clicked()
                                {
                                    *target_name = group_name.clone();
                                    *target_is_model_group = true;
                                    changed = true;
                                }
                            }
                        });
                    if selected_target == "Missing target" {
                        ui.colored_label(
                            egui::Color32::LIGHT_RED,
                            "Target missing or renamed — select a replacement",
                        );
                    }
                    changed |= ui
                        .checkbox(active_on_start, "Object active at Play start")
                        .changed();
                    changed |= ui
                        .checkbox(active_on_enter, "Object active on enter")
                        .changed();
                    changed |= ui
                        .checkbox(active_on_exit, "Object active on exit")
                        .changed();
                }
            }
        });
    }
    if let Some(index) = remove_index {
        components.remove(index);
        changed = true;
    }
    changed
}

#[allow(clippy::collapsible_if)]
pub(in crate::editor) fn draw_scene_panel(panel: ScenePanelContext<'_>) {
    let ui = panel.ui;
    let world = panel.world;
    let meshes = panel.meshes;
    let scene_path = panel.scene_path;
    let scene_dirty = panel.scene_dirty;
    let scene_loading = panel.scene_loading;
    let scene_load_dialog = panel.scene_load_dialog;
    let scene_save_dialog = panel.scene_save_dialog;
    let scene_status = panel.scene_status;
    let trigger_event_log = panel.trigger_event_log;
    let asset_path = panel.asset_path;
    let asset_dialog = panel.asset_dialog;
    let asset_import = panel.asset_import;
    let asset_status = panel.asset_status;
    let mut stored_selection = *panel.stored_selection;
    let mut selected_scene_item = *panel.selected_scene_item;
    let multi_selection = panel.multi_selection;
    let morph_filter = panel.morph_filter;
    let mut parent_change = *panel.parent_change;
    let mut name_change = std::mem::take(panel.name_change);
    let mut transform_change = *panel.transform_change;
    let mut component_change = panel.component_change.clone();

    egui::CollapsingHeader::new("Hierarchy")
        .default_open(true)
        .show(ui, |ui| {
            let scene_name = Path::new(&scene_path)
                .file_name()
                .and_then(|name| name.to_str())
                .filter(|_| !scene_path.is_empty())
                .unwrap_or("Untitled scene");
            ui.horizontal(|ui| {
                ui.add(
                    egui::Label::new(egui::RichText::new(format!("Scene: {scene_name}")).small())
                        .truncate(),
                )
                .on_hover_text(scene_path);
                if scene_dirty {
                    let (rect, response) =
                        ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                    ui.painter()
                        .circle_filled(rect.center(), 3.0, egui::Color32::YELLOW);
                    response.on_hover_text("Unsaved changes — press Ctrl+S to save");
                }
            });
            if scene_loading || scene_load_dialog || scene_save_dialog {
                ui.label("Working with scene...");
            }
            if let Some(status) = &scene_status {
                match status {
                    Ok(message) => {
                        ui.colored_label(egui::Color32::LIGHT_GREEN, message);
                    }
                    Err(message) => {
                        ui.colored_label(egui::Color32::LIGHT_RED, message);
                    }
                }
            }
            if !trigger_event_log.is_empty() {
                ui.separator();
                ui.small("Trigger events");
                for message in trigger_event_log {
                    let color = if message.contains("ENTER") {
                        egui::Color32::LIGHT_GREEN
                    } else if message.contains("EXIT") {
                        egui::Color32::from_rgb(255, 180, 100)
                    } else {
                        egui::Color32::LIGHT_BLUE
                    };
                    ui.colored_label(color, message);
                }
            }
            if !asset_path.is_empty() {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(format!(
                            "Model: {}",
                            Path::new(&asset_path)
                                .file_name()
                                .and_then(|name| name.to_str())
                                .unwrap_or(asset_path)
                        ))
                        .small(),
                    )
                    .truncate(),
                )
                .on_hover_text(asset_path);
            }
            if asset_dialog {
                ui.label("Waiting for file selection...");
            } else if asset_import {
                ui.label("Reading model data...");
            }
            if let Some(status) = &asset_status {
                match status {
                    Ok(message) => {
                        ui.colored_label(egui::Color32::LIGHT_GREEN, message);
                    }
                    Err(message) => {
                        ui.colored_label(egui::Color32::LIGHT_RED, message);
                    }
                }
            }
            ui.small("Supported formats: .glb, .gltf, .obj");

            if world.objects().is_empty()
                && world.model_groups().is_empty()
                && world.local_lights().is_empty()
            {
                ui.label("The scene is empty");
            } else {
                let row_height = ui.text_style_height(&egui::TextStyle::Button);
                ui.label(egui::RichText::new("HIERARCHY").small().strong());
                egui::ScrollArea::vertical()
                    .id_salt("model-list")
                    .max_height(180.0)
                    .show(ui, |ui| {
                        let mut children = HashMap::new();
                        for &id in world.model_group_ids() {
                            children
                                .entry(world.model_group_parent(id))
                                .or_insert_with(Vec::new)
                                .push(id);
                        }
                        show_model_group_tree(ui, world, &children, None, &mut selected_scene_item);
                        show_local_light_tree(ui, world, None, &mut selected_scene_item);
                    });

                let active_group = match selected_scene_item {
                    Some(SceneSelection::Model(group_id)) => Some(group_id),
                    Some(SceneSelection::Part(object_id)) => world
                        .get_object(object_id)
                        .and_then(|object| object.model_group()),
                    Some(SceneSelection::Light(_)) => None,
                    _ => None,
                };
                if let Some(group_id) = active_group {
                    if let Some(group) = world.model_group(group_id) {
                        ui.label(format!("{} parts", group.name));
                        egui::ScrollArea::vertical()
                            .id_salt("model-part-list")
                            .max_height(120.0)
                            .show_rows(ui, row_height, group.objects.len(), |ui, rows| {
                                for part_index in rows {
                                    let object_id = group.objects[part_index];
                                    let Some(object) = world.get_object(object_id) else {
                                        continue;
                                    };
                                    let label = if object.name.is_empty() {
                                        object
                                            .asset_source()
                                            .map(|source| {
                                                format!("Part {}", source.instance_index + 1)
                                            })
                                            .unwrap_or_else(|| format!("Part {}", part_index + 1))
                                    } else {
                                        object.name.clone()
                                    };
                                    if ui
                                        .selectable_label(
                                            selected_scene_item
                                                == Some(SceneSelection::Part(object_id))
                                                || multi_selection.contains(&object_id),
                                            format!("  {label}"),
                                        )
                                        .clicked()
                                    {
                                        selected_scene_item = Some(SceneSelection::Part(object_id));
                                    }
                                }
                            });
                    }
                }

                ui.add_space(4.0);
                ui.label(egui::RichText::new("SCENE OBJECTS").small().strong());
                egui::ScrollArea::vertical()
                    .id_salt("standalone-object-list")
                    .max_height(140.0)
                    .show_rows(
                        ui,
                        row_height,
                        world.standalone_objects().len(),
                        |ui, rows| {
                            for row in rows {
                                let id = world.standalone_objects()[row];
                                let Some(object) = world.get_object(id) else {
                                    continue;
                                };
                                if ui
                                    .selectable_label(
                                        selected_scene_item == Some(SceneSelection::Object(id))
                                            || multi_selection.contains(&id),
                                        format!(
                                            "{} (mesh {}, material {})",
                                            if object.name.is_empty() {
                                                format!("Object {}", id.0 + 1)
                                            } else {
                                                object.name.clone()
                                            },
                                            object.mesh_id.0,
                                            object.material_id.0
                                        ),
                                    )
                                    .clicked()
                                {
                                    selected_scene_item = Some(SceneSelection::Object(id));
                                }
                            }
                        },
                    );

                ui.add_space(6.0);
                egui::CollapsingHeader::new("Inspector")
                    .default_open(true)
                    .show(ui, |ui| match selected_scene_item {
                        Some(SceneSelection::Model(group_id)) => {
                            let parent_before = world.model_group_parent(group_id);
                            let mut selected_parent = parent_before;
                            let parent_name = selected_parent
                                .and_then(|id| {
                                    world.model_group(id).map(|group| group.name.clone())
                                })
                                .unwrap_or_else(|| "Root".to_owned());
                            ui.label("Parent node");
                            egui::ComboBox::from_id_salt(("model-parent", group_id.0))
                                .selected_text(parent_name)
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(&mut selected_parent, None, "Root");
                                    for &candidate in world.model_group_ids() {
                                        if world
                                            .can_set_model_group_parent(group_id, Some(candidate))
                                        {
                                            let label = world
                                                .model_group(candidate)
                                                .map(|group| group.name.as_str())
                                                .unwrap_or("Model");
                                            ui.selectable_value(
                                                &mut selected_parent,
                                                Some(candidate),
                                                label,
                                            );
                                        }
                                    }
                                });
                            if selected_parent != parent_before {
                                parent_change = Some((group_id, selected_parent));
                            }
                            let is_gltf_node = world.gltf_node_index(group_id).is_some();
                            if let Some(group) = world.model_group(group_id) {
                                ui.label(if group.source_path.is_some() {
                                    "Model"
                                } else if is_gltf_node {
                                    "glTF node"
                                } else {
                                    "Empty node"
                                });
                                let mut name = group.name.clone();
                                if ui.text_edit_singleline(&mut name).changed() {
                                    name_change = Some((SceneSelection::Model(group_id), name));
                                }
                                ui.separator();
                                let mut transform = group.transform;
                                if edit_transform(ui, &mut transform) {
                                    transform_change =
                                        Some((SceneSelection::Model(group_id), transform));
                                }
                                ui.separator();
                                ui.label("Components");
                                let mut components = world
                                    .model_group_components(group_id)
                                    .unwrap_or_default()
                                    .to_vec();
                                if edit_components(
                                    ui,
                                    world,
                                    meshes,
                                    None,
                                    Some(group_id),
                                    &mut components,
                                    group.transform.position.to_array(),
                                ) {
                                    component_change =
                                        Some((ComponentTarget::ModelGroup(group_id), components));
                                }
                            }
                        }
                        Some(
                            selection @ (SceneSelection::Part(object_id)
                            | SceneSelection::Object(object_id)),
                        ) => {
                            if let Some(object) = world.get_object(object_id) {
                                ui.label("Object");
                                let mut name = object.name.clone();
                                if ui.text_edit_singleline(&mut name).changed() {
                                    name_change = Some((selection, name));
                                }
                                ui.separator();
                                let mut transform = object.transform;
                                if edit_transform(ui, &mut transform) {
                                    transform_change = Some((selection, transform));
                                }
                                ui.separator();
                                ui.label("Components");
                                let mut components = object.components().to_vec();
                                if edit_components(
                                    ui,
                                    world,
                                    meshes,
                                    Some(object_id),
                                    world.get_object(object_id).and_then(|object| {
                                        object.model_group().or(object.parent_node())
                                    }),
                                    &mut components,
                                    object.transform.position.to_array(),
                                ) {
                                    component_change =
                                        Some((ComponentTarget::Object(object_id), components));
                                }
                            }
                        }
                        Some(SceneSelection::Light(_)) => {
                            ui.weak("Edit this source in the Lights tab.");
                        }
                        None => {
                            ui.weak("Select an object to inspect it.");
                        }
                    });
                if stored_selection != selected_scene_item {
                    morph_filter.clear();
                }
                stored_selection = selected_scene_item;
            }
        });

    *panel.stored_selection = stored_selection;
    *panel.selected_scene_item = selected_scene_item;
    *panel.parent_change = parent_change;
    *panel.name_change = name_change;
    *panel.transform_change = transform_change;
    *panel.component_change = component_change;
}

#[cfg(test)]
mod tests {
    use super::fit_box_to_bounds;
    use glam::{Mat4, Quat, Vec3};

    #[test]
    fn fit_box_to_bounds_combines_transformed_model_parts() {
        let fitted = fit_box_to_bounds([
            (
                Vec3::new(-1.0, 0.0, -0.5),
                Vec3::new(1.0, 2.0, 0.5),
                Mat4::from_translation(Vec3::new(2.0, 0.0, 0.0)),
            ),
            (
                Vec3::ZERO,
                Vec3::new(1.0, 2.0, 1.0),
                Mat4::from_rotation_translation(
                    Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
                    Vec3::ZERO,
                ),
            ),
        ])
        .unwrap();

        assert!(fitted.0.abs_diff_eq(Vec3::new(0.5, 1.0, 0.25), 1e-5));
        assert!(fitted.1.abs_diff_eq(Vec3::new(2.5, 1.0, 0.75), 1e-5));
    }

    #[test]
    fn fit_box_to_bounds_rejects_empty_or_non_finite_parts() {
        assert!(fit_box_to_bounds([]).is_none());
        assert!(
            fit_box_to_bounds([(
                Vec3::ZERO,
                Vec3::ONE,
                Mat4::from_translation(Vec3::splat(f32::NAN)),
            )])
            .is_none()
        );
    }
}
