#![allow(
    clippy::large_enum_variant,
    clippy::too_many_arguments,
    clippy::type_complexity,
    clippy::collapsible_if
)]

use glam::{Mat4, Vec3};

mod frame;
mod passes;
use frame::PreparedFrame;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use wgpu::util::DeviceExt;
use winit::window::Window;

use crate::asset::LoadedAsset;
use crate::asset::gltf::{GltfModelData, LoadedGltfModel};
use crate::asset::material::{MATERIAL_TEXTURE_BASE_COLOR, MaterialParams};
use crate::asset::mesh::MeshData;
use crate::asset::prepared::CpuPreparedAsset;
pub use crate::asset::{ParsedAsset, parse_asset};
use crate::camera::{Camera, CameraUniform};
use crate::config::Z_NEAR;
use crate::core::{MaterialId, MeshId};
use crate::renderer::assets::{AssetUploadContext, remap_retained_assets};
use crate::renderer::batching::{
    DrawBatch, InstanceRaw, ShadowBatch, TransparentObject, rebuild_draw_batches,
};
use crate::renderer::culling::{
    directional_shadow_matrix, directional_shadow_matrix_for_bounds, is_transparent_material,
    material_casts_shadow, object_model_matrix, object_visible_at_detail_level,
    object_world_sphere, project_world_sphere_to_screen, screen_bounds_occlude, select_lod_level,
    shadow_casting_spotlight_indices, should_prepare_instance, skinned_world_sphere,
    sort_transparent_objects, spotlight_shadow_matrix_for_world, transparent_depth,
    uses_glass_pipeline, view_frustum_planes,
};
#[cfg(test)]
use crate::renderer::culling::{object_in_view, sphere_in_view, spotlight_shadow_matrix};
use crate::renderer::environment::{
    Environment, EnvironmentLoadState, create_environment_bind_group, persisted_environment_path,
};
use crate::renderer::material::{GpuMaterialParams, Material};
use crate::renderer::mesh::{Mesh, MorphDelta};
use crate::renderer::pipeline::{HDR_FORMAT, RenderPipelineBundle};
use crate::renderer::resources::*;
use crate::renderer::timing::*;
pub(crate) use crate::renderer::types::{
    LodLevelStats, RendererEditorSnapshot, RendererProfileSnapshot,
};
pub use crate::renderer::types::{RenderTimings, RendererSettings, RendererStateSnapshot};
use crate::scene::{
    LocalLightKind, MAX_LOCAL_LIGHTS, MAX_LOCAL_SHADOW_SPOTLIGHTS, ObjectId, RenderObject, World,
};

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

