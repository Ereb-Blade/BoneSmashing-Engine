use glam::{Mat4, Vec3};

use crate::renderer::batching::TransparentObject;
use crate::scene::{LocalLightKind, MAX_LOCAL_SHADOW_SPOTLIGHTS, RenderObject, World};

#[derive(Clone, Copy, Debug)]
pub(crate) struct ScreenBounds {
    pub(crate) min_x: f32,
    pub(crate) min_y: f32,
    pub(crate) max_x: f32,
    pub(crate) max_y: f32,
    pub(crate) near_depth: f32,
    pub(crate) far_depth: f32,
}

pub(crate) fn transparent_depth(world_center: Vec3, camera_eye: Vec3, camera_forward: Vec3) -> f32 {
    (world_center - camera_eye).dot(camera_forward)
}

pub(crate) fn sort_transparent_objects(objects: &mut [TransparentObject]) {
    objects.sort_unstable_by(|left, right| {
        right
            .0
            .total_cmp(&left.0)
            .then_with(|| left.1.cmp(&right.1))
    });
}

pub(crate) fn should_prepare_instance(camera_visible: bool, casts_shadow: bool) -> bool {
    camera_visible || casts_shadow
}

pub(crate) fn uses_glass_pipeline(transmission_factor: f32) -> bool {
    transmission_factor > 0.0
}

pub(crate) fn is_transparent_material(alpha_mode: u32, transmission_factor: f32) -> bool {
    alpha_mode == 2 || uses_glass_pipeline(transmission_factor)
}

pub(crate) fn material_casts_shadow(transmission_factor: f32) -> bool {
    !uses_glass_pipeline(transmission_factor)
}

pub(crate) fn shadow_casting_spotlight_indices(
    world: &World,
) -> [Option<usize>; MAX_LOCAL_SHADOW_SPOTLIGHTS] {
    let mut indices = [None; MAX_LOCAL_SHADOW_SPOTLIGHTS];
    for (index, light) in world.local_lights().iter().enumerate() {
        if world.is_local_light_active(index)
            && light.kind == LocalLightKind::Spot
            && light.casts_shadows
        {
            let Some(slot) = indices.iter_mut().find(|slot| slot.is_none()) else {
                break;
            };
            *slot = Some(index);
        }
    }
    indices
}

pub(crate) fn directional_shadow_matrix(ray_direction: Vec3) -> Mat4 {
    let center = Vec3::new(0.0, 1.5, 0.0);
    let ray_direction = ray_direction.normalize();
    let eye = center - ray_direction * 20.0;
    let up = if ray_direction.dot(Vec3::Y).abs() > 0.98 {
        Vec3::X
    } else {
        Vec3::Y
    };
    let view = crate::math::look_at_rh(eye, center, up);
    crate::math::orthographic_rh(-7.5, 7.5, -7.5, 7.5, 1.0, 40.0) * view
}

pub(crate) fn directional_shadow_matrix_for_bounds(
    ray_direction: Vec3,
    bounds: &[(Vec3, f32)],
) -> Mat4 {
    if !ray_direction.is_finite() || ray_direction.length_squared() <= f32::EPSILON {
        return directional_shadow_matrix(Vec3::NEG_Y);
    }
    let ray_direction = ray_direction.normalize();
    let up = if ray_direction.dot(Vec3::Y).abs() > 0.98 {
        Vec3::X
    } else {
        Vec3::Y
    };
    let light_orientation = crate::math::look_at_rh(Vec3::ZERO, ray_direction, up);
    let mut min = Vec3::splat(f32::MAX);
    let mut max = Vec3::splat(f32::MIN);
    let mut found_bounds = false;
    for &(world_center, radius) in bounds {
        if !world_center.is_finite() || !radius.is_finite() || radius < 0.0 {
            continue;
        }
        let center = light_orientation.transform_point3(world_center);
        let extent = Vec3::splat(radius);
        min = min.min(center - extent);
        max = max.max(center + extent);
        found_bounds = true;
    }
    if !found_bounds {
        return directional_shadow_matrix(ray_direction);
    }
    let light_center = (min + max) * 0.5;
    let half_extents = (max - min) * 0.5;
    let xy_padding = (half_extents.x.max(half_extents.y) * 0.05).max(0.5);
    let half_width = (half_extents.x + xy_padding).max(1.0);
    let half_height = (half_extents.y + xy_padding).max(1.0);
    let depth_padding = (half_extents.z * 0.05).max(1.0);
    let light_distance = half_extents.z + depth_padding + 1.0;
    let world_center = light_orientation.inverse().transform_point3(light_center);
    let eye = world_center - ray_direction * light_distance;
    let view = crate::math::look_at_rh(eye, world_center, up);
    let projection = crate::math::orthographic_rh(
        -half_width,
        half_width,
        -half_height,
        half_height,
        0.1,
        light_distance + half_extents.z + depth_padding,
    );
    projection * view
}

