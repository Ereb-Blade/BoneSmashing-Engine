use glam::Vec3;

use crate::renderer::material::MaterialParams;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RendererSettings {
    pub key_light_yaw_degrees: f32,
    pub key_light_elevation_degrees: f32,
    pub key_light_intensity: f32,
    pub fill_light_intensity: f32,
    pub environment_intensity: f32,
    pub exposure_ev: f32,
    pub shadows_enabled: bool,
    pub shadow_pcf_samples: u32,
    pub debug_view: u32,
    pub unlocked_fps: bool,
    pub render_scale: f32,
    pub msaa_samples: u32,
}

impl Default for RendererSettings {
    fn default() -> Self {
        Self {
            key_light_yaw_degrees: -142.0,
            key_light_elevation_degrees: -53.0,
            key_light_intensity: 2.0,
            fill_light_intensity: 0.25,
            environment_intensity: 0.85,
            exposure_ev: -0.5,
            shadows_enabled: true,
            shadow_pcf_samples: 8,
            debug_view: 0,
            unlocked_fps: false,
            render_scale: 0.75,
            msaa_samples: 1,
        }
    }
}

impl RendererSettings {
    pub(crate) fn key_light_direction(self) -> Vec3 {
        let yaw = self.key_light_yaw_degrees.to_radians();
        let elevation = self.key_light_elevation_degrees.to_radians();
        Vec3::new(
            yaw.cos() * elevation.cos(),
            elevation.sin(),
            yaw.sin() * elevation.cos(),
        )
    }
}

#[derive(Clone, PartialEq)]
pub struct RendererStateSnapshot {
    pub(crate) settings: RendererSettings,
    pub(crate) materials: Vec<MaterialParams>,
}

#[allow(dead_code)]
pub(crate) struct RendererProfileSnapshot {
    pub(crate) adapter_name: String,
    pub(crate) settings: RendererSettings,
    pub(crate) environment_name: String,
    pub(crate) environment_path: Option<String>,
    pub(crate) environment_mip_count: u32,
    pub(crate) surface_width: u32,
    pub(crate) surface_height: u32,
    pub(crate) render_width: u32,
    pub(crate) render_height: u32,
    pub(crate) estimated_asset_bounds_screen_percent: f32,
}

#[allow(dead_code)]
pub(crate) struct RendererEditorSnapshot<'a> {
    pub(crate) supported_msaa_samples: &'a [u32],
    pub(crate) environment_name: &'a str,
    pub(crate) environment_mip_count: u32,
    pub(crate) environment_is_loading: bool,
    pub(crate) material_labels: Vec<&'a str>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct RenderTimings {
    pub ui_cpu_ms: f32,
    pub world_update_cpu_ms: f32,
    pub animation_cpu_ms: f32,
    pub scene_cpu_ms: f32,
    pub world_transform_cpu_ms: f32,
    pub scene_traversal_cpu_ms: f32,
    pub batch_rebuild_cpu_ms: f32,
    pub draw_prep_cpu_ms: f32,
    pub acquire_cpu_ms: f32,
    pub encode_submit_cpu_ms: f32,
    pub gpu_frame_ms: Option<f32>,
    pub gpu_shadow_map_ms: Option<f32>,
    pub gpu_opaque_pass_ms: Option<f32>,
    pub gpu_transparent_pass_ms: Option<f32>,
    pub gpu_glass_pass_ms: Option<f32>,
    pub gpu_postprocess_pass_ms: Option<f32>,
    pub gpu_sample_id: u64,
    pub draw_calls: usize,
    pub triangle_count: usize,
    pub active_meshes: usize,
    pub active_materials: usize,
    pub render_batches: usize,
    pub active_instances: usize,
}
