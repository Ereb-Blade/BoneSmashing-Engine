use crate::camera::Camera;
use crate::config::Z_NEAR;
use crate::renderer::culling::shadow_casting_spotlight_indices;
use crate::renderer::mesh::Mesh;
use crate::renderer::types::RendererSettings;
use crate::scene::{LocalLightKind, MAX_LOCAL_LIGHTS, World};
use glam::Vec3;

#[repr(C)]
#[derive(Copy, Clone, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct LocalLightUniform {
    pub position_range: [f32; 4],
    pub color_intensity: [f32; 4],
    pub direction_type: [f32; 4],
    pub spot_angles: [f32; 4],
}

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
pub struct LightUniform {
    pub direction_intensity: [f32; 4],
    pub color: [f32; 4],
    pub fill_direction_intensity: [f32; 4],
    pub fill_color: [f32; 4],
    pub ambient_top: [f32; 4],
    pub render_options: [f32; 4],
    pub local_light_info: [u32; 4],
    pub local_lights: [LocalLightUniform; MAX_LOCAL_LIGHTS],
}

pub(super) fn build_light_uniform(settings: RendererSettings, world: &World) -> LightUniform {
    let key_direction = settings.key_light_direction();
    let shadow_spotlight_indices = shadow_casting_spotlight_indices(world);
    let mut lights = [LocalLightUniform::default(); MAX_LOCAL_LIGHTS];
    let mut light_count = 0_u32;
    for (index, light) in world.local_lights().iter().enumerate() {
        if !world.is_local_light_active(index) {
            continue;
        }
        debug_assert!((light_count as usize) < MAX_LOCAL_LIGHTS);
        let position = world
            .local_light_world_position(index)
            .expect("light index comes from the same world");
        let direction = world
            .local_light_world_direction(index)
            .expect("light index comes from the same world");
        lights[light_count as usize] = LocalLightUniform {
            position_range: [position.x, position.y, position.z, light.range],
            color_intensity: [
                light.color[0],
                light.color[1],
                light.color[2],
                light.intensity,
            ],
            direction_type: [
                direction.x,
                direction.y,
                direction.z,
                if light.kind == LocalLightKind::Spot {
                    1.0
                } else {
                    0.0
                },
            ],
            spot_angles: [
                light.inner_cone_degrees.to_radians().cos(),
                light.outer_cone_degrees.to_radians().cos(),
                shadow_spotlight_indices
                    .iter()
                    .position(|spotlight| *spotlight == Some(index))
                    .map_or(0.0, |slot| (slot + 1) as f32),
                0.0,
            ],
        };
        light_count += 1;
    }

    LightUniform {
        direction_intensity: [
            key_direction.x,
            key_direction.y,
            key_direction.z,
            settings.key_light_intensity,
        ],
        color: [
            1.0,
            0.92,
            0.78,
            if settings.shadows_enabled { 1.0 } else { 0.0 },
        ],
        fill_direction_intensity: [0.55, -0.3, 0.65, settings.fill_light_intensity],
        fill_color: [0.62, 0.76, 1.0, settings.debug_view as f32],
        ambient_top: [0.0, 0.0, 0.0, settings.environment_intensity],
        render_options: [
            settings.shadow_pcf_samples as f32,
            0.0,
            0.0,
            settings.exposure_ev,
        ],
        local_light_info: [light_count, 0, 0, 0],
        local_lights: lights,
    }
}

pub(super) fn estimated_screen_coverage_percent(
    camera: &Camera,
    meshes: &[Mesh],
    world: &World,
) -> f32 {
    let tan_half_fov = (45.0_f32.to_radians() * 0.5).tan();
    if !camera.aspect.is_finite() || camera.aspect <= 0.0 || tan_half_fov <= 0.0 {
        return 0.0;
    }
    let forward = Vec3::new(
        camera.yaw.cos() * camera.pitch.cos(),
        camera.pitch.sin(),
        camera.yaw.sin() * camera.pitch.cos(),
    )
    .normalize_or_zero();
    let view_projection = camera.build_view_projection_matrix();
    let mut rectangles = Vec::new();
    for (index, object) in world.objects().iter().enumerate() {
        if world
            .object_id_at(index)
            .is_some_and(|id| !world.is_object_active(id))
        {
            continue;
        }
        if object.asset_source().is_none() {
            continue;
        }
        let Some(mesh) = meshes.get(object.mesh_id.0) else {
            continue;
        };
        let model_matrix = world.group_model_matrix(object);
        let center = model_matrix.transform_point3(mesh.bounds_center);
        let scale = model_matrix
            .x_axis
            .truncate()
            .length()
            .max(model_matrix.y_axis.truncate().length())
            .max(model_matrix.z_axis.truncate().length());
        let radius = mesh.bounds_radius * scale;
        let depth = (center - camera.eye).dot(forward);
        if !radius.is_finite() || !depth.is_finite() || depth + radius < Z_NEAR {
            continue;
        }
        if depth - radius <= Z_NEAR {
            return 100.0;
        }

        let clip = view_projection * center.extend(1.0);
        if !clip.w.is_finite() || clip.w <= 0.0 {
            continue;
        }
        let center_x = (clip.x / clip.w + 1.0) * 0.5;
        let center_y = (1.0 - clip.y / clip.w) * 0.5;
        let radius_x = radius / (2.0 * depth * tan_half_fov * camera.aspect);
        let radius_y = radius / (2.0 * depth * tan_half_fov);
        let rect = (
            (center_x - radius_x).clamp(0.0, 1.0),
            (center_y - radius_y).clamp(0.0, 1.0),
            (center_x + radius_x).clamp(0.0, 1.0),
            (center_y + radius_y).clamp(0.0, 1.0),
        );
        if rect.2 > rect.0 && rect.3 > rect.1 {
            rectangles.push(rect);
        }
    }
    (rectangle_union_area(&rectangles) * 100.0).clamp(0.0, 100.0)
}

pub(super) fn rectangle_union_area(rectangles: &[(f32, f32, f32, f32)]) -> f32 {
    let mut x_edges: Vec<_> = rectangles
        .iter()
        .flat_map(|rect| [rect.0, rect.2])
        .collect();
    x_edges.sort_by(f32::total_cmp);
    x_edges.dedup_by(|left, right| (*left - *right).abs() <= f32::EPSILON);

    let mut area = 0.0;
    for edge_pair in x_edges.windows(2) {
        let (left, right) = (edge_pair[0], edge_pair[1]);
        if right <= left {
            continue;
        }
        let mut y_intervals: Vec<_> = rectangles
            .iter()
            .filter(|rect| rect.0 < right && rect.2 > left)
            .map(|rect| (rect.1, rect.3))
            .collect();
        y_intervals.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut covered_height = 0.0;
        let mut current = None;
        for (top, bottom) in y_intervals {
            match current {
                Some((start, end)) if top <= end => current = Some((start, end.max(bottom))),
                Some((start, end)) => {
                    covered_height += end - start;
                    current = Some((top, bottom));
                }
                None => current = Some((top, bottom)),
            }
        }
        if let Some((start, end)) = current {
            covered_height += end - start;
        }
        area += (right - left) * covered_height;
    }
    area.clamp(0.0, 1.0)
}