pub(crate) fn spotlight_shadow_matrix(
    light_position: Vec3,
    light_direction: Vec3,
    outer_cone_degrees: f32,
    range: f32,
) -> Option<Mat4> {
    let direction = light_direction.normalize_or_zero();
    if !light_position.is_finite()
        || !direction.is_finite()
        || direction.length_squared() <= f32::EPSILON
        || !outer_cone_degrees.is_finite()
        || !(0.0..=89.0).contains(&outer_cone_degrees)
        || outer_cone_degrees <= 0.0
        || !range.is_finite()
        || range <= 0.05
    {
        return None;
    }
    let up = if direction.dot(Vec3::Y).abs() > 0.98 {
        Vec3::X
    } else {
        Vec3::Y
    };
    let view = crate::math::look_at_rh(light_position, light_position + direction, up);
    let projection =
        crate::math::perspective_rh(outer_cone_degrees.to_radians() * 2.0, 1.0, 0.1, range);
    Some(projection * view)
}

pub(crate) fn spotlight_shadow_matrix_for_world(world: &World, index: usize) -> Option<Mat4> {
    let light = world.local_lights().get(index)?;
    if !light.enabled || !light.casts_shadows || light.kind != LocalLightKind::Spot {
        return None;
    }
    spotlight_shadow_matrix(
        world.local_light_world_position(index)?,
        world.local_light_world_direction(index)?,
        light.outer_cone_degrees,
        light.range,
    )
}

pub(crate) fn object_world_sphere(bounds: Option<(Vec3, f32)>, model: Mat4) -> Option<(Vec3, f32)> {
    let (bounds_center, bounds_radius) = bounds?;
    if !model.is_finite() || !bounds_radius.is_finite() || bounds_radius <= 0.0 {
        return None;
    }

    let center = model.transform_point3(bounds_center);
    let columns = model.to_cols_array_2d();
    let conservative_scale = [
        Vec3::new(columns[0][0], columns[1][0], columns[2][0]).length(),
        Vec3::new(columns[0][1], columns[1][1], columns[2][1]).length(),
        Vec3::new(columns[0][2], columns[1][2], columns[2][2]).length(),
    ]
    .into_iter()
    .fold(0.0_f32, f32::max);
    if !center.is_finite() || !conservative_scale.is_finite() || conservative_scale <= 0.0 {
        return None;
    }
    Some((center, bounds_radius * conservative_scale))
}

pub(crate) fn project_world_sphere_to_screen(
    world_bounds: Option<(Vec3, f32)>,
    view_projection: Mat4,
) -> Option<ScreenBounds> {
    let (center, radius) = world_bounds?;
    if !center.is_finite() || !radius.is_finite() || radius <= 0.0 {
        return None;
    }

    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_x = f32::MIN;
    let mut max_y = f32::MIN;
    let mut near_depth = f32::MAX;
    let mut far_depth = f32::MIN;
    for x in [-radius, radius] {
        for y in [-radius, radius] {
            for z in [-radius, radius] {
                let clip = view_projection * (center + Vec3::new(x, y, z)).extend(1.0);
                if !clip.is_finite() || clip.w <= f32::EPSILON {
                    return None;
                }
                let ndc = clip.truncate() / clip.w;
                min_x = min_x.min(ndc.x);
                min_y = min_y.min(ndc.y);
                max_x = max_x.max(ndc.x);
                max_y = max_y.max(ndc.y);
                let depth = clip.z / clip.w;
                near_depth = near_depth.min(depth);
                far_depth = far_depth.max(depth);
            }
        }
    }
    Some(ScreenBounds {
        min_x,
        min_y,
        max_x,
        max_y,
        near_depth,
        far_depth,
    })
}

pub(crate) fn screen_bounds_occlude(candidate: ScreenBounds, occluders: &[ScreenBounds]) -> bool {
    occluders.iter().any(|occluder| {
        candidate.min_x >= occluder.min_x
            && candidate.max_x <= occluder.max_x
            && candidate.min_y >= occluder.min_y
            && candidate.max_y <= occluder.max_y
            && candidate.near_depth > occluder.far_depth
    })
}

