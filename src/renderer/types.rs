use crate::asset::MaterialParams;
pub use crate::render_settings::RendererSettings;

#[derive(Clone, PartialEq)]
pub struct RendererStateSnapshot {
    pub(crate) settings: RendererSettings,
    pub(crate) materials: Vec<MaterialParams>,
}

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

pub(crate) struct RendererEditorSnapshot<'a> {
    pub(crate) supported_msaa_samples: &'a [u32],
    pub(crate) meshes: &'a [crate::renderer::mesh::Mesh],
    pub(crate) environment_name: &'a str,
    pub(crate) environment_mip_count: u32,
    pub(crate) environment_is_loading: bool,
    pub(crate) material_labels: Vec<&'a str>,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct LodLevelStats {
    pub(crate) instances: usize,
    pub(crate) triangles: usize,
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
    pub(crate) lod_levels: [LodLevelStats; 3],
}