fn build_light_uniform(settings: RendererSettings, world: &World) -> LightUniform {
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

fn estimated_screen_coverage_percent(camera: &Camera, meshes: &[Mesh], world: &World) -> f32 {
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

fn rectangle_union_area(rectangles: &[(f32, f32, f32, f32)]) -> f32 {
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

const INITIAL_INSTANCE_CAPACITY: usize = 256;
const INITIAL_SKIN_MATRIX_CAPACITY: usize = 256;
const INITIAL_MORPH_WEIGHT_CAPACITY: usize = 64;

struct SharedBindGroups {
    shared: wgpu::BindGroup,
    shadow: wgpu::BindGroup,
    spot_shadows: [wgpu::BindGroup; MAX_LOCAL_SHADOW_SPOTLIGHTS],
}

struct PreparedMorphTargetUpload {
    buffer: wgpu::Buffer,
    capacity: usize,
    bind_groups: SharedBindGroups,
}

fn commit_staged_asset_batch<T, M, A, P>(
    active_meshes: &mut Vec<M>,
    active_materials: &mut Vec<A>,
    mut staged_meshes: Vec<M>,
    mut staged_materials: Vec<A>,
    upload_result: Result<(T, P), String>,
    gpu_result: Result<(), String>,
) -> Result<(T, P), String> {
    let (loaded, prepared) = match (upload_result, gpu_result) {
        (Ok(staged), Ok(())) => staged,
        (Err(upload_error), Err(gpu_error)) => {
            return Err(format!("{upload_error}; {gpu_error}"));
        }
        (Err(upload_error), Ok(())) => return Err(upload_error),
        (Ok(_), Err(gpu_error)) => return Err(gpu_error),
    };

    active_meshes.append(&mut staged_meshes);
    active_materials.append(&mut staged_materials);
    Ok((loaded, prepared))
}

pub(crate) struct GpuAssetStager {
    device: wgpu::Device,
    queue: wgpu::Queue,
    texture_bind_group_layout: wgpu::BindGroupLayout,
    mesh_id_base: usize,
    material_id_base: usize,
    morph_delta_record_count: usize,
}

pub(crate) struct StagedGpuBatch {
    pub(crate) meshes: Vec<Mesh>,
    pub(crate) materials: Vec<Material>,
    mesh_id_base: usize,
    material_id_base: usize,
    morph_delta_record_count_base: usize,
    morph_delta_record_count: usize,
}

impl GpuAssetStager {
    pub(crate) fn stage(
        &mut self,
        prepared: CpuPreparedAsset,
        path: &Path,
    ) -> Result<(LoadedAsset, StagedGpuBatch), String> {
        let mesh_id_base = self.mesh_id_base;
        let material_id_base = self.material_id_base;
        let mut staged_meshes = Vec::new();
        let mut staged_materials = Vec::new();
        let mut staged_record_count = self.morph_delta_record_count;

        self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        self.device.push_error_scope(wgpu::ErrorFilter::Internal);
        let upload_result = {
            let mut context = AssetUploadContext {
                device: &self.device,
                queue: &self.queue,
                texture_bind_group_layout: &self.texture_bind_group_layout,
                meshes: &mut staged_meshes,
                materials: &mut staged_materials,
                morph_delta_record_count: &mut staged_record_count,
                mesh_id_base,
                material_id_base,
                cancellation: None,
            };
            context.upload_prepared_asset(prepared, path)
        };
        let internal_error = pollster::block_on(self.device.pop_error_scope());
        let out_of_memory_error = pollster::block_on(self.device.pop_error_scope());
        let validation_error = pollster::block_on(self.device.pop_error_scope());
        let errors = [
            internal_error.map(|error| format!("internal GPU error: {error}")),
            out_of_memory_error.map(|error| format!("GPU out-of-memory error: {error}")),
            validation_error.map(|error| format!("GPU validation error: {error}")),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
        let gpu_result = if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        };
        let loaded = match (upload_result, gpu_result) {
            (Ok(staged), Ok(())) => staged,
            (Err(upload_error), Err(gpu_error)) => {
                return Err(format!("{upload_error}; {gpu_error}"));
            }
            (Err(upload_error), Ok(())) => return Err(upload_error),
            (Ok(_), Err(gpu_error)) => return Err(gpu_error),
        };
        let morph_delta_record_count_base = self.morph_delta_record_count;
        self.morph_delta_record_count = staged_record_count;
        self.mesh_id_base += staged_meshes.len();
        self.material_id_base += staged_materials.len();
        Ok((
            loaded,
            StagedGpuBatch {
                meshes: staged_meshes,
                materials: staged_materials,
                mesh_id_base,
                material_id_base,
                morph_delta_record_count_base,
                morph_delta_record_count: staged_record_count,
            },
        ))
    }
}

pub struct Renderer {
    surface: wgpu::Surface<'static>,
    pub device: wgpu::Device,
    surface_ready: bool,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    adapter_name: String,
    shader: wgpu::ShaderModule,
    pipeline: wgpu::RenderPipeline,
    transparent_pipeline: wgpu::RenderPipeline,
    glass_pipeline: wgpu::RenderPipeline,
    outline_pipeline: wgpu::RenderPipeline,
    outline_edge_pipeline: wgpu::RenderPipeline,
    skybox_pipeline: wgpu::RenderPipeline,
    shadow_pipeline: wgpu::RenderPipeline,
    postprocess_pipeline: wgpu::RenderPipeline,
    pipeline_layout: wgpu::PipelineLayout,
    glass_pipeline_layout: wgpu::PipelineLayout,
    texture_bind_group_layout: wgpu::BindGroupLayout,
    shared_bind_group_layout: wgpu::BindGroupLayout,
    shadow_bind_group_layout: wgpu::BindGroupLayout,
    pub meshes: Vec<Mesh>,
    pub materials: Vec<Material>,
    instance_buffer: wgpu::Buffer,
    instance_capacity: usize,
    morph_delta_buffer: wgpu::Buffer,
    morph_delta_capacity: usize,
    morph_delta_record_count: usize,
    morph_weight_buffer: wgpu::Buffer,
    morph_weight_capacity: usize,
    plane_outline_index_buffer: wgpu::Buffer,
    shadow_instance_buffer: wgpu::Buffer,
    shadow_instance_capacity: usize,
    camera_buffer: wgpu::Buffer,
    _light_buffer: wgpu::Buffer,
    shared_bind_group: wgpu::BindGroup,
    shadow_shared_bind_group: wgpu::BindGroup,
    spot_shadow_render_bind_groups: [wgpu::BindGroup; MAX_LOCAL_SHADOW_SPOTLIGHTS],
    skin_buffer: wgpu::Buffer,
    skin_matrix_capacity: usize,
    shadow_matrix_buffer: wgpu::Buffer,
    shadow_view: wgpu::TextureView,
    spot_shadow_matrix_buffer: wgpu::Buffer,
    spot_shadow_render_matrix_buffers: [wgpu::Buffer; MAX_LOCAL_SHADOW_SPOTLIGHTS],
    _spot_shadow_texture: wgpu::Texture,
    spot_shadow_view: wgpu::TextureView,
    spot_shadow_render_views: [wgpu::TextureView; MAX_LOCAL_SHADOW_SPOTLIGHTS],
    shadow_sampler: wgpu::Sampler,
    environment: Environment,
    environment_bind_group: wgpu::BindGroup,
    _scene_color_texture: wgpu::Texture,
    scene_color_view: wgpu::TextureView,
    _scene_color_sampler: wgpu::Sampler,
    scene_color_bind_group: wgpu::BindGroup,
    _hdr_output_texture: wgpu::Texture,
    hdr_output_view: wgpu::TextureView,
    _postprocess_sampler: wgpu::Sampler,
    postprocess_bind_group: wgpu::BindGroup,
    environment_bind_group_layout: wgpu::BindGroupLayout,
    scene_color_bind_group_layout: wgpu::BindGroupLayout,
    _temporal_history_texture: wgpu::Texture,
    _temporal_history_view: wgpu::TextureView,
    previous_camera_view_projection: Mat4,
    temporal_history_valid: bool,
    settings: RendererSettings,
    supported_msaa_samples: Vec<u32>,
    depth_view: wgpu::TextureView,
    msaa_view: Option<wgpu::TextureView>,
    missing_mesh_warnings: HashSet<MeshId>,
    missing_material_warnings: HashSet<MaterialId>,
    shadow_bounds: Vec<(Vec3, f32)>,
    lod_levels_by_object_id: Vec<Option<(MeshId, usize)>>,
    batches: HashMap<(MeshId, MaterialId, usize), Vec<InstanceRaw>>,
    shadow_batches: HashMap<(MeshId, MaterialId), Vec<InstanceRaw>>,
    outline_instances_by_mesh: HashMap<MeshId, Vec<InstanceRaw>>,
    outline_mesh_order: Vec<MeshId>,
    transparent_objects: Vec<TransparentObject>,
    skin_matrices: Vec<Mat4>,
    morph_weights: Vec<f32>,
    object_model_matrices: Vec<Mat4>,
    all_instances: Vec<InstanceRaw>,
    shadow_instances: Vec<InstanceRaw>,
    draw_batches: Vec<DrawBatch>,
    outline_batches: Vec<(MeshId, std::ops::Range<u32>)>,
    shadow_draw_batches: Vec<ShadowBatch>,
    active_mesh_ids: HashSet<MeshId>,
    active_material_ids: HashSet<MaterialId>,
    cached_shadow_instances: Vec<InstanceRaw>,
    cached_shadow_skin_matrices: Vec<Mat4>,
    cached_shadow_morph_weights: Vec<f32>,
    cached_shadow_batches: Vec<ShadowBatch>,
    cached_shadow_matrix: Mat4,
    cached_spot_shadow_matrices: [Mat4; MAX_LOCAL_SHADOW_SPOTLIGHTS],
    shadow_cache_valid: bool,
    shadow_content_cache_valid: bool,
    spot_shadow_cache_valid: [bool; MAX_LOCAL_SHADOW_SPOTLIGHTS],
    timings: RenderTimings,
    gpu_timestamp_profiler: Option<GpuTimestampProfiler>,
    environment_load: EnvironmentLoadState,
}

impl Renderer {
    pub async fn new(window: Arc<Window>) -> Result<Self, String> {
        let size = window.inner_size();
        let instance = wgpu::Instance::default();
        let surface = instance
            .create_surface(window.clone())
            .map_err(|error| format!("Could not create window surface: {error}"))?;

        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: Some(&surface),
                force_fallback_adapter: false,
            })
            .await
            .map_err(|error| format!("Could not find a suitable GPU adapter: {error:?}"))?;
        let adapter_name = adapter.get_info().name;

        let mut device_descriptor = wgpu::DeviceDescriptor::default();
        let required_sampled_textures = 18;
        if adapter.limits().max_sampled_textures_per_shader_stage < required_sampled_textures {
            return Err(
                "GPU does not support the 18 sampled textures per shader stage required by material rendering"
                    .to_owned(),
            );
        }
        device_descriptor
            .required_limits
            .max_sampled_textures_per_shader_stage = required_sampled_textures;
        let adapter_limits = adapter.limits();
        device_descriptor
            .required_limits
            .max_storage_buffer_binding_size = adapter_limits.max_storage_buffer_binding_size;
        device_descriptor.required_limits.max_buffer_size = adapter_limits.max_buffer_size;
        let adapter_features = adapter.features();
        if adapter_features.contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES) {
            device_descriptor.required_features |=
                wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES;
        }
        let timestamp_features = gpu_timestamp_features(adapter_features);
        device_descriptor.required_features |= timestamp_features;
        let (device, queue) = adapter
            .request_device(&device_descriptor)
            .await
            .map_err(|error| format!("Could not create GPU device: {error}"))?;
        let gpu_timestamp_profiler = if timestamp_features.is_empty() {
            None
        } else {
            GpuTimestampProfiler::new(&device, &queue)
        };
        device.on_uncaptured_error(Box::new(move |error| {
            eprintln!("GPU uncaptured error: {error:?}");
        }));
        let supported_msaa_samples = supported_msaa_sample_counts(&adapter);
        let mut settings = RendererSettings::default();
        if !supported_msaa_samples.contains(&settings.msaa_samples) {
            settings.msaa_samples = default_msaa_sample_count(&supported_msaa_samples);
        }

        let caps = surface.get_capabilities(&adapter);
        let format = select_surface_format(&caps)?;
        let alpha_mode = select_alpha_mode(&caps)?;
        let present_mode = select_present_mode(&caps)?;

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode,
            alpha_mode,
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &config);

        let depth_view =
            create_depth_view(&device, config.width, config.height, settings.msaa_samples);
        let msaa_view = create_msaa_color_view(
            &device,
            config.width,
            config.height,
            HDR_FORMAT,
            settings.msaa_samples,
        );
        let camera_uniform = CameraUniform::new();
        let camera_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("camera buffer"),
            contents: bytemuck::bytes_of(&camera_uniform),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let light_uniform = build_light_uniform(settings, &World::new());
        let light_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("light buffer"),
            contents: bytemuck::bytes_of(&light_uniform),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        // Создаем пайплайн и бинд-групп лейауты через модуль pipeline
        let pipeline_bundle = RenderPipelineBundle::new(&device, format, settings.msaa_samples);
        let SceneColorTargets {
            scene_color_texture,
            scene_color_view,
            scene_color_sampler,
            scene_color_bind_group,
            hdr_output_texture,
            hdr_output_view,
            postprocess_sampler,
            postprocess_bind_group,
            temporal_history_texture,
            temporal_history_view,
        } = SceneColorTargets::new(
            &device,
            &pipeline_bundle.scene_color_bind_group_layout,
            config.width,
            config.height,
            HDR_FORMAT,
        );
        let environment = Environment::fallback(&device, &queue);
        let environment_bind_group = create_environment_bind_group(
            &device,
            &pipeline_bundle.environment_bind_group_layout,
            &environment,
        );

        let skin_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("skin matrix buffer"),
            size: (INITIAL_SKIN_MATRIX_CAPACITY * std::mem::size_of::<Mat4>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let morph_delta_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("morph target delta buffer"),
            contents: bytemuck::bytes_of(&MorphDelta::default()),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        });
        let initial_morph_weights = vec![0.0_f32; INITIAL_MORPH_WEIGHT_CAPACITY];
        let morph_weight_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("morph weight buffer"),
            contents: bytemuck::cast_slice(&initial_morph_weights),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        });
        let instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("instance buffer"),
            size: (INITIAL_INSTANCE_CAPACITY * std::mem::size_of::<InstanceRaw>())
                as wgpu::BufferAddress,
            usage: wgpu::BufferUsages::VERTEX
                | wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let shadow_instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("shadow instance buffer"),
            size: (INITIAL_INSTANCE_CAPACITY * std::mem::size_of::<InstanceRaw>())
                as wgpu::BufferAddress,
            usage: wgpu::BufferUsages::VERTEX
                | wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let shadow_matrix = directional_shadow_matrix(settings.key_light_direction());
        let shadow_matrix_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("shadow matrix buffer"),
            contents: bytemuck::bytes_of(&shadow_matrix.to_cols_array_2d()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let spot_shadow_matrix_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("spotlight shadow matrices buffer"),
            size: LOCAL_SHADOW_MATRIX_BUFFER_SIZE,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let spot_shadow_render_matrix_buffers = std::array::from_fn(|_| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("spotlight shadow render matrix buffer"),
                contents: bytemuck::bytes_of(&Mat4::IDENTITY.to_cols_array_2d()),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            })
        });
        let shadow_view = create_shadow_view(&device, "directional shadow map", SHADOW_MAP_SIZE);
        let (spot_shadow_texture, spot_shadow_view, spot_shadow_render_views) =
            create_local_shadow_views(&device);
        let shadow_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("shadow comparison sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Nearest,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });
        let shared_bind_group = create_shared_bind_group(
            &device,
            &pipeline_bundle.shared_bind_group_layout,
            &camera_buffer,
            &light_buffer,
            &skin_buffer,
            &morph_delta_buffer,
            &morph_weight_buffer,
            &instance_buffer,
            &shadow_matrix_buffer,
            &shadow_view,
            &spot_shadow_matrix_buffer,
            &spot_shadow_view,
            &shadow_sampler,
        );
        let shadow_shared_bind_group = create_shadow_bind_group(
            &device,
            &pipeline_bundle.shadow_bind_group_layout,
            &skin_buffer,
            &morph_delta_buffer,
            &morph_weight_buffer,
            &shadow_instance_buffer,
            &shadow_matrix_buffer,
        );
        let spot_shadow_render_bind_groups = std::array::from_fn(|slot| {
            create_shadow_bind_group(
                &device,
                &pipeline_bundle.shadow_bind_group_layout,
                &skin_buffer,
                &morph_delta_buffer,
                &morph_weight_buffer,
                &shadow_instance_buffer,
                &spot_shadow_render_matrix_buffers[slot],
            )
        });

        // Создание материалов через удобные методы Material
        let default_material = Material::from_image_bytes_with_linear_gain(
            &device,
            &queue,
            &pipeline_bundle.texture_bind_group_layout,
            include_bytes!("../../assets/textures/dark_grey.jpg"),
            4.0,
            MaterialParams {
                base_color: [1.0, 1.0, 1.0, 1.0],
                roughness: 0.92,
                metallic: 0.0,
                specular_factor: 0.0,
                texture_flags: MATERIAL_TEXTURE_BASE_COLOR,
                ..Default::default()
            },
            Some("dark grey floor"),
        )
        .map_err(|error| format!("Could not create default material: {error}"))?;

        let red_material = Material::solid_color(
            &device,
            &queue,
            &pipeline_bundle.texture_bind_group_layout,
            [255, 255, 255, 255],
            MaterialParams {
                base_color: [1.0, 0.15, 0.15, 1.0],
                roughness: 0.15,
                metallic: 0.8,
                ..Default::default()
            },
            Some("shiny_red_texture"),
        );

        let chrome_material = Material::solid_color(
            &device,
            &queue,
            &pipeline_bundle.texture_bind_group_layout,
            [255, 255, 255, 255],
            MaterialParams {
                base_color: [0.98, 0.99, 1.0, 1.0],
                roughness: 0.12,
                metallic: 1.0,
                ..Default::default()
            },
            Some("polished chrome"),
        );

        let silver_material = Material::solid_color(
            &device,
            &queue,
            &pipeline_bundle.texture_bind_group_layout,
            [255, 255, 255, 255],
            MaterialParams {
                base_color: [0.92, 0.95, 1.0, 1.0],
                roughness: 0.045,
                metallic: 1.0,
                ..Default::default()
            },
            Some("polished silver"),
        );

        let gold_material = Material::solid_color(
            &device,
            &queue,
            &pipeline_bundle.texture_bind_group_layout,
            [255, 255, 255, 255],
            MaterialParams {
                base_color: [1.0, 0.71, 0.24, 1.0],
                roughness: 0.055,
                metallic: 1.0,
                ..Default::default()
            },
            Some("polished gold"),
        );

        let glass_material = Material::solid_color(
            &device,
            &queue,
            &pipeline_bundle.texture_bind_group_layout,
            [255, 255, 255, 255],
            MaterialParams {
                base_color: [0.98, 0.995, 1.0, 1.0],
                roughness: 0.035,
                metallic: 0.0,
                transmission_factor: 1.0,
                alpha_mode: 2,
                ..Default::default()
            },
            Some("clear glass"),
        );

        let materials = vec![
            default_material,
            red_material,
            chrome_material,
            silver_material,
            gold_material,
            glass_material,
        ];
        let meshes = vec![
            Mesh::cube(&device),
            Mesh::plane(&device, 20.0),
            Mesh::sphere(&device, 96, 48),
        ];

        let plane_outline_index_buffer =
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("plane outline edge indices"),
                contents: bytemuck::cast_slice(&[0_u32, 1, 1, 2, 2, 3, 3, 0]),
                usage: wgpu::BufferUsages::INDEX,
            });

        let mut renderer = Self {
            surface,
            device,
            surface_ready: size.width > 0 && size.height > 0,
            queue,
            config,
            adapter_name,
            shader: pipeline_bundle.shader,
            pipeline: pipeline_bundle.pipeline,
            transparent_pipeline: pipeline_bundle.transparent_pipeline,
            glass_pipeline: pipeline_bundle.glass_pipeline,
            outline_pipeline: pipeline_bundle.outline_pipeline,
            outline_edge_pipeline: pipeline_bundle.outline_edge_pipeline,
            skybox_pipeline: pipeline_bundle.skybox_pipeline,
            pipeline_layout: pipeline_bundle.pipeline_layout,
            glass_pipeline_layout: pipeline_bundle.glass_pipeline_layout,
            shadow_pipeline: pipeline_bundle.shadow_pipeline,
            postprocess_pipeline: pipeline_bundle.postprocess_pipeline,
            texture_bind_group_layout: pipeline_bundle.texture_bind_group_layout,
            shared_bind_group_layout: pipeline_bundle.shared_bind_group_layout,
            shadow_bind_group_layout: pipeline_bundle.shadow_bind_group_layout,
            meshes,
            materials,
            instance_buffer,
            instance_capacity: INITIAL_INSTANCE_CAPACITY,
            morph_delta_buffer,
            morph_delta_capacity: 1,
            morph_delta_record_count: 0,
            morph_weight_buffer,
            morph_weight_capacity: INITIAL_MORPH_WEIGHT_CAPACITY,
            plane_outline_index_buffer,
            shadow_instance_buffer,
            shadow_instance_capacity: INITIAL_INSTANCE_CAPACITY,
            camera_buffer,
            _light_buffer: light_buffer,
            shared_bind_group,
            shadow_shared_bind_group,
            spot_shadow_render_bind_groups,
            skin_buffer,
            skin_matrix_capacity: INITIAL_SKIN_MATRIX_CAPACITY,
            shadow_matrix_buffer,
            shadow_view,
            spot_shadow_matrix_buffer,
            spot_shadow_render_matrix_buffers,
            _spot_shadow_texture: spot_shadow_texture,
            spot_shadow_view,
            spot_shadow_render_views,
            shadow_sampler,
            environment,
            environment_bind_group,
            environment_bind_group_layout: pipeline_bundle.environment_bind_group_layout,
            scene_color_bind_group_layout: pipeline_bundle.scene_color_bind_group_layout,
            _temporal_history_texture: temporal_history_texture,
            _temporal_history_view: temporal_history_view,
            previous_camera_view_projection: Mat4::IDENTITY,
            temporal_history_valid: false,
            settings,
            supported_msaa_samples,
            depth_view,
            msaa_view,
            _scene_color_texture: scene_color_texture,
            scene_color_view,
            _scene_color_sampler: scene_color_sampler,
            scene_color_bind_group,
            _hdr_output_texture: hdr_output_texture,
            hdr_output_view,
            _postprocess_sampler: postprocess_sampler,
            postprocess_bind_group,
            missing_mesh_warnings: HashSet::new(),
            missing_material_warnings: HashSet::new(),
            shadow_bounds: Vec::new(),
            lod_levels_by_object_id: Vec::new(),
            batches: HashMap::new(),
            shadow_batches: HashMap::new(),
            outline_instances_by_mesh: HashMap::new(),
            outline_mesh_order: Vec::new(),
            transparent_objects: Vec::new(),
            skin_matrices: Vec::with_capacity(INITIAL_SKIN_MATRIX_CAPACITY),
            morph_weights: Vec::with_capacity(INITIAL_MORPH_WEIGHT_CAPACITY),
            object_model_matrices: Vec::new(),
            all_instances: Vec::new(),
            shadow_instances: Vec::new(),
            draw_batches: Vec::new(),
            outline_batches: Vec::new(),
            shadow_draw_batches: Vec::new(),
            active_mesh_ids: HashSet::new(),
            active_material_ids: HashSet::new(),
            cached_shadow_instances: Vec::new(),
            cached_shadow_skin_matrices: Vec::new(),
            cached_shadow_morph_weights: Vec::new(),
            cached_shadow_batches: Vec::new(),
            cached_shadow_matrix: Mat4::IDENTITY,
            cached_spot_shadow_matrices: [Mat4::IDENTITY; MAX_LOCAL_SHADOW_SPOTLIGHTS],
            shadow_cache_valid: false,
            shadow_content_cache_valid: false,
            spot_shadow_cache_valid: [false; MAX_LOCAL_SHADOW_SPOTLIGHTS],
            timings: RenderTimings::default(),
            gpu_timestamp_profiler,
            environment_load: EnvironmentLoadState::new(),
        };
        renderer.start_initial_environment_load();
        Ok(renderer)
    }

    pub(super) fn rebuild_shared_bind_groups(&mut self) {
        let bind_groups = self.create_shared_bind_groups(&self.morph_delta_buffer);
        self.shared_bind_group = bind_groups.shared;
        self.shadow_shared_bind_group = bind_groups.shadow;
        self.spot_shadow_render_bind_groups = bind_groups.spot_shadows;
    }

    fn create_shared_bind_groups(&self, morph_delta_buffer: &wgpu::Buffer) -> SharedBindGroups {
        let shared = create_shared_bind_group(
            &self.device,
            &self.shared_bind_group_layout,
            &self.camera_buffer,
            &self._light_buffer,
            &self.skin_buffer,
            morph_delta_buffer,
            &self.morph_weight_buffer,
            &self.instance_buffer,
            &self.shadow_matrix_buffer,
            &self.shadow_view,
            &self.spot_shadow_matrix_buffer,
            &self.spot_shadow_view,
            &self.shadow_sampler,
        );
        let shadow = create_shadow_bind_group(
            &self.device,
            &self.shadow_bind_group_layout,
            &self.skin_buffer,
            morph_delta_buffer,
            &self.morph_weight_buffer,
            &self.shadow_instance_buffer,
            &self.shadow_matrix_buffer,
        );
        let spot_shadows = std::array::from_fn(|slot| {
            create_shadow_bind_group(
                &self.device,
                &self.shadow_bind_group_layout,
                &self.skin_buffer,
                morph_delta_buffer,
                &self.morph_weight_buffer,
                &self.shadow_instance_buffer,
                &self.spot_shadow_render_matrix_buffers[slot],
            )
        });
        SharedBindGroups {
            shared,
            shadow,
            spot_shadows,
        }
    }

    fn sync_morph_target_buffer(&mut self, first_mesh: usize) -> Result<(), String> {
        let limits = self.device.limits();
        let record_size = std::mem::size_of::<MorphDelta>() as u64;
        let max_buffer_bytes = limits
            .max_buffer_size
            .min(limits.max_storage_buffer_binding_size as u64);
        let max_records = usize::try_from(max_buffer_bytes / record_size)
            .map_err(|_| "adapter morph buffer limit exceeds address space".to_owned())?;
        let required_records = self.morph_delta_record_count.max(1);
        if required_records > max_records {
            let required_bytes = (self.morph_delta_record_count as u64).saturating_mul(record_size);
            return Err(format!(
                "morph target data needs {required_bytes} bytes across {} records; adapter limits are max_storage_buffer_binding_size={} bytes and max_buffer_size={} bytes",
                self.morph_delta_record_count,
                limits.max_storage_buffer_binding_size,
                limits.max_buffer_size
            ));
        }

        let grew = required_records > self.morph_delta_capacity;
        if grew {
            let desired_capacity = required_records
                .checked_next_power_of_two()
                .unwrap_or(required_records)
                .min(max_records);
            let buffer_size = (desired_capacity as u64)
                .checked_mul(record_size)
                .ok_or_else(|| "morph target buffer size overflows u64".to_owned())?;
            self.morph_delta_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("morph target delta buffer"),
                size: buffer_size,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.morph_delta_capacity = desired_capacity;
        }

        let start = if grew { 0 } else { first_mesh };
        for mesh in &self.meshes[start..] {
            let record_count = mesh
                .morph_target_record_count()
                .ok_or_else(|| "morph target vertex count overflows address space".to_owned())?;
            if record_count == 0 {
                continue;
            }
            let mut deltas = Vec::with_capacity(record_count);
            mesh.append_morph_deltas(&mut deltas)?;
            if deltas.len() != record_count {
                return Err("packed morph target data has an unexpected length".to_owned());
            }
            self.queue.write_buffer(
                &self.morph_delta_buffer,
                u64::from(mesh.morph_target_offset()) * record_size,
                bytemuck::cast_slice(&deltas),
            );
        }
        if grew {
            self.rebuild_shared_bind_groups();
        }
        Ok(())
    }

    fn prepare_morph_target_upload(
        &self,
        staged_meshes: &[Mesh],
        staged_record_count: usize,
    ) -> Result<Option<PreparedMorphTargetUpload>, String> {
        if staged_record_count == self.morph_delta_record_count {
            return Ok(None);
        }
        if staged_record_count < self.morph_delta_record_count {
            return Err("asset upload reduced the existing morph target record count".to_owned());
        }

        let limits = self.device.limits();
        let record_size = std::mem::size_of::<MorphDelta>() as u64;
        let max_buffer_bytes = limits
            .max_buffer_size
            .min(limits.max_storage_buffer_binding_size as u64);
        let max_records = usize::try_from(max_buffer_bytes / record_size)
            .map_err(|_| "adapter morph buffer limit exceeds address space".to_owned())?;
        let required_records = staged_record_count.max(1);
        if required_records > max_records {
            let required_bytes = (staged_record_count as u64).saturating_mul(record_size);
            return Err(format!(
                "morph target data needs {required_bytes} bytes across {staged_record_count} records; adapter limits are max_storage_buffer_binding_size={} bytes and max_buffer_size={} bytes",
                limits.max_storage_buffer_binding_size, limits.max_buffer_size
            ));
        }
        let target_capacity = required_records
            .checked_next_power_of_two()
            .unwrap_or(required_records)
            .min(max_records);
        let capacity = self
            .morph_delta_capacity
            .max(target_capacity)
            .min(max_records);
        let buffer_size = (capacity as u64)
            .checked_mul(record_size)
            .ok_or_else(|| "morph target buffer size overflows u64".to_owned())?;
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("morph target delta buffer"),
            size: buffer_size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let mut next_record = 0_usize;
        for mesh in self.meshes.iter().chain(staged_meshes) {
            let expected_offset = u32::try_from(next_record)
                .map_err(|_| "morph target data exceeds the GPU index range".to_owned())?;
            if mesh.morph_target_offset() != expected_offset {
                return Err("mesh morph target offsets are not contiguous".to_owned());
            }
            let record_count = mesh
                .morph_target_record_count()
                .ok_or_else(|| "morph target vertex count overflows address space".to_owned())?;
            if record_count > 0 {
                let mut deltas = Vec::with_capacity(record_count);
                mesh.append_morph_deltas(&mut deltas)?;
                if deltas.len() != record_count {
                    return Err("packed morph target data has an unexpected length".to_owned());
                }
                self.queue.write_buffer(
                    &buffer,
                    u64::from(expected_offset) * record_size,
                    bytemuck::cast_slice(&deltas),
                );
            }
            next_record = next_record
                .checked_add(record_count)
                .ok_or_else(|| "morph target data size overflows address space".to_owned())?;
        }
        if next_record != staged_record_count {
            return Err("morph target record count does not match staged meshes".to_owned());
        }

        let bind_groups = self.create_shared_bind_groups(&buffer);
        Ok(Some(PreparedMorphTargetUpload {
            buffer,
            capacity,
            bind_groups,
        }))
    }

    fn push_asset_upload_error_scopes(&self) {
        self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        self.device.push_error_scope(wgpu::ErrorFilter::Internal);
    }

    fn pop_asset_upload_error_scopes(&self) -> Result<(), String> {
        let internal_error = pollster::block_on(self.device.pop_error_scope());
        let out_of_memory_error = pollster::block_on(self.device.pop_error_scope());
        let validation_error = pollster::block_on(self.device.pop_error_scope());
        let errors = [
            internal_error.map(|error| format!("internal GPU error: {error}")),
            out_of_memory_error.map(|error| format!("GPU out-of-memory error: {error}")),
            validation_error.map(|error| format!("GPU validation error: {error}")),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        }
    }

    fn repack_morph_targets(&mut self) -> Result<(), String> {
        let mut next_record = 0_usize;
        for mesh in &mut self.meshes {
            let offset = u32::try_from(next_record)
                .map_err(|_| "morph target data exceeds the GPU index range".to_owned())?;
            mesh.set_morph_target_offset(offset);
            next_record = next_record
                .checked_add(mesh.morph_target_record_count().ok_or_else(|| {
                    "morph target vertex count overflows address space".to_owned()
                })?)
                .ok_or_else(|| "morph target data size overflows address space".to_owned())?;
        }
        u32::try_from(next_record)
            .map_err(|_| "morph target data exceeds the GPU index range".to_owned())?;
        self.morph_delta_record_count = next_record;
        self.sync_morph_target_buffer(0)
    }

    pub fn resize(&mut self, w: u32, h: u32) {
        if w == 0 || h == 0 {
            self.surface_ready = false;
            return;
        }
        self.config.width = w;
        self.config.height = h;
        self.surface.configure(&self.device, &self.config);
        self.resize_render_targets();
        self.surface_ready = true;
    }

    pub fn is_surface_ready(&self) -> bool {
        self.surface_ready
    }

    fn resize_render_targets(&mut self) {
        self.temporal_history_valid = false;
        let w = scaled_render_dimension(self.config.width, self.settings.render_scale);
        let h = scaled_render_dimension(self.config.height, self.settings.render_scale);
        self.resize_msaa_targets(w, h);
        let targets = SceneColorTargets::new(
            &self.device,
            &self.scene_color_bind_group_layout,
            w,
            h,
            HDR_FORMAT,
        );
        self._scene_color_texture = targets.scene_color_texture;
        self.scene_color_view = targets.scene_color_view;
        self._scene_color_sampler = targets.scene_color_sampler;
        self.scene_color_bind_group = targets.scene_color_bind_group;
        self._hdr_output_texture = targets.hdr_output_texture;
        self.hdr_output_view = targets.hdr_output_view;
        self._postprocess_sampler = targets.postprocess_sampler;
        self.postprocess_bind_group = targets.postprocess_bind_group;
        self._temporal_history_texture = targets.temporal_history_texture;
        self._temporal_history_view = targets.temporal_history_view;
    }

    fn resize_msaa_targets(&mut self, w: u32, h: u32) {
        self.depth_view = create_depth_view(&self.device, w, h, self.settings.msaa_samples);
        self.msaa_view =
            create_msaa_color_view(&self.device, w, h, HDR_FORMAT, self.settings.msaa_samples);
    }

    pub fn surface_format(&self) -> wgpu::TextureFormat {
        self.config.format
    }

    pub fn adapter_name(&self) -> &str {
        &self.adapter_name
    }

    pub fn render_dimensions(&self) -> (u32, u32) {
        (
            scaled_render_dimension(self.config.width, self.settings.render_scale),
            scaled_render_dimension(self.config.height, self.settings.render_scale),
        )
    }

    pub fn surface_dimensions(&self) -> (u32, u32) {
        (self.config.width, self.config.height)
    }

    pub fn settings(&self) -> RendererSettings {
        self.settings
    }

    pub fn state_snapshot(&self) -> RendererStateSnapshot {
        let mut materials = Vec::with_capacity(self.material_count());
        materials.extend(self.materials.iter().map(|material| material.params));
        RendererStateSnapshot {
            settings: self.settings,
            materials,
        }
    }

    pub(crate) fn editor_snapshot(&self) -> RendererEditorSnapshot<'_> {
        RendererEditorSnapshot {
            supported_msaa_samples: self.supported_msaa_samples(),
            meshes: &self.meshes,
            environment_name: self.environment_name(),
            environment_mip_count: self.environment_mip_count(),
            environment_is_loading: self.environment_is_loading(),
            material_labels: (0..self.material_count())
                .map(|index| {
                    self.material_label(index)
                        .expect("material index is within the material collection")
                })
                .collect(),
        }
    }

    pub(crate) fn profile_snapshot(
        &self,
        camera: &Camera,
        world: &World,
    ) -> RendererProfileSnapshot {
        let (surface_width, surface_height) = self.surface_dimensions();
        let (render_width, render_height) = self.render_dimensions();
        RendererProfileSnapshot {
            adapter_name: self.adapter_name().to_owned(),
            settings: self.settings,
            environment_name: self.environment_name().to_owned(),
            environment_path: self
                .environment_path()
                .map(|path| path.display().to_string()),
            environment_mip_count: self.environment_mip_count(),
            surface_width,
            surface_height,
            render_width,
            render_height,
            estimated_asset_bounds_screen_percent: estimated_screen_coverage_percent(
                camera,
                &self.meshes,
                world,
            ),
        }
    }

    pub fn apply_state_snapshot(&mut self, state: RendererStateSnapshot) {
        self.set_settings(state.settings);
        for (index, params) in state.materials.into_iter().enumerate() {
            self.set_material_params(index, params);
        }
    }

    pub fn current_timings(&self) -> RenderTimings {
        self.timings
    }

    pub fn poll_gpu_timings(&mut self) -> RenderTimings {
        if !self.surface_ready {
            return self.timings;
        }
        let gpu_timing_result = self
            .gpu_timestamp_profiler
            .as_mut()
            .map(|profiler| profiler.poll(&self.device));
        match gpu_timing_result {
            Some(Ok(Some(sample))) => {
                self.timings.gpu_frame_ms = Some(sample.frame_ms);
                self.timings.gpu_shadow_map_ms = Some(sample.shadow_map_ms);
                self.timings.gpu_opaque_pass_ms = Some(sample.opaque_pass_ms);
                self.timings.gpu_transparent_pass_ms = Some(sample.transparent_pass_ms);
                self.timings.gpu_glass_pass_ms = Some(sample.glass_pass_ms);
                self.timings.gpu_postprocess_pass_ms = Some(sample.postprocess_pass_ms);
                self.timings.gpu_sample_id = self.timings.gpu_sample_id.wrapping_add(1);
            }
            Some(Ok(None)) => {}
            Some(Err(error)) => {
                eprintln!("GPU timestamp profiling disabled: {error}");
                self.gpu_timestamp_profiler = None;
                self.timings.gpu_frame_ms = None;
                self.timings.gpu_shadow_map_ms = None;
                self.timings.gpu_opaque_pass_ms = None;
                self.timings.gpu_transparent_pass_ms = None;
                self.timings.gpu_glass_pass_ms = None;
                self.timings.gpu_postprocess_pass_ms = None;
            }
            None => {
                self.timings.gpu_frame_ms = None;
                self.timings.gpu_shadow_map_ms = None;
                self.timings.gpu_opaque_pass_ms = None;
                self.timings.gpu_transparent_pass_ms = None;
                self.timings.gpu_glass_pass_ms = None;
                self.timings.gpu_postprocess_pass_ms = None;
            }
        }
        self.timings
    }

    pub fn record_update_timings(&mut self, world_update_cpu_ms: f32, animation_cpu_ms: f32) {
        self.timings.world_update_cpu_ms = world_update_cpu_ms;
        self.timings.animation_cpu_ms = animation_cpu_ms;
    }

    fn encode_shadow_map_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        shadow_view: &wgpu::TextureView,
        shadow_bind_group: &wgpu::BindGroup,
        label: &'static str,
    ) -> usize {
        let draw_count = self
            .shadow_draw_batches
            .iter()
            .filter(|(mesh_id, material_id, _)| {
                self.meshes.get(mesh_id.0).is_some() && self.materials.get(material_id.0).is_some()
            })
            .count();
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(label),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: shadow_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(&self.shadow_pipeline);
        pass.set_bind_group(0, shadow_bind_group, &[]);
        pass.set_vertex_buffer(1, self.shadow_instance_buffer.slice(..));
        for (mesh_id, material_id, range) in &self.shadow_draw_batches {
            let (Some(mesh), Some(material)) = (
                self.meshes.get(mesh_id.0),
                self.materials.get(material_id.0),
            ) else {
                continue;
            };
            pass.set_bind_group(1, &material.bind_group, &[]);
            pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
            pass.set_vertex_buffer(2, mesh.skin_buffer.slice(..));
            pass.set_vertex_buffer(3, mesh.tangent_buffer.slice(..));
            pass.set_vertex_buffer(4, mesh.uv_sets_buffer.slice(..));
            pass.set_index_buffer(mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..mesh.num_indices, 0, range.clone());
        }
        draw_count
    }

    pub fn set_settings(&mut self, settings: RendererSettings) {
        let mut settings = settings;
        settings.render_scale = if settings.render_scale.is_finite() {
            settings.render_scale.clamp(0.5, 1.0)
        } else {
            self.settings.render_scale
        };
        if !self.supported_msaa_samples.contains(&settings.msaa_samples) {
            settings.msaa_samples = self.settings.msaa_samples;
        }
        if ![2, 4, 8, 16].contains(&settings.shadow_pcf_samples) {
            settings.shadow_pcf_samples = self.settings.shadow_pcf_samples;
        }
        let render_scale_changed = self.settings.render_scale != settings.render_scale;
        let msaa_samples_changed = self.settings.msaa_samples != settings.msaa_samples;
        let temporal_upscaling_changed =
            self.settings.temporal_upscaling != settings.temporal_upscaling;
        if temporal_upscaling_changed {
            self.temporal_history_valid = false;
        }
        if self.settings.unlocked_fps != settings.unlocked_fps {
            self.config.present_mode = if settings.unlocked_fps {
                wgpu::PresentMode::AutoNoVsync
            } else {
                wgpu::PresentMode::Fifo
            };
            self.surface.configure(&self.device, &self.config);
        }
        self.settings = settings;
        if msaa_samples_changed {
            let (pipeline, transparent_pipeline, glass_pipeline, skybox_pipeline) =
                RenderPipelineBundle::create_multisample_pipelines(
                    &self.device,
                    &self.shader,
                    &self.pipeline_layout,
                    &self.glass_pipeline_layout,
                    settings.msaa_samples,
                );
            self.pipeline = pipeline;
            self.transparent_pipeline = transparent_pipeline;
            self.glass_pipeline = glass_pipeline;
            self.outline_pipeline = RenderPipelineBundle::create_outline_pipeline(
                &self.device,
                &self.shader,
                &self.pipeline_layout,
                settings.msaa_samples,
            );
            self.outline_edge_pipeline = RenderPipelineBundle::create_outline_edge_pipeline(
                &self.device,
                &self.shader,
                &self.pipeline_layout,
                settings.msaa_samples,
            );
            self.skybox_pipeline = skybox_pipeline;
        }
        if render_scale_changed {
            self.resize_render_targets();
        } else if msaa_samples_changed {
            let w = scaled_render_dimension(self.config.width, settings.render_scale);
            let h = scaled_render_dimension(self.config.height, settings.render_scale);
            self.resize_msaa_targets(w, h);
        }
    }

    pub fn supported_msaa_samples(&self) -> &[u32] {
        &self.supported_msaa_samples
    }

    pub fn material_count(&self) -> usize {
        self.materials.len()
    }

    pub fn discard_assets_after(&mut self, mesh_count: usize, material_count: usize) {
        self.meshes.truncate(mesh_count);
        self.materials.truncate(material_count);
        if let Some(record_count) = self.meshes.iter().try_fold(0_usize, |total, mesh| {
            total.checked_add(mesh.morph_target_record_count()?)
        }) {
            self.morph_delta_record_count = record_count;
        } else {
            eprintln!("Could not recalculate retained morph target data size");
        }
        self.missing_mesh_warnings
            .retain(|mesh_id| mesh_id.0 < mesh_count);
        self.missing_material_warnings
            .retain(|material_id| material_id.0 < material_count);
        self.batches.clear();
        self.draw_batches.clear();
        self.transparent_objects.clear();
        self.shadow_cache_valid = false;
    }

    pub fn retain_scene_assets(
        &mut self,
        objects: &mut [RenderObject],
        built_in_mesh_count: usize,
        built_in_material_count: usize,
    ) -> Result<(), String> {
        remap_retained_assets(
            &mut self.meshes,
            &mut self.materials,
            objects,
            built_in_mesh_count,
            built_in_material_count,
        )?;
        self.repack_morph_targets()?;
        self.missing_mesh_warnings.clear();
        self.missing_material_warnings.clear();
        self.batches.clear();
        self.draw_batches.clear();
        self.transparent_objects.clear();
        self.shadow_cache_valid = false;
        Ok(())
    }

    pub fn material_label(&self, index: usize) -> Option<&str> {
        self.materials
            .get(index)
            .map(|material| material.label.as_str())
    }

    pub fn material_params(&self, index: usize) -> Option<MaterialParams> {
        self.materials.get(index).map(|material| material.params)
    }

    pub fn set_material_params(&mut self, index: usize, params: MaterialParams) {
        if let Some(material) = self.materials.get_mut(index) {
            if material.params != params {
                self.queue.write_buffer(
                    &material._params_buffer,
                    0,
                    bytemuck::bytes_of(&GpuMaterialParams::from(params)),
                );
                material.alpha_mode = params.alpha_mode;
                material.params = params;
                self.shadow_cache_valid = false;
            }
        }
    }

    pub fn environment_name(&self) -> &str {
        &self.environment.label
    }

    pub fn environment_path(&self) -> Option<&Path> {
        self.environment.source_path.as_deref()
    }

    pub fn environment_mip_count(&self) -> u32 {
        self.environment.mip_count
    }

    pub fn environment_is_loading(&self) -> bool {
        self.environment_load.is_loading()
    }

    pub fn begin_environment_load(&mut self, path: PathBuf) -> Result<(), String> {
        let worker_path = path.clone();
        self.environment_load.begin(
            Some(path),
            self.device.clone(),
            self.queue.clone(),
            move |device, queue| {
                Environment::load(
                    device,
                    queue,
                    &worker_path,
                    device.limits().max_texture_dimension_2d,
                )
            },
        )
    }

    pub fn begin_default_environment_load(&mut self) -> Result<(), String> {
        self.environment_load.begin(
            None,
            self.device.clone(),
            self.queue.clone(),
            |device, queue| Ok(Environment::studio(device, queue)),
        )
    }

    fn start_initial_environment_load(&mut self) {
        let result = self.environment_load.begin(
            None,
            self.device.clone(),
            self.queue.clone(),
            move |device, queue| {
                if let Some(settings_path) = persisted_environment_path() {
                    match std::fs::read_to_string(&settings_path) {
                        Ok(saved_path) => {
                            let saved_path = PathBuf::from(saved_path.trim());
                            if saved_path.is_file() {
                                match Environment::load(
                                    device,
                                    queue,
                                    &saved_path,
                                    device.limits().max_texture_dimension_2d,
                                ) {
                                    Ok(environment) => return Ok(environment),
                                    Err(error) => {
                                        eprintln!(
                                            "Could not restore saved HDR environment: {error}"
                                        );
                                    }
                                }
                            }
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(error) => {
                            eprintln!(
                                "Could not read saved HDR environment path {}: {error}",
                                settings_path.display()
                            );
                        }
                    }
                }
                Ok(Environment::studio(device, queue))
            },
        );
        if let Err(error) = result {
            eprintln!("Could not start initial environment loader: {error}");
        }
    }

    pub fn poll_environment_load(&mut self) -> Option<Result<Option<PathBuf>, String>> {
        let (path, environment) = match self.environment_load.poll()? {
            Ok(result) => result,
            Err(error) => return Some(Err(error)),
        };
        let bind_group = create_environment_bind_group(
            &self.device,
            &self.environment_bind_group_layout,
            &environment,
        );
        self.environment = environment;
        self.environment_bind_group = bind_group;
        if let Some(path) = path {
            if let Some(settings_path) = persisted_environment_path() {
                let result = settings_path
                    .parent()
                    .map(std::fs::create_dir_all)
                    .transpose()
                    .and_then(|_| {
                        std::fs::write(&settings_path, path.to_string_lossy().as_bytes())
                    });
                if let Err(error) = result {
                    eprintln!(
                        "HDR environment loaded but its path could not be saved to {}: {error}",
                        settings_path.display()
                    );
                }
            }
            return Some(Ok(Some(path)));
        }
        Some(Ok(None))
    }

    pub fn load_obj(&mut self, path: impl AsRef<Path>) -> Result<MeshId, String> {
        let path = path.as_ref();
        let mesh_data =
            MeshData::load_obj(path).map_err(|error| format!("{}: {error}", path.display()))?;
        self.upload_obj(mesh_data, path)
    }

    fn upload_obj(&mut self, mesh_data: MeshData, path: &Path) -> Result<MeshId, String> {
        AssetUploadContext {
            device: &self.device,
            queue: &self.queue,
            texture_bind_group_layout: &self.texture_bind_group_layout,
            meshes: &mut self.meshes,
            materials: &mut self.materials,
            morph_delta_record_count: &mut self.morph_delta_record_count,
            mesh_id_base: 0,
            material_id_base: 0,
            cancellation: None,
        }
        .upload_obj_mesh(mesh_data, path)
    }

    pub fn load_gltf(&mut self, path: impl AsRef<Path>) -> Result<LoadedGltfModel, String> {
        let path = path.as_ref();
        let model = GltfModelData::load(path)?;
        let prepared = CpuPreparedAsset::prepare(ParsedAsset::Gltf(model), None)?;
        match self.load_prepared_asset(prepared, path)? {
            LoadedAsset::Gltf(model) => Ok(*model),
            LoadedAsset::Obj(_) => {
                Err("Internal error: glTF preparation produced an OBJ asset".to_owned())
            }
        }
    }

    pub fn load_parsed_asset(
        &mut self,
        parsed: ParsedAsset,
        path: &Path,
    ) -> Result<LoadedAsset, String> {
        let prepared = CpuPreparedAsset::prepare(parsed, None)?;
        self.load_prepared_asset(prepared, path)
    }

    pub fn load_prepared_asset(
        &mut self,
        prepared: CpuPreparedAsset,
        path: &Path,
    ) -> Result<LoadedAsset, String> {
        self.upload_asset_batch(|context| context.upload_prepared_asset(prepared, path))
    }

    pub(crate) fn gpu_asset_stager(&self) -> GpuAssetStager {
        GpuAssetStager {
            device: self.device.clone(),
            queue: self.queue.clone(),
            texture_bind_group_layout: self.texture_bind_group_layout.clone(),
            mesh_id_base: self.meshes.len(),
            material_id_base: self.materials.len(),
            morph_delta_record_count: self.morph_delta_record_count,
        }
    }

    pub(crate) fn commit_staged_gpu_batch(&mut self, batch: StagedGpuBatch) -> Result<(), String> {
        if self.meshes.len() != batch.mesh_id_base
            || self.materials.len() != batch.material_id_base
            || self.morph_delta_record_count != batch.morph_delta_record_count_base
        {
            return Err("Renderer assets changed while a GPU upload was in progress".to_owned());
        }
        let prepared_morph = if batch.morph_delta_record_count != self.morph_delta_record_count {
            self.prepare_morph_target_upload(&batch.meshes, batch.morph_delta_record_count)?
        } else {
            None
        };
        self.meshes.extend(batch.meshes);
        self.materials.extend(batch.materials);
        self.morph_delta_record_count = batch.morph_delta_record_count;
        if let Some(prepared) = prepared_morph {
            self.morph_delta_buffer = prepared.buffer;
            self.morph_delta_capacity = prepared.capacity;
            self.shared_bind_group = prepared.bind_groups.shared;
            self.shadow_shared_bind_group = prepared.bind_groups.shadow;
            self.spot_shadow_render_bind_groups = prepared.bind_groups.spot_shadows;
        }
        Ok(())
    }

    fn upload_asset_batch<T>(
        &mut self,
        upload: impl FnOnce(&mut AssetUploadContext<'_>) -> Result<T, String>,
    ) -> Result<T, String> {
        let mesh_id_base = self.meshes.len();
        let material_id_base = self.materials.len();
        let mut staged_meshes = Vec::new();
        let mut staged_materials = Vec::new();
        let mut staged_record_count = self.morph_delta_record_count;

        self.push_asset_upload_error_scopes();
        let upload_result = {
            let mut context = AssetUploadContext {
                device: &self.device,
                queue: &self.queue,
                texture_bind_group_layout: &self.texture_bind_group_layout,
                meshes: &mut staged_meshes,
                materials: &mut staged_materials,
                morph_delta_record_count: &mut staged_record_count,
                mesh_id_base,
                material_id_base,
                cancellation: None,
            };
            upload(&mut context)
        };
        let upload_result = upload_result.and_then(|loaded| {
            self.prepare_morph_target_upload(&staged_meshes, staged_record_count)
                .map(|prepared| (loaded, prepared))
        });
        let gpu_result = self.pop_asset_upload_error_scopes();
        let (loaded, prepared_morph_upload) = commit_staged_asset_batch(
            &mut self.meshes,
            &mut self.materials,
            staged_meshes,
            staged_materials,
            upload_result,
            gpu_result,
        )?;
        self.morph_delta_record_count = staged_record_count;
        if let Some(prepared) = prepared_morph_upload {
            self.morph_delta_buffer = prepared.buffer;
            self.morph_delta_capacity = prepared.capacity;
            self.shared_bind_group = prepared.bind_groups.shared;
            self.shadow_shared_bind_group = prepared.bind_groups.shadow;
            self.spot_shadow_render_bind_groups = prepared.bind_groups.spot_shadows;
        }
        Ok(loaded)
    }

    pub fn render(
        &mut self,
        camera: &Camera,
        world: &mut World,
        selected_objects: &[ObjectId],
        ui_cpu_ms: f32,
        render_overlay: impl FnOnce(
            &wgpu::Device,
            &wgpu::Queue,
            &mut wgpu::CommandEncoder,
            &wgpu::TextureView,
        ) -> Vec<wgpu::CommandBuffer>,
    ) {
        if !self.surface_ready {
            return;
        }
        let Some(PreparedFrame {
            shadow_matrix,
            spot_shadow_matrices,
            render_directional_shadow,
            render_spot_shadows,
            render_any_shadow,
        }) = self.prepare_frame(camera, world, selected_objects, ui_cpu_ms)
        else {
            return;
        };
        let acquire_started = Instant::now();
        let frame = match self.surface.get_current_texture() {
            Ok(f) => f,
            Err(
                wgpu::SurfaceError::Lost
                | wgpu::SurfaceError::Outdated
                | wgpu::SurfaceError::Timeout,
            ) => {
                self.surface.configure(&self.device, &self.config);
                return;
            }
            Err(e) => {
                eprintln!("surface error: {e:?}");
                return;
            }
        };
        self.timings.acquire_cpu_ms = acquire_started.elapsed().as_secs_f32() * 1000.0;
        let view = frame.texture.create_view(&Default::default());

        let encode_started = Instant::now();
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        let capture_gpu_frame = self
            .gpu_timestamp_profiler
            .as_ref()
            .is_some_and(|profiler| profiler.write_start(&mut encoder));

        self.encode_scene_passes(
            &mut encoder,
            &view,
            shadow_matrix,
            spot_shadow_matrices,
            render_directional_shadow,
            render_spot_shadows,
            render_any_shadow,
            capture_gpu_frame,
        );

        let mut command_buffers = render_overlay(&self.device, &self.queue, &mut encoder, &view);
        if capture_gpu_frame {
            if let Some(profiler) = self.gpu_timestamp_profiler.as_ref() {
                profiler.write_end_and_resolve(&mut encoder);
            }
        }
        command_buffers.push(encoder.finish());
        self.queue.submit(command_buffers);
        if capture_gpu_frame {
            if let Some(profiler) = self.gpu_timestamp_profiler.as_mut() {
                profiler.map_after_submit();
            }
        }
        self.timings.encode_submit_cpu_ms = encode_started.elapsed().as_secs_f32() * 1000.0;
        frame.present();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::LocalLight;
    use glam::Vec3;

    #[test]
    fn failed_asset_upload_stages_leave_active_resources_unchanged() {
        let failures = [
            "material creation failed",
            "mesh creation failed",
            "morph buffer preparation failed",
        ];
        for failure in failures {
            let mut meshes = vec![1, 2];
            let mut materials = vec![10];
            let upload_result: Result<((), ()), String> = Err(failure.to_owned());

            assert!(
                commit_staged_asset_batch(
                    &mut meshes,
                    &mut materials,
                    vec![3],
                    vec![11],
                    upload_result,
                    Ok(()),
                )
                .is_err()
            );
            assert_eq!(meshes, [1, 2]);
            assert_eq!(materials, [10]);
        }

        let mut meshes = vec![1, 2];
        let mut materials = vec![10];
        assert!(
            commit_staged_asset_batch(
                &mut meshes,
                &mut materials,
                vec![3],
                vec![11],
                Ok(((), ())),
                Err("GPU validation failed".to_owned()),
            )
            .is_err()
        );
        assert_eq!(meshes, [1, 2]);
        assert_eq!(materials, [10]);
    }

    #[test]
    fn successful_asset_upload_commits_staged_resources() {
        let mut meshes = vec![1, 2];
        let mut materials = vec![10];

        let (loaded, _) = commit_staged_asset_batch(
            &mut meshes,
            &mut materials,
            vec![3],
            vec![11, 12],
            Ok((7, ())),
            Ok(()),
        )
        .unwrap();

        assert_eq!(loaded, 7);
        assert_eq!(meshes, [1, 2, 3]);
        assert_eq!(materials, [10, 11, 12]);
    }

    #[test]
    fn screen_coverage_unions_overlapping_mesh_bounds() {
        let area = rectangle_union_area(&[(0.0, 0.0, 0.5, 1.0), (0.25, 0.0, 0.75, 1.0)]);

        assert!((area - 0.75).abs() < f32::EPSILON);
    }

    #[test]
    fn gpu_timestamps_require_encoder_timestamp_support() {
        let timestamp_features =
            wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS;

        assert_eq!(
            gpu_timestamp_features(timestamp_features),
            timestamp_features
        );
        assert!(gpu_timestamp_features(wgpu::Features::TIMESTAMP_QUERY).is_empty());
        assert!(gpu_timestamp_features(wgpu::Features::empty()).is_empty());
    }

    #[test]
    fn gpu_timestamp_delta_converts_ticks_to_milliseconds() {
        assert_eq!(timestamp_delta_ms(100, 1_100, 1_000.0), Some(1.0));
        assert_eq!(timestamp_delta_ms(1_100, 100, 1_000.0), None);
        assert_eq!(timestamp_delta_ms(0, 1, 0.0), None);
    }

    #[test]
    fn gpu_timestamp_sample_separates_render_passes() {
        let sample = gpu_timing_sample(
            [
                100, 200, 300, 300, 700, 700, 800, 800, 900, 900, 1_000, 1_100,
            ],
            1_000.0,
        )
        .unwrap();

        assert_eq!(
            sample,
            GpuTimingSample {
                frame_ms: 1.0,
                shadow_map_ms: 0.1,
                opaque_pass_ms: 0.4,
                transparent_pass_ms: 0.1,
                glass_pass_ms: 0.1,
                postprocess_pass_ms: 0.1,
            }
        );
    }

    #[test]
    fn light_uniform_matches_wgsl_layout() {
        assert_eq!(std::mem::size_of::<LocalLightUniform>(), 64);
        assert_eq!(std::mem::size_of::<LightUniform>(), 1136);
    }

    #[test]
    fn light_uniform_packs_enabled_point_and_spot_lights() {
        let point = LocalLight::point("Point", [1.0, 2.0, 3.0]);
        let mut spot = LocalLight::spot("Spot", [4.0, 5.0, 6.0], [0.0, -2.0, 0.0]);
        spot.casts_shadows = true;
        let mut disabled = LocalLight::point("Disabled", [0.0; 3]);
        disabled.enabled = false;
        let mut world = World::new();
        world.add_local_light(point).unwrap();
        world.add_local_light(spot).unwrap();
        world.add_local_light(disabled).unwrap();
        for index in 1..MAX_LOCAL_SHADOW_SPOTLIGHTS {
            let mut spot = LocalLight::spot(
                format!("Shadow spot {index}"),
                [index as f32, 5.0, 6.0],
                [0.0, -1.0, 0.0],
            );
            spot.casts_shadows = true;
            world.add_local_light(spot).unwrap();
        }
        let uniform = build_light_uniform(RendererSettings::default(), &world);

        assert_eq!(uniform.local_light_info[0], 5);
        assert_eq!(uniform.local_lights[0].position_range, [1.0, 2.0, 3.0, 8.0]);
        assert_eq!(uniform.local_lights[0].direction_type[3], 0.0);
        assert_eq!(uniform.local_lights[1].position_range[..3], [4.0, 5.0, 6.0]);
        assert_eq!(
            uniform.local_lights[1].direction_type,
            [0.0, -1.0, 0.0, 1.0]
        );
        assert!(uniform.local_lights[1].spot_angles[0] > uniform.local_lights[1].spot_angles[1]);
        assert_eq!(uniform.local_lights[1].spot_angles[2], 1.0);
        for slot in 0..MAX_LOCAL_SHADOW_SPOTLIGHTS {
            assert_eq!(
                uniform.local_lights[slot + 1].spot_angles[2],
                (slot + 1) as f32
            );
        }
    }

    #[test]
    fn shadow_camera_contains_scene_center_in_depth_range() {
        let clip = directional_shadow_matrix(RendererSettings::default().key_light_direction())
            * Vec3::new(0.0, 1.5, 0.0).extend(1.0);
        let ndc = clip.truncate() / clip.w;

        assert!(ndc.x.abs() < 1e-5);
        assert!(ndc.y.abs() < 1e-5);
        assert!((0.0..1.0).contains(&ndc.z));
    }

    #[test]
    fn spotlight_shadow_camera_projects_its_axis_into_the_depth_range() {
        let light_position = Vec3::new(2.0, 5.0, 3.0);
        let direction = Vec3::new(-0.2, -1.0, -0.3).normalize();
        let matrix = spotlight_shadow_matrix(light_position, direction, 35.0, 12.0).unwrap();
        let clip = matrix * (light_position + direction * 5.0).extend(1.0);
        let ndc = clip.truncate() / clip.w;

        assert!(ndc.x.abs() < 1e-5);
        assert!(ndc.y.abs() < 1e-5);
        assert!((0.0..1.0).contains(&ndc.z));
    }

    #[test]
    fn spotlight_shadow_camera_rejects_invalid_light_settings() {
        assert!(spotlight_shadow_matrix(Vec3::ZERO, Vec3::ZERO, 35.0, 12.0).is_none());
        assert!(spotlight_shadow_matrix(Vec3::ZERO, -Vec3::Y, 0.0, 12.0).is_none());
    }

    #[test]
    fn scene_shadow_camera_fits_bounds_outside_the_legacy_volume() {
        let ray_direction = Vec3::new(0.3, -1.0, 0.2).normalize();
        let bounds = [
            (Vec3::new(25.0, 4.0, -15.0), 2.0),
            (Vec3::new(-18.0, 1.0, 24.0), 1.5),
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
                    let light_point = light_center + axis * (radius * sign);
                    let world_point = light_to_world.transform_point3(light_point);
                    let clip = matrix * world_point.extend(1.0);
                    let ndc = clip.truncate() / clip.w;

                    assert!((-1.0..=1.0).contains(&ndc.x));
                    assert!((-1.0..=1.0).contains(&ndc.y));
                    assert!((0.0..=1.0).contains(&ndc.z));
                }
            }
        }
    }

    #[test]
    fn scene_shadow_camera_falls_back_without_valid_bounds() {
        let ray_direction = RendererSettings::default().key_light_direction();

        assert_eq!(
            directional_shadow_matrix_for_bounds(ray_direction, &[]),
            directional_shadow_matrix(ray_direction)
        );
        assert_eq!(
            directional_shadow_matrix_for_bounds(
                ray_direction,
                &[(Vec3::splat(f32::NAN), f32::NAN)]
            ),
            directional_shadow_matrix(ray_direction)
        );
    }

    #[test]
    fn frustum_culling_keeps_large_scene_mesh_at_all_camera_yaws() {
        let view_distance = 20.0;
        let proj = crate::math::perspective_rh(
            45.0_f32.to_radians(),
            16.0 / 9.0,
            crate::config::Z_NEAR,
            crate::config::Z_FAR,
        );

        for step in 0..360 {
            let yaw = (step as f32).to_radians();
            let eye = Vec3::new(yaw.sin() * view_distance, 4.0, yaw.cos() * view_distance);
            let forward = Vec3::ZERO - eye;
            let view = crate::math::look_at_rh(eye, Vec3::ZERO, Vec3::Y);
            let _ = forward;
            assert!(
                sphere_in_view(Vec3::ZERO, 12.0, proj * view),
                "large mesh was culled at yaw {step}"
            );
        }
    }

    #[test]
    fn frustum_culling_uses_wgpu_zero_to_one_depth_range() {
        let projection = crate::math::perspective_rh(
            45.0_f32.to_radians(),
            1.0,
            crate::config::Z_NEAR,
            crate::config::Z_FAR,
        );
        let view = crate::math::look_at_rh(Vec3::ZERO, Vec3::X, Vec3::Y);
        let view_projection = projection * view;

        assert!(!sphere_in_view(
            Vec3::new(0.05, 0.0, 0.0),
            0.01,
            view_projection
        ));
        assert!(sphere_in_view(
            Vec3::new(0.12, 0.0, 0.0),
            0.03,
            view_projection
        ));
        assert!(!sphere_in_view(
            Vec3::new(1001.0, 0.0, 0.0),
            0.05,
            view_projection
        ));
        assert!(sphere_in_view(
            Vec3::new(999.95, 0.0, 0.0),
            0.1,
            view_projection
        ));
    }

    #[test]
    fn skinned_meshes_are_not_culled_by_bind_pose_bounds() {
        let projection = crate::math::perspective_rh(
            45.0_f32.to_radians(),
            1.0,
            crate::config::Z_NEAR,
            crate::config::Z_FAR,
        );
        let view = crate::math::look_at_rh(Vec3::ZERO, Vec3::X, Vec3::Y);
        let bounds = Some((Vec3::new(0.05, 0.0, 0.0), 0.01));

        assert!(!object_in_view(
            bounds,
            Mat4::IDENTITY,
            false,
            projection * view
        ));
        assert!(object_in_view(
            bounds,
            Mat4::IDENTITY,
            true,
            projection * view
        ));
    }

    #[test]
    fn default_floor_bounds_remain_visible_while_camera_rotates() {
        let projection = crate::math::perspective_rh(
            45.0_f32.to_radians(),
            16.0 / 9.0,
            crate::config::Z_NEAR,
            crate::config::Z_FAR,
        );
        let eye = Vec3::new(0.0, 2.0, 6.0);
        for step in 0..360 {
            let yaw = (step as f32).to_radians();
            let forward = Vec3::new(yaw.cos(), -0.2, yaw.sin()).normalize();
            let view = crate::math::look_at_rh(eye, eye + forward, Vec3::Y);
            assert!(
                sphere_in_view(Vec3::new(0.0, -1.0, 0.0), 15.0, projection * view),
                "default floor bounds were culled at yaw {step}"
            );
        }
    }

    #[test]
    fn glass_sphere_bounds_remain_visible_when_camera_tracks_it() {
        let projection = crate::math::perspective_rh(
            45.0_f32.to_radians(),
            16.0 / 9.0,
            crate::config::Z_NEAR,
            crate::config::Z_FAR,
        );
        let sphere_center = Vec3::new(2.0, -0.32, 0.0);
        for step in 0..360 {
            let angle = (step as f32).to_radians();
            let eye = sphere_center + Vec3::new(angle.cos(), 0.0, angle.sin()) * 6.0;
            let view = crate::math::look_at_rh(eye, sphere_center, Vec3::Y);
            assert!(
                sphere_in_view(sphere_center, 0.68, projection * view),
                "glass sphere was culled at camera angle {step}"
            );
        }
    }

    #[test]
    fn parses_supported_assets_without_a_gpu_device() {
        let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let obj_path = manifest_dir
            .join("assets")
            .join("models")
            .join("sample.obj");
        let gltf_path = manifest_dir
            .join("assets")
            .join("models")
            .join("sample.gltf");

        assert!(matches!(parse_asset(&obj_path), Ok(ParsedAsset::Obj(_))));
        assert!(matches!(parse_asset(&gltf_path), Ok(ParsedAsset::Gltf(_))));
    }

    #[test]
    fn rejects_unsupported_asset_extensions() {
        let error = parse_asset(Path::new("model.fbx")).unwrap_err();

        assert!(error.contains("Unsupported model format"));
    }
}