pub(crate) fn skinned_world_sphere(
    bounds: Option<(Vec3, f32)>,
    model: Mat4,
    skin_matrices: &[Mat4],
) -> Option<(Vec3, f32)> {
    let (_, bounds_radius) = bounds?;
    if !bounds_radius.is_finite() || bounds_radius <= 0.0 || skin_matrices.is_empty() {
        return None;
    }

    let mut spheres = Vec::with_capacity(skin_matrices.len());
    for &skin_matrix in skin_matrices {
        let deformed = model * skin_matrix;
        if !deformed.is_finite() {
            continue;
        }
        let Some((center, radius)) = object_world_sphere(bounds, deformed) else {
            continue;
        };
        spheres.push((center, radius));
    }
    if spheres.is_empty() {
        return None;
    }

    let center = spheres
        .iter()
        .map(|(center, _)| *center)
        .fold(Vec3::ZERO, |sum, center| sum + center)
        / spheres.len() as f32;
    let radius = spheres
        .iter()
        .map(|(sphere_center, sphere_radius)| sphere_center.distance(center) + *sphere_radius)
        .fold(0.0_f32, f32::max);
    (center.is_finite() && radius.is_finite()).then_some((center, radius))
}

pub(crate) fn object_model_matrix(
    world: &World,
    object_index: usize,
    object: &RenderObject,
) -> Mat4 {
    if object.model_group().is_none() && object.parent_node().is_none() {
        return object.model_matrix();
    }
    world
        .object_id_at(object_index)
        .and_then(|object_id| world.group_model_matrix_for_id(object_id))
        .unwrap_or_else(|| object.model_matrix())
}

pub(crate) fn view_frustum_planes(view_projection: Mat4) -> Option<[glam::Vec4; 6]> {
    let columns = view_projection.to_cols_array_2d();
    let row = |index: usize| {
        glam::Vec4::new(
            columns[0][index],
            columns[1][index],
            columns[2][index],
            columns[3][index],
        )
    };
    let row0 = row(0);
    let row1 = row(1);
    let row2 = row(2);
    let row3 = row(3);
    let mut planes = [
        row3 + row0,
        row3 - row0,
        row3 + row1,
        row3 - row1,
        row2,
        row3 - row2,
    ];
    for plane in &mut planes {
        let length = plane.truncate().length();
        if !length.is_finite() || length <= f32::EPSILON {
            return None;
        }
        *plane /= length;
    }
    Some(planes)
}

#[inline]
pub(crate) fn sphere_in_frustum(center: Vec3, radius: f32, planes: &[glam::Vec4; 6]) -> bool {
    let center = center.extend(1.0);
    planes.iter().all(|plane| plane.dot(center) >= -radius)
}

#[cfg(test)]
pub(crate) fn object_visible_in_frustum(
    world_bounds: Option<(Vec3, f32)>,
    frustum: Option<&[glam::Vec4; 6]>,
) -> bool {
    world_bounds.is_none_or(|(center, radius)| {
        frustum.is_none_or(|planes| sphere_in_frustum(center, radius, planes))
    })
}

#[inline]
pub(crate) fn sphere_reaches_pixel_size(
    center: Vec3,
    radius: f32,
    camera_eye: Vec3,
    camera_forward: Vec3,
    render_height: u32,
    min_radius_pixels: f32,
) -> bool {
    if !center.is_finite()
        || !radius.is_finite()
        || radius <= 0.0
        || !camera_eye.is_finite()
        || !camera_forward.is_finite()
        || render_height == 0
        || !min_radius_pixels.is_finite()
    {
        return true;
    }
    let depth = (center - camera_eye).dot(camera_forward);
    if depth <= 0.0 {
        return true;
    }
    let vertical_fov_tangent = (45.0_f32.to_radians() * 0.5).tan();
    let pixel_radius = radius / depth * render_height as f32 / (2.0 * vertical_fov_tangent);
    pixel_radius >= min_radius_pixels
}

#[inline]
pub(crate) fn object_visible_at_detail_level(
    world_bounds: Option<(Vec3, f32)>,
    frustum: Option<&[glam::Vec4; 6]>,
    camera_eye: Vec3,
    camera_forward: Vec3,
    render_height: u32,
    min_radius_pixels: f32,
) -> bool {
    let Some((center, radius)) = world_bounds else {
        return true;
    };
    if let Some(planes) = frustum
        && !sphere_in_frustum(center, radius, planes)
    {
        return false;
    }
    sphere_reaches_pixel_size(
        center,
        radius,
        camera_eye,
        camera_forward,
        render_height,
        min_radius_pixels,
    )
}

pub(crate) fn select_lod_level(depth: f32, previous: Option<usize>) -> usize {
    if !depth.is_finite() {
        return previous.unwrap_or(0);
    }

    match previous {
        Some(0) if depth < 32.0 => 0,
        Some(0) if depth >= 62.0 => 2,
        Some(0) => 1,
        Some(1) if depth < 28.0 => 0,
        Some(1) if depth >= 62.0 => 2,
        Some(1) => 1,
        Some(2) if depth < 28.0 => 0,
        Some(2) if depth < 58.0 => 1,
        Some(2) => 2,
        _ if depth >= 60.0 => 2,
        _ if depth >= 30.0 => 1,
        _ => 0,
    }
}

#[cfg(test)]
pub(crate) fn object_in_view(
    bounds: Option<(Vec3, f32)>,
    model: Mat4,
    is_skinned: bool,
    view_projection: Mat4,
) -> bool {
    let frustum = view_frustum_planes(view_projection);
    let world_bounds = if is_skinned {
        None
    } else {
        object_world_sphere(bounds, model)
    };
    object_visible_in_frustum(world_bounds, frustum.as_ref())
}

#[cfg(test)]
pub(crate) fn sphere_in_view(center: Vec3, radius: f32, view_projection: Mat4) -> bool {
    view_frustum_planes(view_projection)
        .as_ref()
        .is_none_or(|planes| sphere_in_frustum(center, radius, planes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{MATERIAL_DEFAULT, MESH_CUBE};
    use crate::math::Transform;

    #[test]
    fn skinned_bounds_cover_all_skin_matrix_positions() {
        let bounds = Some((Vec3::ZERO, 1.0));
        let skins = [
            Mat4::from_translation(Vec3::new(-10.0, 0.0, 0.0)),
            Mat4::from_translation(Vec3::new(10.0, 0.0, 0.0)),
        ];

        let (center, radius) =
            skinned_world_sphere(bounds, Mat4::IDENTITY, &skins).expect("skin bounds");

        assert_eq!(center, Vec3::ZERO);
        assert!(radius >= 11.0);
        assert!(object_visible_in_frustum(
            Some((Vec3::ZERO, 1.0)),
            view_frustum_planes(Mat4::IDENTITY).as_ref(),
        ));
    }

    #[test]
    fn invalid_or_empty_skin_matrices_do_not_create_bounds() {
        let bounds = Some((Vec3::ZERO, 1.0));

        assert!(skinned_world_sphere(bounds, Mat4::IDENTITY, &[Mat4::ZERO]).is_none());
        assert!(skinned_world_sphere(bounds, Mat4::IDENTITY, &[]).is_none());
    }

    #[test]
    fn subpixel_instances_are_culled_but_close_instances_remain_visible() {
        let forward = Vec3::NEG_Z;
        assert!(!sphere_reaches_pixel_size(
            Vec3::new(0.0, 0.0, -100.0),
            0.02,
            Vec3::ZERO,
            forward,
            720,
            0.5,
        ));
        assert!(sphere_reaches_pixel_size(
            Vec3::new(0.0, 0.0, -10.0),
            0.1,
            Vec3::ZERO,
            forward,
            720,
            0.5,
        ));
    }

    #[test]
    fn lod_selection_uses_hysteresis_at_both_transitions() {
        assert_eq!(select_lod_level(30.0, None), 1);
        assert_eq!(select_lod_level(60.0, None), 2);

        assert_eq!(select_lod_level(31.0, Some(0)), 0);
        assert_eq!(select_lod_level(32.0, Some(0)), 1);
        assert_eq!(select_lod_level(29.0, Some(1)), 1);
        assert_eq!(select_lod_level(27.0, Some(1)), 0);

        assert_eq!(select_lod_level(61.0, Some(1)), 1);
        assert_eq!(select_lod_level(62.0, Some(1)), 2);
        assert_eq!(select_lod_level(59.0, Some(2)), 2);
        assert_eq!(select_lod_level(57.0, Some(2)), 1);
        assert_eq!(select_lod_level(f32::NAN, Some(2)), 2);
    }

    #[test]
    fn object_model_matrix_fast_path_preserves_standalone_and_group_transforms() {
        let mut world = World::new();
        let standalone = RenderObject::new(
            Transform::from_translation(Vec3::X),
            MESH_CUBE,
            MATERIAL_DEFAULT,
        );
        world.add_object(standalone.clone());
        assert_eq!(
            object_model_matrix(&world, 0, &standalone),
            standalone.model_matrix()
        );

        let parent = world.add_model_group(
            "Parent",
            std::path::PathBuf::from("model.glb"),
            Transform::from_translation(Vec3::new(0.0, 2.0, 0.0)),
        );
        let grouped = RenderObject::new(
            Transform::from_translation(Vec3::Z),
            MESH_CUBE,
            MATERIAL_DEFAULT,
        );
        let grouped_id = world.add_group_object(parent, grouped.clone()).unwrap();
        let grouped = world.get_object(grouped_id).unwrap();
        assert_eq!(
            object_model_matrix(&world, 1, grouped),
            world.model_group_world_matrix(parent) * grouped.model_matrix()
        );
    }

    #[test]
    fn projected_screen_bounds_are_conservative_and_occlude_only_covered_far_objects() {
        let view_projection = Mat4::IDENTITY;
        let occluder =
            project_world_sphere_to_screen(Some((Vec3::new(0.0, 0.0, 0.5), 0.25)), view_projection)
                .unwrap();
        let candidate =
            project_world_sphere_to_screen(Some((Vec3::new(0.0, 0.0, 1.0), 0.1)), view_projection)
                .unwrap();
        let side_candidate =
            project_world_sphere_to_screen(Some((Vec3::new(0.5, 0.0, 1.0), 0.1)), view_projection)
                .unwrap();
        let near_candidate =
            project_world_sphere_to_screen(Some((Vec3::new(0.0, 0.0, 0.5), 0.1)), view_projection)
                .unwrap();

        assert!(screen_bounds_occlude(candidate, &[occluder]));
        assert!(!screen_bounds_occlude(side_candidate, &[occluder]));
        assert!(!screen_bounds_occlude(near_candidate, &[occluder]));
    }

    #[test]
    fn transparent_sort_uses_camera_depth_instead_of_radial_distance() {
        use crate::core::{MaterialId, MeshId};
        use crate::renderer::batching::InstanceRaw;

        let camera_eye = Vec3::ZERO;
        let camera_forward = Vec3::X;
        let near_off_axis = Vec3::new(2.0, 100.0, 0.0);
        let far_on_axis = Vec3::new(10.0, 0.0, 0.0);
        let instance = InstanceRaw::from_model(Mat4::IDENTITY, 0, 0);
        let mut objects = vec![
            (
                transparent_depth(near_off_axis, camera_eye, camera_forward),
                0,
                MeshId(0),
                MaterialId(0),
                instance,
            ),
            (
                transparent_depth(far_on_axis, camera_eye, camera_forward),
                1,
                MeshId(1),
                MaterialId(1),
                instance,
            ),
        ];

        sort_transparent_objects(&mut objects);

        assert_eq!(objects[0].1, 1);
        assert_eq!(objects[1].1, 0);
    }

    #[test]
    fn offscreen_opaque_objects_are_still_prepared_for_shadow_pass() {
        assert!(should_prepare_instance(false, true));
        assert!(should_prepare_instance(true, false));
        assert!(!should_prepare_instance(false, false));
    }

    #[test]
    fn alpha_blended_opaque_materials_cast_cutout_shadows_but_transmission_does_not() {
        assert!(material_casts_shadow(0.0));
        assert!(!material_casts_shadow(0.5));
        assert!(is_transparent_material(2, 0.0));
        assert!(is_transparent_material(0, 0.5));
        assert!(uses_glass_pipeline(0.5));
        assert!(!uses_glass_pipeline(0.0));
    }

    #[test]
    fn directional_shadow_matrix_keeps_floor_and_object_bounds_in_view() {
        let ray_direction = Vec3::new(0.3, -1.0, 0.2).normalize();
        let floor_center = Vec3::new(0.0, -1.0, 0.0);
        let bounds = [
            (floor_center, 10.0),
            (Vec3::new(-2.0, -0.32, 0.0), 0.68),
            (Vec3::new(2.0, -0.32, 0.0), 0.68),
        ];
        let matrix = directional_shadow_matrix_for_bounds(ray_direction, &bounds);
        let up = if ray_direction.dot(Vec3::Y).abs() > 0.98 {
            Vec3::X
        } else {
            Vec3::Y
        };
        let light_orientation = crate::math::look_at_rh(Vec3::ZERO, ray_direction, up);
        let light_to_world = light_orientation.inverse();

        for (center, radius) in bounds {
            let light_center = light_orientation.transform_point3(center);
            for axis in [Vec3::X, Vec3::Y, Vec3::Z] {
                for sign in [-1.0, 1.0] {
                    let world_point =
                        light_to_world.transform_point3(light_center + axis * radius * sign);
                    let clip = matrix * world_point.extend(1.0);
                    let ndc = clip.truncate() / clip.w;
                    assert!((-1.0..=1.0).contains(&ndc.x));
                    assert!((-1.0..=1.0).contains(&ndc.y));
                    assert!((0.0..=1.0).contains(&ndc.z));
                }
            }
        }
    }
}
