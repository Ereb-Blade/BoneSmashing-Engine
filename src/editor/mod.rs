#![allow(clippy::too_many_arguments, clippy::collapsible_if)]

use crate::camera::Camera;
use crate::core::{MATERIAL_DEFAULT, MESH_CUBE};
use crate::engine::{Engine, EngineIoJobStatus};
use crate::io_jobs::{IoJobKind, IoJobPoll, IoJobResult};
use crate::renderer::material::MaterialParams;
use crate::renderer::state::{
    ParsedAsset, RenderTimings, RendererEditorSnapshot, RendererProfileSnapshot, RendererSettings,
    RendererStateSnapshot,
};
use crate::scene::{
    LoadedScene, LocalLight, LocalLightKind, ModelAnimationPlayback, ModelGroupId, ObjectId,
    RenderObject, SceneEnvironment, Transform, World,
};
use glam::{EulerRot, Mat4, Quat, Vec3};
use serde::Serialize;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use winit::window::Window;

mod history;
mod panels;
mod profile;
mod selection;
use history::UndoHistory;
use profile::{PROFILE_DURATION, PROFILE_WARMUP};
use selection::{
    selected_name, selected_parent_world_matrix, selected_transform, selection_is_valid,
    show_local_light_tree, show_model_group_tree,
};

use panels::{
    RenderPanelActions, RenderPanelContext, ScenePanelContext, draw_animation_panel,
    draw_lights_panel, draw_render_panel, draw_scene_panel,
};

struct PreparedFrame {
    paint_jobs: Vec<egui::ClippedPrimitive>,
    textures_delta: egui::TexturesDelta,
    screen: egui_wgpu::ScreenDescriptor,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CameraControlMode {
    ClickToCapture,
    HoldMouseButton,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CameraLookButton {
    Left,
    Right,
}

impl CameraLookButton {
    pub fn mouse_button(self) -> winit::event::MouseButton {
        match self {
            Self::Left => winit::event::MouseButton::Left,
            Self::Right => winit::event::MouseButton::Right,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SceneSelection {
    Model(ModelGroupId),
    Part(ObjectId),
    Object(ObjectId),
    Light(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditorTab {
    Scene,
    Lights,
    Animation,
    Render,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GizmoMode {
    Move,
    Rotate,
    Scale,
}

#[derive(Clone)]
struct GizmoDrag {
    mode: GizmoMode,
    axis: usize,
    screen_direction: egui::Vec2,
    world_per_pixel: f32,
    last_pointer: egui::Pos2,
    accumulated_amount: f32,
    rotation_pivot: Option<Vec3>,
    initial_selection_transform: Option<(SceneSelection, Transform)>,
    initial_multi_transforms: Vec<(ObjectId, Transform)>,
}

#[derive(Clone, Copy)]
struct MarqueeSelection {
    start: egui::Pos2,
    end: egui::Pos2,
}

#[derive(Clone)]
struct MultiDrag {
    start_pointer: egui::Pos2,
    world_right: Vec3,
    world_up: Vec3,
    world_per_pixel: f32,
    initial_transforms: Vec<(ObjectId, Transform)>,
}

#[derive(Clone, PartialEq)]
struct RenderSnapshot {
    settings: RendererSettings,
    materials: Vec<MaterialParams>,
}

pub(crate) enum EditorCommand {
    ApplyState(RendererStateSnapshot),
    LoadEnvironment(Option<PathBuf>),
    StartProfileCapture,
    Scene(SceneCommand),
}

pub(crate) enum SceneCommand {
    AddObject(RenderObject),
    AddEmptyNode { name: String, transform: Transform },
    SetLocalLights(Vec<LocalLight>),
    Edit(Vec<SceneEdit>),
    SetTransform(SceneSelection, Transform),
    SetAnimationTime(ModelGroupId, f32),
    RestoreWorld(Box<World>),
    DuplicateSceneItem(SceneSelection),
    DeleteSceneItem(SceneSelection),
}

#[derive(Clone)]
pub(crate) enum SceneEdit {
    SetName(SceneSelection, String),
    SetTransform(SceneSelection, Transform),
    SetMultipleTransforms(Vec<(ObjectId, Transform)>),
    ReparentModelGroup(ModelGroupId, Option<ModelGroupId>),
    SetAnimationPlayback(ModelGroupId, ModelAnimationPlayback),
    SetMorphWeights(ObjectId, Vec<f32>),
}

impl SceneEdit {
    pub(crate) fn apply(&self, world: &mut World) -> Result<bool, String> {
        match self {
            Self::SetName(selection, name) => {
                let current = match selection {
                    SceneSelection::Model(id) => {
                        &mut world
                            .model_group_mut(*id)
                            .ok_or("Model group no longer exists")?
                            .name
                    }
                    SceneSelection::Part(id) | SceneSelection::Object(id) => {
                        &mut world
                            .get_object_mut(*id)
                            .ok_or("Scene object no longer exists")?
                            .name
                    }
                    SceneSelection::Light(_) => {
                        return Err(
                            "Local light names must be edited in the Lights panel".to_owned()
                        );
                    }
                };
                if *current == *name {
                    Ok(false)
                } else {
                    *current = name.clone();
                    Ok(true)
                }
            }
            Self::SetTransform(selection, transform) => {
                let current = match selection {
                    SceneSelection::Model(id) => {
                        &mut world
                            .model_group_mut(*id)
                            .ok_or("Model group no longer exists")?
                            .transform
                    }
                    SceneSelection::Part(id) | SceneSelection::Object(id) => {
                        &mut world
                            .get_object_mut(*id)
                            .ok_or("Scene object no longer exists")?
                            .transform
                    }
                    SceneSelection::Light(_) => {
                        return Err(
                            "Local light transforms must be edited in the Lights panel".to_owned()
                        );
                    }
                };
                let changed = current.position != transform.position
                    || current.rotation != transform.rotation
                    || current.scale != transform.scale;
                if changed {
                    *current = *transform;
                }
                Ok(changed)
            }
            Self::SetMultipleTransforms(transforms) => {
                let mut changed = false;
                for (object_id, transform) in transforms {
                    let Some(current) = world.get_object_mut(*object_id) else {
                        return Err("Scene object no longer exists".to_owned());
                    };
                    let changed_transform = current.transform.position != transform.position
                        || current.transform.rotation != transform.rotation
                        || current.transform.scale != transform.scale;
                    if changed_transform {
                        current.transform = *transform;
                        changed = true;
                    }
                }
                Ok(changed)
            }
            Self::ReparentModelGroup(group_id, parent) => {
                if world.model_group(*group_id).is_none() {
                    return Err("Model group no longer exists".to_owned());
                }
                if world.model_group_parent(*group_id) == *parent {
                    return Ok(false);
                }
                world.reparent_model_group_preserving_world(*group_id, *parent)?;
                Ok(true)
            }
            Self::SetAnimationPlayback(group_id, playback) => {
                let group = world
                    .model_group_mut(*group_id)
                    .ok_or("Model group no longer exists")?;
                let current = group
                    .animation
                    .as_mut()
                    .ok_or("Model group has no animation playback")?;
                if *current == *playback {
                    Ok(false)
                } else {
                    *current = *playback;
                    Ok(true)
                }
            }
            Self::SetMorphWeights(object_id, weights) => {
                let object = world
                    .get_object_mut(*object_id)
                    .ok_or("Scene object no longer exists")?;
                if object.morph_weights() == weights {
                    Ok(false)
                } else {
                    object.set_morph_weights(weights);
                    Ok(true)
                }
            }
        }
    }
}

#[derive(Clone, Copy, Serialize)]
struct ProfileCamera {
    position: [f32; 3],
    yaw_radians: f32,
    pitch_radians: f32,
    aspect_ratio: f32,
}

#[derive(Clone, Serialize)]
struct ProfileRenderSettings {
    surface_width: u32,
    surface_height: u32,
    render_width: u32,
    render_height: u32,
    render_scale: f32,
    msaa_samples: u32,
    shadows_enabled: bool,
    shadow_pcf_samples: u32,
    environment_name: String,
    environment_path: Option<String>,
    environment_mip_count: u32,
    unlocked_fps: bool,
    key_light_intensity: f32,
    fill_light_intensity: f32,
    environment_intensity: f32,
    exposure_ev: f32,
    debug_view: u32,
}

#[derive(Clone, Serialize)]
struct ProfileSceneSnapshot {
    objects: usize,
    draw_calls: usize,
    triangles: usize,
    meshes: usize,
    materials: usize,
    batches: usize,
    instances: usize,
    asset_paths: Vec<String>,
    estimated_asset_bounds_screen_percent: f32,
}

#[derive(Clone, Serialize)]
struct ProfileSample {
    elapsed_ms: f32,
    fps: f32,
    cpu_frame_ms: f32,
    cpu_ui_ms: f32,
    cpu_world_update_ms: f32,
    cpu_animation_ms: f32,
    cpu_scene_ms: f32,
    cpu_world_transform_ms: f32,
    cpu_scene_traversal_ms: f32,
    cpu_batch_rebuild_ms: f32,
    cpu_draw_prep_ms: f32,
    cpu_acquire_ms: f32,
    cpu_submit_ms: f32,
    gpu_sample_id: Option<u64>,
    gpu_render_ms: Option<f32>,
    gpu_shadow_map_ms: Option<f32>,
    gpu_opaque_ms: Option<f32>,
    gpu_transparent_ms: Option<f32>,
    gpu_glass_ms: Option<f32>,
    gpu_postprocess_ms: Option<f32>,
    draw_calls: usize,
    triangles: usize,
    meshes: usize,
    materials: usize,
    batches: usize,
    instances: usize,
}

#[derive(Serialize)]
struct ProfileMetricSummary {
    sample_count: usize,
    median: Option<f32>,
    p95: Option<f32>,
}

#[derive(Serialize)]
struct ProfileSummary {
    cpu_frame_ms: ProfileMetricSummary,
    cpu_world_update_ms: ProfileMetricSummary,
    cpu_animation_ms: ProfileMetricSummary,
    cpu_acquire_ms: ProfileMetricSummary,
    cpu_world_transform_ms: ProfileMetricSummary,
    cpu_scene_traversal_ms: ProfileMetricSummary,
    cpu_batch_rebuild_ms: ProfileMetricSummary,
    cpu_draw_prep_ms: ProfileMetricSummary,
    gpu_render_ms: ProfileMetricSummary,
    gpu_shadow_map_ms: ProfileMetricSummary,
    gpu_opaque_ms: ProfileMetricSummary,
    gpu_transparent_ms: ProfileMetricSummary,
    gpu_glass_ms: ProfileMetricSummary,
    gpu_postprocess_ms: ProfileMetricSummary,
}

#[derive(Serialize)]
struct ProfileLog {
    schema_version: u32,
    app_version: String,
    written_at_unix_ms: u64,
    scene_path: String,
    gpu_adapter: String,
    warmup_seconds: u64,
    capture_seconds: u64,
    camera: ProfileCamera,
    render: ProfileRenderSettings,
    scene: ProfileSceneSnapshot,
    summary: ProfileSummary,
    samples: Vec<ProfileSample>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProfileCapturePhase {
    Warmup,
    Recording,
}

struct ProfileCapture {
    phase: ProfileCapturePhase,
    phase_started_at: Instant,
    last_gpu_sample_id: u64,
    scene_path: String,
    gpu_adapter: String,
    camera: ProfileCamera,
    render: ProfileRenderSettings,
    scene: ProfileSceneSnapshot,
    samples: Vec<ProfileSample>,
}

impl ProfileCapture {
    fn new(
        camera: &Camera,
        renderer_snapshot: RendererProfileSnapshot,
        world: &World,
        scene_path: String,
        timings: RenderTimings,
    ) -> Self {
        let settings = renderer_snapshot.settings;
        Self {
            phase: ProfileCapturePhase::Warmup,
            phase_started_at: Instant::now(),
            last_gpu_sample_id: timings.gpu_sample_id,
            scene_path,
            gpu_adapter: renderer_snapshot.adapter_name,
            camera: ProfileCamera {
                position: camera.eye.to_array(),
                yaw_radians: camera.yaw,
                pitch_radians: camera.pitch,
                aspect_ratio: camera.aspect,
            },
            render: ProfileRenderSettings {
                surface_width: renderer_snapshot.surface_width,
                surface_height: renderer_snapshot.surface_height,
                render_width: renderer_snapshot.render_width,
                render_height: renderer_snapshot.render_height,
                render_scale: settings.render_scale,
                msaa_samples: settings.msaa_samples,
                shadows_enabled: settings.shadows_enabled,
                shadow_pcf_samples: settings.shadow_pcf_samples,
                environment_name: renderer_snapshot.environment_name,
                environment_path: renderer_snapshot.environment_path,
                environment_mip_count: renderer_snapshot.environment_mip_count,
                unlocked_fps: settings.unlocked_fps,
                key_light_intensity: settings.key_light_intensity,
                fill_light_intensity: settings.fill_light_intensity,
                environment_intensity: settings.environment_intensity,
                exposure_ev: settings.exposure_ev,
                debug_view: settings.debug_view,
            },
            scene: ProfileSceneSnapshot {
                objects: world.objects().len(),
                draw_calls: timings.draw_calls,
                triangles: timings.triangle_count,
                meshes: timings.active_meshes,
                materials: timings.active_materials,
                batches: timings.render_batches,
                instances: timings.active_instances,
                asset_paths: world
                    .objects()
                    .iter()
                    .filter_map(|object| object.asset_source())
                    .map(|source| source.path.display().to_string())
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect(),
                estimated_asset_bounds_screen_percent: renderer_snapshot
                    .estimated_asset_bounds_screen_percent,
            },
            samples: Vec::new(),
        }
    }

    fn tick(&mut self, timings: RenderTimings, cpu_frame_ms: f32, fps: f32) -> bool {
        let now = Instant::now();
        if self.phase == ProfileCapturePhase::Warmup {
            if now.duration_since(self.phase_started_at) < PROFILE_WARMUP {
                return false;
            }
            self.phase = ProfileCapturePhase::Recording;
            self.phase_started_at = now;
            self.last_gpu_sample_id = timings.gpu_sample_id;
            return false;
        }

        let elapsed = now.duration_since(self.phase_started_at);
        let has_new_gpu_sample = timings.gpu_sample_id != self.last_gpu_sample_id;
        if has_new_gpu_sample {
            self.last_gpu_sample_id = timings.gpu_sample_id;
        }
        self.samples.push(ProfileSample {
            elapsed_ms: elapsed.as_secs_f32() * 1000.0,
            fps,
            cpu_frame_ms,
            cpu_ui_ms: timings.ui_cpu_ms,
            cpu_world_update_ms: timings.world_update_cpu_ms,
            cpu_animation_ms: timings.animation_cpu_ms,
            cpu_scene_ms: timings.scene_cpu_ms,
            cpu_world_transform_ms: timings.world_transform_cpu_ms,
            cpu_scene_traversal_ms: timings.scene_traversal_cpu_ms,
            cpu_batch_rebuild_ms: timings.batch_rebuild_cpu_ms,
            cpu_draw_prep_ms: timings.draw_prep_cpu_ms,
            cpu_acquire_ms: timings.acquire_cpu_ms,
            cpu_submit_ms: timings.encode_submit_cpu_ms,
            gpu_sample_id: has_new_gpu_sample.then_some(timings.gpu_sample_id),
            gpu_render_ms: has_new_gpu_sample.then_some(timings.gpu_frame_ms).flatten(),
            gpu_shadow_map_ms: has_new_gpu_sample
                .then_some(timings.gpu_shadow_map_ms)
                .flatten(),
            gpu_opaque_ms: has_new_gpu_sample
                .then_some(timings.gpu_opaque_pass_ms)
                .flatten(),
            gpu_transparent_ms: has_new_gpu_sample
                .then_some(timings.gpu_transparent_pass_ms)
                .flatten(),
            gpu_glass_ms: has_new_gpu_sample
                .then_some(timings.gpu_glass_pass_ms)
                .flatten(),
            gpu_postprocess_ms: has_new_gpu_sample
                .then_some(timings.gpu_postprocess_pass_ms)
                .flatten(),
            draw_calls: timings.draw_calls,
            triangles: timings.triangle_count,
            meshes: timings.active_meshes,
            materials: timings.active_materials,
            batches: timings.render_batches,
            instances: timings.active_instances,
        });
        elapsed >= PROFILE_DURATION
    }

    fn progress_text(&self) -> String {
        let elapsed = self.phase_started_at.elapsed().as_secs_f32();
        match self.phase {
            ProfileCapturePhase::Warmup => format!(
                "Warming up: {:.1} s remaining; camera and animation are frozen",
                (PROFILE_WARMUP.as_secs_f32() - elapsed).max(0.0)
            ),
            ProfileCapturePhase::Recording => format!(
                "Recording: {:.1}/{:.0} s; {} frame samples",
                elapsed.min(PROFILE_DURATION.as_secs_f32()),
                PROFILE_DURATION.as_secs_f32(),
                self.samples.len()
            ),
        }
    }

    fn write_log(self) -> Result<String, String> {
        if self.samples.is_empty() {
            return Err("Profile capture finished without samples".to_owned());
        }
        let written_at_unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| format!("Could not read the system clock: {error}"))?
            .as_millis();
        let written_at_unix_ms = u64::try_from(written_at_unix_ms)
            .map_err(|error| format!("Profile timestamp is out of range: {error}"))?;
        let directory = profile_log_directory()?;
        std::fs::create_dir_all(&directory)
            .map_err(|error| format!("Could not create {}: {error}", directory.display()))?;
        let path = directory.join(format!("profile-{written_at_unix_ms}.json"));
        let log = ProfileLog {
            schema_version: 3,
            app_version: env!("CARGO_PKG_VERSION").to_owned(),
            written_at_unix_ms,
            scene_path: self.scene_path,
            gpu_adapter: self.gpu_adapter,
            warmup_seconds: PROFILE_WARMUP.as_secs(),
            capture_seconds: PROFILE_DURATION.as_secs(),
            camera: self.camera,
            render: self.render,
            scene: self.scene,
            summary: ProfileSummary::from_samples(&self.samples),
            samples: self.samples,
        };
        let bytes = serde_json::to_vec_pretty(&log)
            .map_err(|error| format!("Could not serialize profile capture: {error}"))?;
        std::fs::write(&path, bytes)
            .map_err(|error| format!("Could not write {}: {error}", path.display()))?;
        Ok(format!("Profile saved: {}", path.display()))
    }
}

impl ProfileSummary {
    fn from_samples(samples: &[ProfileSample]) -> Self {
        Self {
            cpu_frame_ms: summarize_profile_metric(
                samples.iter().map(|sample| sample.cpu_frame_ms),
            ),
            cpu_world_update_ms: summarize_profile_metric(
                samples.iter().map(|sample| sample.cpu_world_update_ms),
            ),
            cpu_animation_ms: summarize_profile_metric(
                samples.iter().map(|sample| sample.cpu_animation_ms),
            ),
            cpu_acquire_ms: summarize_profile_metric(
                samples.iter().map(|sample| sample.cpu_acquire_ms),
            ),
            cpu_world_transform_ms: summarize_profile_metric(
                samples.iter().map(|sample| sample.cpu_world_transform_ms),
            ),
            cpu_scene_traversal_ms: summarize_profile_metric(
                samples.iter().map(|sample| sample.cpu_scene_traversal_ms),
            ),
            cpu_batch_rebuild_ms: summarize_profile_metric(
                samples.iter().map(|sample| sample.cpu_batch_rebuild_ms),
            ),
            cpu_draw_prep_ms: summarize_profile_metric(
                samples.iter().map(|sample| sample.cpu_draw_prep_ms),
            ),
            gpu_render_ms: summarize_profile_metric(
                samples.iter().filter_map(|sample| sample.gpu_render_ms),
            ),
            gpu_shadow_map_ms: summarize_profile_metric(
                samples.iter().filter_map(|sample| sample.gpu_shadow_map_ms),
            ),
            gpu_opaque_ms: summarize_profile_metric(
                samples.iter().filter_map(|sample| sample.gpu_opaque_ms),
            ),
            gpu_transparent_ms: summarize_profile_metric(
                samples
                    .iter()
                    .filter_map(|sample| sample.gpu_transparent_ms),
            ),
            gpu_glass_ms: summarize_profile_metric(
                samples.iter().filter_map(|sample| sample.gpu_glass_ms),
            ),
            gpu_postprocess_ms: summarize_profile_metric(
                samples
                    .iter()
                    .filter_map(|sample| sample.gpu_postprocess_ms),
            ),
        }
    }
}

fn summarize_profile_metric(values: impl Iterator<Item = f32>) -> ProfileMetricSummary {
    let mut values: Vec<_> = values.filter(|value| value.is_finite()).collect();
    values.sort_by(f32::total_cmp);
    if values.is_empty() {
        return ProfileMetricSummary {
            sample_count: 0,
            median: None,
            p95: None,
        };
    }
    let middle = values.len() / 2;
    let median = if values.len().is_multiple_of(2) {
        (values[middle - 1] + values[middle]) * 0.5
    } else {
        values[middle]
    };
    let p95_index = ((values.len() as f32 * 0.95).ceil() as usize).saturating_sub(1);
    ProfileMetricSummary {
        sample_count: values.len(),
        median: Some(median),
        p95: Some(values[p95_index]),
    }
}

fn profile_log_directory() -> Result<PathBuf, String> {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .map(|path| path.join("MyEngine").join("profile_logs"))
        .ok_or_else(|| {
            "APPDATA is unavailable; could not choose a profile log directory".to_owned()
        })
}

impl RenderSnapshot {
    fn capture(state: &RendererStateSnapshot) -> Self {
        Self {
            settings: state.settings,
            materials: state.materials.clone(),
        }
    }

    fn into_state(self) -> RendererStateSnapshot {
        RendererStateSnapshot {
            settings: self.settings,
            materials: self.materials,
        }
    }
}

pub struct DebugUi {
    context: egui::Context,
    platform: egui_winit::State,
    renderer: egui_wgpu::Renderer,
    visible: bool,
    active_tab: EditorTab,
    show_camera_settings: bool,
    camera_control_mode: CameraControlMode,
    camera_look_button: CameraLookButton,
    environment_path: String,
    status: Option<Result<String, String>>,
    environment_dialog: Option<mpsc::Receiver<Option<PathBuf>>>,
    selected_material: usize,
    asset_path: String,
    asset_status: Option<Result<String, String>>,
    asset_request: Option<(PathBuf, Result<ParsedAsset, String>)>,
    asset_dialog: Option<mpsc::Receiver<Option<PathBuf>>>,
    scene_path: String,
    scene_dirty: bool,
    scene_status: Option<Result<String, String>>,
    profile_capture: Option<ProfileCapture>,
    profile_status: Option<Result<String, String>>,
    scene_save_dialog: Option<mpsc::Receiver<Option<PathBuf>>>,
    scene_load_dialog: Option<mpsc::Receiver<Option<PathBuf>>>,
    scene_save_request: Option<PathBuf>,
    scene_load_request: Option<(PathBuf, Result<LoadedScene, String>)>,
    scene_environment_request: Option<Option<PathBuf>>,
    scene_environment_load_pending: bool,
    selected_scene_item: Option<SceneSelection>,
    multi_selection: Vec<ObjectId>,
    marquee_selection: Option<MarqueeSelection>,
    multi_drag: Option<MultiDrag>,
    morph_filter: String,
    history: UndoHistory,
    gizmo_mode: GizmoMode,
    gizmo_drag: Option<GizmoDrag>,
    viewport_rect: Option<egui::Rect>,
    last_pointer_pos: Option<egui::Pos2>,
    prepared: Option<PreparedFrame>,
}

fn edit_transform(ui: &mut egui::Ui, transform: &mut Transform) -> bool {
    let (mut pitch, mut yaw, mut roll) = transform.rotation.to_euler(EulerRot::XYZ);
    pitch = pitch.to_degrees();
    yaw = yaw.to_degrees();
    roll = roll.to_degrees();
    let mut changed = false;
    let mut rotation_changed = false;
    egui::Grid::new("transform-inspector")
        .num_columns(4)
        .spacing(egui::vec2(6.0, 5.0))
        .show(ui, |ui| {
            ui.weak("");
            ui.weak("X");
            ui.weak("Y");
            ui.weak("Z");
            ui.end_row();

            ui.label("Position");
            changed |= ui
                .add_sized(
                    [72.0, 26.0],
                    egui::DragValue::new(&mut transform.position.x)
                        .speed(0.1)
                        .range(-100_000.0..=100_000.0),
                )
                .changed();
            changed |= ui
                .add_sized(
                    [72.0, 26.0],
                    egui::DragValue::new(&mut transform.position.y)
                        .speed(0.1)
                        .range(-100_000.0..=100_000.0),
                )
                .changed();
            changed |= ui
                .add_sized(
                    [72.0, 26.0],
                    egui::DragValue::new(&mut transform.position.z)
                        .speed(0.1)
                        .range(-100_000.0..=100_000.0),
                )
                .changed();
            ui.end_row();

            ui.label("Rotation");
            let value_changed = ui
                .add_sized(
                    [72.0, 26.0],
                    egui::DragValue::new(&mut pitch)
                        .speed(1.0)
                        .range(-36_000.0..=36_000.0)
                        .suffix("°"),
                )
                .changed();
            rotation_changed |= value_changed;
            changed |= value_changed;
            let value_changed = ui
                .add_sized(
                    [72.0, 26.0],
                    egui::DragValue::new(&mut yaw)
                        .speed(1.0)
                        .range(-36_000.0..=36_000.0)
                        .suffix("°"),
                )
                .changed();
            rotation_changed |= value_changed;
            changed |= value_changed;
            let value_changed = ui
                .add_sized(
                    [72.0, 26.0],
                    egui::DragValue::new(&mut roll)
                        .speed(1.0)
                        .range(-36_000.0..=36_000.0)
                        .suffix("°"),
                )
                .changed();
            rotation_changed |= value_changed;
            changed |= value_changed;
            ui.end_row();

            ui.label("Scale");
            changed |= ui
                .add_sized(
                    [72.0, 26.0],
                    egui::DragValue::new(&mut transform.scale.x)
                        .speed(0.05)
                        .range(-1_000.0..=1_000.0),
                )
                .changed();
            changed |= ui
                .add_sized(
                    [72.0, 26.0],
                    egui::DragValue::new(&mut transform.scale.y)
                        .speed(0.05)
                        .range(-1_000.0..=1_000.0),
                )
                .changed();
            changed |= ui
                .add_sized(
                    [72.0, 26.0],
                    egui::DragValue::new(&mut transform.scale.z)
                        .speed(0.05)
                        .range(-1_000.0..=1_000.0),
                )
                .changed();
            ui.end_row();
        });
    if rotation_changed {
        transform.rotation = Quat::from_euler(
            EulerRot::XYZ,
            pitch.to_radians(),
            yaw.to_radians(),
            roll.to_radians(),
        );
    }
    changed
}

fn edit_vec3_fields(ui: &mut egui::Ui, label: &str, values: &mut [f32; 3]) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(label);
        for (axis, value) in ["X", "Y", "Z"].into_iter().zip(values) {
            ui.weak(axis);
            changed |= ui
                .add(
                    egui::DragValue::new(value)
                        .speed(0.05)
                        .range(-1000.0..=1000.0),
                )
                .changed();
        }
    });
    changed
}

fn project_to_screen(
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

fn axis_vector(axis: usize) -> Vec3 {
    match axis {
        0 => Vec3::X,
        1 => Vec3::Y,
        _ => Vec3::Z,
    }
}

fn gizmo_axis_increment(
    previous_pointer: egui::Pos2,
    pointer: egui::Pos2,
    screen_direction: egui::Vec2,
    world_per_pixel: f32,
) -> f32 {
    let screen_delta = pointer - previous_pointer;
    let amount = screen_delta.dot(screen_direction) * world_per_pixel;
    if amount.is_finite() { amount } else { 0.0 }
}

fn rotate_object_transform_around_pivot(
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

fn rotation_ring_basis(axis: usize) -> (Vec3, Vec3) {
    match axis {
        0 => (Vec3::Y, Vec3::Z),
        1 => (Vec3::Z, Vec3::X),
        _ => (Vec3::X, Vec3::Y),
    }
}

fn world_with_pending_edits(
    world: &World,
    scene_edits: &[SceneEdit],
    gizmo_edit: Option<&SceneEdit>,
    local_lights: Option<&[LocalLight]>,
    animation_time: Option<(ModelGroupId, f32)>,
) -> Result<World, String> {
    let mut pending = world.clone();
    for edit in scene_edits {
        edit.apply(&mut pending)?;
    }
    if let Some(edit) = gizmo_edit {
        edit.apply(&mut pending)?;
    }
    if let Some(local_lights) = local_lights {
        pending.set_local_lights(local_lights.to_vec());
    }
    if let Some((group_id, time)) = animation_time {
        pending
            .model_group_mut(group_id)
            .and_then(|group| group.animation.as_mut())
            .ok_or("Model group has no animation playback")?
            .time = time;
    }
    Ok(pending)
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

fn multi_selection_world_position(world: &World, ids: &[ObjectId]) -> Option<Vec3> {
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

fn gizmo_world_position(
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

const LOCAL_LIGHT_ICON_PICK_RADIUS: f32 = 12.0;

fn pick_local_light_icon(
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

fn paint_local_light_icons(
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

fn pick_scene_object(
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

fn object_id(selection: SceneSelection) -> Option<ObjectId> {
    match selection {
        SceneSelection::Part(id) | SceneSelection::Object(id) => Some(id),
        SceneSelection::Model(_) | SceneSelection::Light(_) => None,
    }
}

fn normalized_selection_rect(start: egui::Pos2, end: egui::Pos2) -> egui::Rect {
    egui::Rect::from_two_pos(start, end)
}

fn marquee_scene_objects(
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

fn distance_to_segment(point: egui::Pos2, start: egui::Pos2, end: egui::Pos2) -> f32 {
    let segment = end - start;
    let length_squared = segment.length_sq();
    if length_squared <= f32::EPSILON {
        return point.distance(start);
    }
    let t = ((point - start).dot(segment) / length_squared).clamp(0.0, 1.0);
    point.distance(start + segment * t)
}

fn rotation_ring_points(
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

fn drag_local_light(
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

fn paint_scene_gizmo(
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

impl DebugUi {
    pub fn new(window: &Arc<Window>, device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let context = egui::Context::default();
        let mut visuals = egui::Visuals::dark();
        visuals.override_text_color = Some(egui::Color32::from_rgb(222, 222, 222));
        visuals.weak_text_color = Some(egui::Color32::from_rgb(150, 150, 150));
        visuals.panel_fill = egui::Color32::from_rgb(30, 30, 30);
        visuals.window_fill = egui::Color32::from_rgb(38, 38, 38);
        visuals.extreme_bg_color = egui::Color32::from_rgb(24, 24, 24);
        visuals.faint_bg_color = egui::Color32::from_rgb(44, 44, 44);
        visuals.selection.bg_fill = egui::Color32::from_rgb(68, 68, 68);
        visuals.selection.stroke = egui::Stroke::new(1.0_f32, egui::Color32::from_gray(115));
        visuals.widgets.noninteractive.bg_fill = egui::Color32::from_rgb(36, 36, 36);
        visuals.widgets.noninteractive.bg_stroke =
            egui::Stroke::new(1.0_f32, egui::Color32::from_gray(53));
        visuals.widgets.inactive.bg_fill = egui::Color32::from_rgb(48, 48, 48);
        visuals.widgets.inactive.weak_bg_fill = egui::Color32::from_rgb(42, 42, 42);
        visuals.widgets.inactive.bg_stroke =
            egui::Stroke::new(1.0_f32, egui::Color32::from_gray(72));
        visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(61, 61, 61);
        visuals.widgets.hovered.weak_bg_fill = egui::Color32::from_rgb(56, 56, 56);
        visuals.widgets.hovered.bg_stroke =
            egui::Stroke::new(1.0_f32, egui::Color32::from_gray(90));
        visuals.widgets.active.bg_fill = egui::Color32::from_rgb(68, 68, 68);
        visuals.widgets.active.weak_bg_fill = egui::Color32::from_rgb(62, 62, 62);
        visuals.widgets.open.bg_fill = egui::Color32::from_rgb(48, 48, 48);
        visuals.widgets.open.weak_bg_fill = egui::Color32::from_rgb(48, 48, 48);
        visuals.collapsing_header_frame = true;
        visuals.button_frame = true;
        context.set_visuals(visuals);
        let mut style = (*context.style()).clone();
        style.spacing.item_spacing = egui::vec2(8.0, 7.0);
        style.spacing.button_padding = egui::vec2(10.0, 7.0);
        style.spacing.window_margin = egui::Margin::same(12);
        style.spacing.menu_margin = egui::Margin::same(8);
        context.set_style(style);
        let platform = egui_winit::State::new(
            context.clone(),
            egui::ViewportId::ROOT,
            window.as_ref(),
            Some(window.scale_factor() as f32),
            window.theme(),
            Some(device.limits().max_texture_dimension_2d as usize),
        );
        Self {
            context,
            platform,
            renderer: egui_wgpu::Renderer::new(device, format, None, 1, false),
            visible: true,
            active_tab: EditorTab::Scene,
            show_camera_settings: false,
            camera_control_mode: CameraControlMode::HoldMouseButton,
            camera_look_button: CameraLookButton::Right,
            environment_path: String::new(),
            status: None,
            environment_dialog: None,
            selected_material: 0,
            asset_path: String::new(),
            asset_status: None,
            asset_request: None,
            asset_dialog: None,
            scene_path: String::new(),
            scene_dirty: false,
            scene_status: None,
            profile_capture: None,
            profile_status: None,
            scene_save_dialog: None,
            scene_load_dialog: None,
            scene_save_request: None,
            scene_load_request: None,
            scene_environment_request: None,
            scene_environment_load_pending: false,
            selected_scene_item: None,
            multi_selection: Vec::new(),
            marquee_selection: None,
            multi_drag: None,
            morph_filter: String::new(),
            history: UndoHistory::default(),
            gizmo_mode: GizmoMode::Move,
            gizmo_drag: None,
            viewport_rect: None,
            last_pointer_pos: None,
            prepared: None,
        }
    }

    pub fn on_window_event(&mut self, window: &Window, event: &winit::event::WindowEvent) -> bool {
        let consumed = self.platform.on_window_event(window, event).consumed;
        if let winit::event::WindowEvent::CursorMoved { position, .. } = event {
            let pixels_per_point = window.scale_factor() as f32;
            self.last_pointer_pos = Some(egui::pos2(
                position.x as f32 / pixels_per_point,
                position.y as f32 / pixels_per_point,
            ));
        }
        let pointer_in_viewport = self.last_pointer_pos.is_some_and(|position| {
            self.viewport_rect
                .is_some_and(|rect| rect.contains(position))
        });
        if self.visible
            && pointer_in_viewport
            && self.camera_control_mode == CameraControlMode::HoldMouseButton
            && matches!(
                event,
                winit::event::WindowEvent::MouseInput {
                    state: winit::event::ElementState::Pressed,
                    button: winit::event::MouseButton::Left,
                    ..
                }
            )
        {
            return true;
        }
        if self.visible
            && pointer_in_viewport
            && self.camera_control_mode == CameraControlMode::ClickToCapture
            && matches!(
                event,
                winit::event::WindowEvent::MouseInput {
                    state: winit::event::ElementState::Pressed,
                    button: winit::event::MouseButton::Left,
                    ..
                }
            )
        {
            return false;
        }
        if self.visible
            && pointer_in_viewport
            && self.camera_control_mode == CameraControlMode::HoldMouseButton
            && matches!(
                event,
                winit::event::WindowEvent::MouseInput {
                    state: winit::event::ElementState::Pressed,
                    button,
                    ..
                } if *button == self.camera_look_button.mouse_button()
            )
        {
            return false;
        }
        consumed
    }

    pub fn toggle(&mut self) {
        self.visible = !self.visible;
    }

    pub fn camera_control_mode(&self) -> CameraControlMode {
        self.camera_control_mode
    }

    pub fn camera_look_button(&self) -> CameraLookButton {
        self.camera_look_button
    }

    pub fn profile_capture_active(&self) -> bool {
        self.profile_capture.is_some()
    }

    pub fn profile_environment_ready(&self, environment_is_loading: bool) -> bool {
        self.scene_environment_request.is_none()
            && !self.scene_environment_load_pending
            && !environment_is_loading
    }

    pub fn start_profile_capture(
        &mut self,
        camera: &Camera,
        renderer_snapshot: RendererProfileSnapshot,
        world: &World,
        timings: RenderTimings,
    ) {
        if self.profile_capture.is_none() {
            self.profile_capture = Some(ProfileCapture::new(
                camera,
                renderer_snapshot,
                world,
                self.scene_path.clone(),
                timings,
            ));
        }
    }

    pub fn take_profile_status(&mut self) -> Option<Result<String, String>> {
        self.profile_status.take()
    }

    pub fn animation_controller_target(&self, world: &World) -> Option<ModelGroupId> {
        if self.active_tab != EditorTab::Animation {
            return None;
        }
        match self.selected_scene_item {
            Some(SceneSelection::Model(group_id)) => Some(group_id),
            Some(SceneSelection::Part(object_id) | SceneSelection::Object(object_id)) => world
                .get_object(object_id)
                .and_then(RenderObject::model_group),
            Some(SceneSelection::Light(_)) => None,
            None => None,
        }
    }

    pub fn selected_object_ids(&self, world: &World) -> Vec<ObjectId> {
        if !self.multi_selection.is_empty() {
            return self.multi_selection.clone();
        }

        match self.selected_scene_item {
            Some(SceneSelection::Part(id) | SceneSelection::Object(id)) => vec![id],
            Some(SceneSelection::Model(group_id)) => world
                .objects()
                .iter()
                .enumerate()
                .filter_map(|(index, object)| {
                    let mut current = object.parent_node().or_else(|| object.model_group());
                    let mut visited = 0;
                    while let Some(id) = current {
                        if id == group_id {
                            return world.object_id_at(index);
                        }
                        current = world.model_group_parent(id);
                        visited += 1;
                        if visited > world.model_group_ids().len() {
                            break;
                        }
                    }
                    None
                })
                .collect(),
            Some(SceneSelection::Light(_)) | None => Vec::new(),
        }
    }

    fn update_profile_capture(&mut self, timings: RenderTimings, cpu_frame_ms: f32, fps: f32) {
        let finished = self
            .profile_capture
            .as_mut()
            .is_some_and(|capture| capture.tick(timings, cpu_frame_ms, fps));
        if finished && let Some(capture) = self.profile_capture.take() {
            self.profile_status = Some(capture.write_log());
        }
    }

    fn handle_environment_load_result(&mut self, result: Result<Option<PathBuf>, String>) {
        match result {
            Ok(Some(_)) => {
                self.status = Some(Ok("HDR environment loaded".to_owned()));
                if self.scene_environment_load_pending || self.scene_environment_request.is_some() {
                    self.scene_environment_load_pending = false;
                } else {
                    self.mark_scene_dirty();
                }
            }
            Ok(None) => {
                self.scene_environment_load_pending = false;
            }
            Err(error) => {
                self.scene_environment_load_pending = false;
                self.status = Some(Err(error));
            }
        }
    }

    pub(crate) fn environment_load_started(&mut self, result: Result<(), String>) {
        match result {
            Ok(()) if self.scene_environment_load_pending => {}
            Ok(()) => self.status = Some(Ok("Loading HDR environment...".to_owned())),
            Err(error) => {
                self.scene_environment_load_pending = false;
                self.status = Some(Err(error));
            }
        }
    }

    pub fn take_asset_request(&mut self) -> Option<(PathBuf, Result<ParsedAsset, String>)> {
        self.asset_request.take()
    }

    pub fn set_asset_status(&mut self, status: Result<String, String>) {
        self.asset_status = Some(status);
    }

    pub fn take_scene_save_request(&mut self) -> Option<PathBuf> {
        self.scene_save_request.take()
    }

    pub fn take_scene_load_request(&mut self) -> Option<(PathBuf, Result<LoadedScene, String>)> {
        self.scene_load_request.take()
    }

    pub fn set_scene_status(&mut self, status: Result<String, String>) {
        self.scene_status = Some(status);
    }

    pub fn scene_save_finished(&mut self, path: PathBuf, result: Result<String, String>) {
        if result.is_ok() {
            self.scene_path = path.display().to_string();
            self.scene_dirty = false;
        }
        self.scene_status = Some(result);
    }

    pub fn mark_scene_dirty(&mut self) {
        self.scene_dirty = true;
    }

    pub fn scene_loaded(&mut self, path: PathBuf, environment: Option<SceneEnvironment>) {
        self.scene_path = path.display().to_string();
        self.scene_dirty = false;
        self.selected_scene_item = None;
        self.multi_selection.clear();
        self.marquee_selection = None;
        self.multi_drag = None;
        self.history.clear();
        self.scene_environment_load_pending = false;
        self.scene_environment_request =
            environment.map(|environment| environment.path.map(PathBuf::from));
        if let Some(path) = self.scene_environment_request.as_ref() {
            self.environment_path = path
                .as_ref()
                .map(|path| path.display().to_string())
                .unwrap_or_default();
        }
    }

    pub fn record_undo_snapshot(&mut self, world: World, state: RendererStateSnapshot) {
        self.history.record_snapshot(
            world,
            self.selected_scene_item,
            RenderSnapshot::capture(&state),
        );
    }

    pub(crate) fn scene_command_applied(
        &mut self,
        previous_world: World,
        state: RendererStateSnapshot,
        selection: Option<SceneSelection>,
    ) {
        self.record_undo_snapshot(previous_world, state);
        self.selected_scene_item = selection;
        self.gizmo_drag = None;
        self.mark_scene_dirty();
    }

    pub(crate) fn scene_edit_applied(
        &mut self,
        previous_world: World,
        state: RendererStateSnapshot,
    ) {
        if self.gizmo_drag.is_none() && self.multi_drag.is_none() {
            self.record_undo_snapshot(previous_world, state);
        }
        self.mark_scene_dirty();
    }

    pub(crate) fn scene_transform_applied(&mut self) {
        self.mark_scene_dirty();
    }

    pub fn prepare_frame(
        &mut self,
        engine: &mut Engine,
        window: &Window,
        frame_time: f32,
        fps: f32,
        cpu_frame_time: f32,
        timings: RenderTimings,
        environment_load_result: Option<Result<Option<PathBuf>, String>>,
        renderer_state: &RendererStateSnapshot,
        renderer_view: &RendererEditorSnapshot<'_>,
    ) -> Vec<EditorCommand> {
        let camera = *engine.camera();
        let world = engine.world().clone();
        self.update_profile_capture(timings, cpu_frame_time, fps);
        if let Some(result) = environment_load_result {
            self.handle_environment_load_result(result);
        }
        let mut editor_commands = Vec::new();
        let mut scene_commands = Vec::new();
        let mut environment_load_queued = false;
        if !renderer_view.environment_is_loading
            && let Some(path) = self.scene_environment_request.take()
        {
            self.scene_environment_load_pending = true;
            environment_load_queued = true;
            editor_commands.push(EditorCommand::LoadEnvironment(path));
        }

        let initial_render_state = RenderSnapshot::capture(renderer_state);
        let mut render_state = initial_render_state.clone();
        let mut settings = render_state.settings;
        let material_count = render_state.materials.len();
        self.selected_material = self.selected_material.min(material_count.saturating_sub(1));
        let mut selected_params = render_state
            .materials
            .get(self.selected_material)
            .copied()
            .unwrap_or_default();
        let settings_before = settings;
        let selected_params_before = selected_params;
        let mut load_environment = false;
        let mut pick_environment = false;
        let mut start_profile_capture = false;
        let mut pick_asset = false;
        let mut pick_scene_to_save = false;
        let mut pick_scene_to_load = false;
        let mut add_cube = false;
        let mut add_empty_node = false;
        let mut duplicate_selection = false;
        let mut delete_selection = false;
        let mut undo_requested = false;
        let mut redo_requested = false;
        let mut save_requested = false;
        let mut save_current = false;
        let mut scene_modified = false;
        let mut gizmo_scene_edit = None;
        let mut add_local_light = None;
        let mut transform_change = None;
        let mut name_change = None;
        let mut animation_change = None;
        let mut animation_time_change = None;
        let mut parent_change = None;
        let mut morph_weights_change = None;
        let mut pause_morph_animation = None;
        let selection_is_valid = self
            .selected_scene_item
            .is_some_and(|selected| selection_is_valid(&world, selected));
        let mut selected_scene_item = if selection_is_valid {
            self.selected_scene_item
        } else {
            None
        };
        let local_lights_before = world.local_lights().to_vec();
        let mut local_lights_after = local_lights_before.clone();
        match engine.poll_io_job() {
            IoJobPoll::Completed(result) => match *result {
                IoJobResult::AssetImport { path, result } => {
                    self.asset_request = Some((path, result));
                    self.asset_status = Some(Ok("Preparing model for GPU upload...".to_owned()));
                }
                IoJobResult::SceneLoad { path, result } => {
                    self.scene_load_request = Some((path, result));
                }
            },
            IoJobPoll::Failed { kind, error } => {
                if kind == IoJobKind::AssetImport {
                    self.asset_status = Some(Err(error));
                } else {
                    self.scene_status = Some(Err(error));
                }
            }
            IoJobPoll::Pending => {}
        }
        if let Some(dialog) = &self.environment_dialog {
            match dialog.try_recv() {
                Ok(Some(path)) => {
                    self.environment_path = path.display().to_string();
                    load_environment = true;
                    self.environment_dialog = None;
                }
                Ok(None) => self.environment_dialog = None,
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.status = Some(Err("HDR file dialog failed unexpectedly".to_owned()));
                    self.environment_dialog = None;
                }
            }
        }
        if let Some(dialog) = &self.asset_dialog {
            match dialog.try_recv() {
                Ok(Some(path)) => {
                    self.asset_path = path.display().to_string();
                    match engine.start_asset_import(&path) {
                        Ok(()) => {
                            self.asset_status = Some(Ok("Reading model data...".to_owned()));
                        }
                        Err(error) => {
                            self.asset_status =
                                Some(Err(format!("Could not start model import: {error}")));
                        }
                    }
                    self.asset_dialog = None;
                }
                Ok(None) => self.asset_dialog = None,
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.asset_status =
                        Some(Err("Model file dialog failed unexpectedly".to_owned()));
                    self.asset_dialog = None;
                }
            }
        }
        if let Some(dialog) = &self.scene_save_dialog {
            match dialog.try_recv() {
                Ok(Some(path)) => {
                    self.scene_save_request = Some(path);
                    self.scene_save_dialog = None;
                }
                Ok(None) => self.scene_save_dialog = None,
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.scene_status =
                        Some(Err("Scene save dialog failed unexpectedly".to_owned()));
                    self.scene_save_dialog = None;
                }
            }
        }
        if let Some(dialog) = &self.scene_load_dialog {
            match dialog.try_recv() {
                Ok(Some(path)) => {
                    match engine.start_scene_load(&path) {
                        Ok(()) => {
                            self.scene_status =
                                Some(Ok("Reading scene and model files...".to_owned()));
                        }
                        Err(error) => {
                            self.scene_status =
                                Some(Err(format!("Could not start scene loading: {error}")));
                        }
                    }
                    self.scene_load_dialog = None;
                }
                Ok(None) => self.scene_load_dialog = None,
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.scene_status =
                        Some(Err("Scene open dialog failed unexpectedly".to_owned()));
                    self.scene_load_dialog = None;
                }
            }
        }
        let input = self.platform.take_egui_input(window);
        let output = self.context.run(input, |context| {
            if !self.visible {
                return;
            }
            let wants_keyboard_input = context.wants_keyboard_input();
            context.input_mut(|input| {
                if !wants_keyboard_input {
                    undo_requested |= input.consume_key(egui::Modifiers::COMMAND, egui::Key::Z);
                    redo_requested |= input.consume_key(egui::Modifiers::COMMAND, egui::Key::Y)
                        || input.consume_key(
                            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                            egui::Key::Z,
                        );
                }
                save_requested |= input.consume_key(egui::Modifiers::COMMAND, egui::Key::S);
            });
            let scene_io_enabled = !engine.is_io_busy()
                && self.scene_save_dialog.is_none()
                && self.scene_load_dialog.is_none()
                && self.scene_save_request.is_none()
                && self.scene_load_request.is_none()
                && self.asset_dialog.is_none()
                && self.asset_request.is_none();
            if save_requested && scene_io_enabled {
                if self.scene_path.is_empty() {
                    pick_scene_to_save = true;
                } else {
                    save_current = true;
                }
            }
            let import_enabled = self.asset_dialog.is_none()
                && !engine.is_io_busy()
                && self.scene_save_dialog.is_none()
                && self.scene_load_dialog.is_none()
                && self.scene_save_request.is_none()
                && self.scene_load_request.is_none();
            egui::TopBottomPanel::top("editor-toolbar")
                .exact_height(42.0)
                .show(context, |ui| {
                    egui::MenuBar::new().ui(ui, |ui| {
                        ui.menu_button("File", |ui| {
                            if ui
                                .add_enabled(scene_io_enabled, egui::Button::new("Open scene..."))
                                .clicked()
                            {
                                pick_scene_to_load = true;
                                ui.close();
                            }
                            if ui
                                .add_enabled(
                                    scene_io_enabled,
                                    egui::Button::new("Save scene").shortcut_text("Ctrl+S"),
                                )
                                .clicked()
                            {
                                if self.scene_path.is_empty() {
                                    pick_scene_to_save = true;
                                } else {
                                    save_current = true;
                                }
                                ui.close();
                            }
                            if ui
                                .add_enabled(
                                    scene_io_enabled,
                                    egui::Button::new("Save scene as..."),
                                )
                                .clicked()
                            {
                                pick_scene_to_save = true;
                                ui.close();
                            }
                        });
                        if ui
                            .add_enabled(
                                self.history.can_undo(),
                                egui::Button::new("Undo").shortcut_text("Ctrl+Z"),
                            )
                            .clicked()
                        {
                            undo_requested = true;
                        }
                        if ui
                            .add_enabled(
                                self.history.can_redo(),
                                egui::Button::new("Redo").shortcut_text("Ctrl+Y"),
                            )
                            .clicked()
                        {
                            redo_requested = true;
                        }
                        if ui
                            .add_enabled(import_enabled, egui::Button::new("Import model"))
                            .clicked()
                        {
                            pick_asset = true;
                        }
                        if ui
                            .add_enabled(scene_io_enabled, egui::Button::new("Add cube"))
                            .clicked()
                        {
                            add_cube = true;
                        }
                        if ui
                            .add_enabled(scene_io_enabled, egui::Button::new("Add empty node"))
                            .clicked()
                        {
                            add_empty_node = true;
                        }
                        let has_selection = selected_scene_item.is_some();
                        if ui
                            .add_enabled(
                                scene_io_enabled && has_selection,
                                egui::Button::new("Duplicate"),
                            )
                            .clicked()
                        {
                            duplicate_selection = true;
                        }
                        if ui
                            .add_enabled(
                                scene_io_enabled && has_selection,
                                egui::Button::new("Delete"),
                            )
                            .clicked()
                        {
                            delete_selection = true;
                        }
                        if ui
                            .add_enabled(
                                !renderer_view.environment_is_loading
                                    && !environment_load_queued
                                    && self.environment_dialog.is_none(),
                                egui::Button::new("Load HDR"),
                            )
                            .clicked()
                        {
                            pick_environment = true;
                        }
                        ui.separator();
                        for (mode, label) in [
                            (GizmoMode::Move, "Move"),
                            (GizmoMode::Rotate, "Rotate"),
                            (GizmoMode::Scale, "Scale"),
                        ] {
                            if ui
                                .selectable_label(self.gizmo_mode == mode, label)
                                .clicked()
                            {
                                self.gizmo_mode = mode;
                            }
                        }
                        ui.menu_button("View", |ui| {
                            if ui.button("Camera controls...").clicked() {
                                self.show_camera_settings = true;
                                ui.close();
                            }
                        });
                        ui.separator();
                        ui.label(format!("{:.0} FPS", fps));
                    });
                });
            egui::SidePanel::right("editor-sidebar")
                .default_width(400.0)
                .width_range(320.0..=520.0)
                .resizable(true)
                .show(context, |ui| {
                    ui.horizontal(|ui| {
                        if ui
                            .selectable_label(self.active_tab == EditorTab::Scene, "Scene")
                            .clicked()
                        {
                            self.active_tab = EditorTab::Scene;
                        }
                        if ui
                            .selectable_label(self.active_tab == EditorTab::Lights, "Lights")
                            .clicked()
                        {
                            self.active_tab = EditorTab::Lights;
                        }
                        if ui
                            .selectable_label(self.active_tab == EditorTab::Animation, "Animation")
                            .clicked()
                        {
                            self.active_tab = EditorTab::Animation;
                        }
                        if ui
                            .selectable_label(self.active_tab == EditorTab::Render, "Render")
                            .clicked()
                        {
                            self.active_tab = EditorTab::Render;
                        }
                    });
                    ui.separator();

                    egui::ScrollArea::vertical()
                        .id_salt("editor-sidebar-content")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            if self.active_tab == EditorTab::Scene {
                                draw_scene_panel(ScenePanelContext {
                                    ui,
                                    world: &world,
                                    scene_path: &self.scene_path,
                                    scene_dirty: self.scene_dirty,
                                    scene_loading: engine.io_job_status(IoJobKind::SceneLoad)
                                        != EngineIoJobStatus::Idle,
                                    scene_load_dialog: self.scene_load_dialog.is_some(),
                                    scene_save_dialog: self.scene_save_dialog.is_some(),
                                    scene_status: &self.scene_status,
                                    asset_path: &self.asset_path,
                                    asset_dialog: self.asset_dialog.is_some(),
                                    asset_import: engine.io_job_status(IoJobKind::AssetImport)
                                        != EngineIoJobStatus::Idle,
                                    asset_status: &self.asset_status,
                                    stored_selection: &mut self.selected_scene_item,
                                    selected_scene_item: &mut selected_scene_item,
                                    multi_selection: &self.multi_selection,
                                    morph_filter: &mut self.morph_filter,
                                    parent_change: &mut parent_change,
                                    name_change: &mut name_change,
                                    transform_change: &mut transform_change,
                                });
                            } else if self.active_tab == EditorTab::Lights {
                                selected_scene_item = draw_lights_panel(
                                    &mut self.scene_status,
                                    ui,
                                    &world,
                                    &mut local_lights_after,
                                    selected_scene_item,
                                    &mut add_local_light,
                                    &mut delete_selection,
                                );
                            } else if self.active_tab == EditorTab::Animation {
                                draw_animation_panel(
                                    ui,
                                    selected_scene_item,
                                    &world,
                                    &mut self.morph_filter,
                                    &mut animation_change,
                                    &mut animation_time_change,
                                    &mut pause_morph_animation,
                                    &mut morph_weights_change,
                                );
                            } else {
                                let environment_is_loading =
                                    renderer_view.environment_is_loading || environment_load_queued;
                                let actions: RenderPanelActions =
                                    draw_render_panel(RenderPanelContext {
                                        ui,
                                        frame_time,
                                        fps,
                                        cpu_frame_time,
                                        timings,
                                        supported_msaa_samples: renderer_view
                                            .supported_msaa_samples,
                                        environment_name: renderer_view.environment_name,
                                        environment_mip_count: renderer_view.environment_mip_count,
                                        environment_is_loading,
                                        material_labels: &renderer_view.material_labels,
                                        settings: &mut settings,
                                        selected_params: &mut selected_params,
                                        selected_material: &mut self.selected_material,
                                        material_count,
                                        profile_capture: &mut self.profile_capture,
                                        profile_status: &mut self.profile_status,
                                        environment_dialog: self.environment_dialog.is_some(),
                                        environment_path: &mut self.environment_path,
                                        status: &self.status,
                                    });
                                load_environment |= actions.load_environment;
                                pick_environment |= actions.pick_environment;
                                start_profile_capture = actions.start_profile_capture;
                            }
                        });
                    ui.separator();
                    ui.small("LMB: select/marquee/drag | Ctrl+LMB: add/remove | RMB: look");
                });

            if start_profile_capture {
                editor_commands.push(EditorCommand::StartProfileCapture);
            }

            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(context, |ui| {
                    let viewport_rect = ui.max_rect();
                    self.viewport_rect = Some(viewport_rect);
                    let had_gizmo_drag = self.gizmo_drag.is_some();
                    let had_multi_drag = self.multi_drag.is_some();
                    gizmo_scene_edit = paint_scene_gizmo(
                        ui,
                        viewport_rect,
                        context.screen_rect(),
                        &camera,
                        &world,
                        &mut local_lights_after,
                        &mut selected_scene_item,
                        &mut self.multi_selection,
                        &mut self.marquee_selection,
                        &mut self.multi_drag,
                        self.gizmo_mode,
                        &mut self.gizmo_drag,
                    );
                    if !had_gizmo_drag && self.gizmo_drag.is_some() {
                        self.history
                            .record_gizmo_start(&world, selected_scene_item, &render_state);
                    }
                    if !had_multi_drag && self.multi_drag.is_some() {
                        self.history
                            .record_gizmo_start(&world, selected_scene_item, &render_state);
                    }
                });

            if self.visible && self.show_camera_settings {
                egui::Window::new("Camera controls")
                    .default_width(300.0)
                    .resizable(false)
                    .open(&mut self.show_camera_settings)
                    .show(context, |ui| {
                        ui.label("Viewport navigation");
                        ui.separator();
                        ui.horizontal(|ui| {
                            if ui
                                .selectable_label(
                                    self.camera_control_mode == CameraControlMode::ClickToCapture,
                                    "Click to capture",
                                )
                                .clicked()
                            {
                                self.camera_control_mode = CameraControlMode::ClickToCapture;
                            }
                            if ui
                                .selectable_label(
                                    self.camera_control_mode == CameraControlMode::HoldMouseButton,
                                    "Hold mouse",
                                )
                                .clicked()
                            {
                                self.camera_control_mode = CameraControlMode::HoldMouseButton;
                            }
                        });
                        if self.camera_control_mode == CameraControlMode::ClickToCapture {
                            ui.label("Click the viewport to capture the cursor.");
                            ui.label("Press Esc to release it.");
                        } else {
                            ui.horizontal(|ui| {
                                ui.label("Look while holding");
                                egui::ComboBox::from_id_salt("camera-look-button")
                                    .selected_text(match self.camera_look_button {
                                        CameraLookButton::Left => "LMB",
                                        CameraLookButton::Right => "RMB",
                                    })
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(
                                            &mut self.camera_look_button,
                                            CameraLookButton::Right,
                                            "Right mouse button",
                                        );
                                        ui.selectable_value(
                                            &mut self.camera_look_button,
                                            CameraLookButton::Left,
                                            "Left mouse button",
                                        );
                                    });
                            });
                            ui.label("The cursor returns when the button is released.");
                        }
                        ui.separator();
                        ui.label("Move: W A S D");
                        ui.label("Up / down: Space / Shift");
                    });
            }
        });
        let local_light_collection_change_requested = add_local_light.is_some();
        if let Some(kind) = add_local_light {
            let forward = Vec3::new(
                camera.yaw.cos() * camera.pitch.cos(),
                camera.pitch.sin(),
                camera.yaw.sin() * camera.pitch.cos(),
            )
            .normalize();
            let position = (camera.eye + forward * 3.0).to_array();
            let name = match kind {
                LocalLightKind::Point => format!("Point Light {}", world.local_lights().len() + 1),
                LocalLightKind::Spot => format!("Spot Light {}", world.local_lights().len() + 1),
            };
            let light = match kind {
                LocalLightKind::Point => LocalLight::point(name, position),
                LocalLightKind::Spot => LocalLight::spot(name, position, forward.to_array()),
            };
            match world.validate_local_light(&light) {
                Ok(()) => {
                    let index = local_lights_after.len();
                    local_lights_after.push(light);
                    selected_scene_item = Some(SceneSelection::Light(index));
                }
                Err(error) => self.scene_status = Some(Err(error)),
            }
        }
        let local_lights_changed = local_lights_after != local_lights_before;
        let local_lights_override = local_lights_changed.then_some(local_lights_after.as_slice());
        self.selected_scene_item = selected_scene_item;
        match selected_scene_item {
            Some(selection) => {
                if let Some(id) = object_id(selection) {
                    if !self.multi_selection.contains(&id) {
                        self.multi_selection.clear();
                        self.multi_selection.push(id);
                    }
                } else {
                    self.multi_selection.clear();
                }
            }
            None => self.multi_selection.clear(),
        }
        let render_state_modified =
            settings != settings_before || selected_params != selected_params_before;
        let mut scene_edits = Vec::new();
        if let Some((group_id, parent)) = parent_change
            && world.model_group_parent(group_id) != parent
        {
            scene_edits.push(SceneEdit::ReparentModelGroup(group_id, parent));
        }
        if let Some((selection, name)) = name_change
            && selected_name(&world, selection).is_some_and(|current| current != name.as_str())
        {
            scene_edits.push(SceneEdit::SetName(selection, name));
        }
        if let Some((selection, transform)) = transform_change
            && selected_transform(&world, selection).is_some_and(|current| {
                current.position != transform.position
                    || current.rotation != transform.rotation
                    || current.scale != transform.scale
            })
        {
            scene_edits.push(SceneEdit::SetTransform(selection, transform));
        }
        if let Some((group_id, mut playback)) = animation_change
            && let Some(current) = world
                .model_group(group_id)
                .and_then(|group| group.animation)
        {
            if pause_morph_animation == Some(group_id) {
                playback.playing = false;
            }
            if playback != current {
                scene_edits.push(SceneEdit::SetAnimationPlayback(group_id, playback));
            }
        } else if let Some(group_id) = pause_morph_animation
            && let Some(mut playback) = world
                .model_group(group_id)
                .and_then(|group| group.animation)
        {
            playback.playing = false;
            if world
                .model_group(group_id)
                .and_then(|group| group.animation)
                != Some(playback)
            {
                scene_edits.push(SceneEdit::SetAnimationPlayback(group_id, playback));
            }
        }
        if let Some((selection, weights)) = morph_weights_change
            && let SceneSelection::Part(object_id) | SceneSelection::Object(object_id) = selection
            && world
                .get_object(object_id)
                .is_some_and(|object| object.morph_weights() != weights)
        {
            scene_edits.push(SceneEdit::SetMorphWeights(object_id, weights));
        }
        if render_state_modified {
            self.history
                .record(&world, selected_scene_item, &render_state);
        } else if scene_edits.is_empty() && local_lights_changed {
            if local_light_collection_change_requested {
                self.history
                    .record(&world, selected_scene_item, &render_state);
            } else if let Some(SceneSelection::Light(index)) = selected_scene_item {
                let pointer_down = self.context.input(|input| input.pointer.any_down());
                self.history.record_local_light(
                    &world,
                    selected_scene_item,
                    index,
                    pointer_down,
                    &render_state,
                );
            } else {
                self.history
                    .record(&world, selected_scene_item, &render_state);
            }
        }
        let transform_edit = match scene_edits.as_slice() {
            [SceneEdit::SetTransform(selection, transform)] => Some((*selection, *transform)),
            _ => None,
        };
        if let Some((selection, _)) = transform_edit {
            let pointer_down = self.context.input(|input| input.pointer.any_down());
            self.history.record_transform_with_local_lights(
                &world,
                selected_scene_item,
                selection,
                pointer_down,
                &render_state,
                local_lights_override,
            );
        }
        scene_modified |= local_lights_changed;
        scene_modified |= render_state_modified;
        if render_state_modified {
            render_state.settings = settings;
            if let Some(params) = render_state.materials.get_mut(self.selected_material) {
                *params = selected_params;
            }
        }
        if save_current {
            self.scene_save_request = Some(PathBuf::from(&self.scene_path));
            self.scene_status = None;
        }
        if !self.context.input(|input| input.pointer.any_down()) {
            self.history.active_transform_selection = None;
            self.history.active_local_light = None;
        }
        let mut history_state_restored = false;
        if undo_requested {
            let mut undo_render_state = render_state.clone();
            let mut undo_world = match world_with_pending_edits(
                &world,
                &scene_edits,
                gizmo_scene_edit.as_ref(),
                local_lights_override,
                animation_time_change,
            ) {
                Ok(world) => world,
                Err(error) => {
                    self.scene_status = Some(Err(error));
                    world.clone()
                }
            };
            let undone = self.history.undo_with_local_lights(
                &mut undo_world,
                &mut selected_scene_item,
                &mut undo_render_state,
                None,
            );
            scene_modified |= undone;
            if undone {
                history_state_restored = true;
                render_state = undo_render_state;
                scene_commands.push(SceneCommand::RestoreWorld(Box::new(undo_world)));
            }
            self.gizmo_drag = None;
        } else if redo_requested {
            let mut redo_render_state = render_state.clone();
            let mut redo_world = match world_with_pending_edits(
                &world,
                &scene_edits,
                gizmo_scene_edit.as_ref(),
                local_lights_override,
                animation_time_change,
            ) {
                Ok(world) => world,
                Err(error) => {
                    self.scene_status = Some(Err(error));
                    world.clone()
                }
            };
            let redone = self.history.redo_with_local_lights(
                &mut redo_world,
                &mut selected_scene_item,
                &mut redo_render_state,
                None,
            );
            scene_modified |= redone;
            if redone {
                history_state_restored = true;
                render_state = redo_render_state;
                scene_commands.push(SceneCommand::RestoreWorld(Box::new(redo_world)));
            }
            self.gizmo_drag = None;
        }
        if !scene_edits.is_empty() && !history_state_restored {
            if let Some((selection, transform)) = transform_edit {
                scene_commands.push(SceneCommand::SetTransform(selection, transform));
            } else {
                scene_commands.push(SceneCommand::Edit(scene_edits));
            }
        }
        if let Some(edit) = gizmo_scene_edit
            && !history_state_restored
        {
            match edit {
                SceneEdit::SetTransform(selection, transform) => {
                    scene_commands.push(SceneCommand::SetTransform(selection, transform));
                }
                edit @ SceneEdit::SetMultipleTransforms(_) => {
                    scene_commands.push(SceneCommand::Edit(vec![edit]));
                }
                _ => {}
            }
        }
        if let Some((group_id, time)) = animation_time_change
            && !history_state_restored
        {
            scene_commands.push(SceneCommand::SetAnimationTime(group_id, time));
        }
        if local_lights_changed && !history_state_restored {
            scene_commands.push(SceneCommand::SetLocalLights(local_lights_after));
        }
        if add_cube {
            let forward = Vec3::new(
                camera.yaw.cos() * camera.pitch.cos(),
                camera.pitch.sin(),
                camera.yaw.sin() * camera.pitch.cos(),
            )
            .normalize();
            scene_commands.push(SceneCommand::AddObject(
                RenderObject::new(
                    Transform::from_translation(camera.eye + forward * 4.0),
                    MESH_CUBE,
                    MATERIAL_DEFAULT,
                )
                .with_name("Cube"),
            ));
        }
        if add_empty_node {
            let forward = Vec3::new(
                camera.yaw.cos() * camera.pitch.cos(),
                camera.pitch.sin(),
                camera.yaw.sin() * camera.pitch.cos(),
            )
            .normalize();
            scene_commands.push(SceneCommand::AddEmptyNode {
                name: "Empty node".to_owned(),
                transform: Transform::from_translation(camera.eye + forward * 4.0),
            });
        }
        if duplicate_selection && let Some(selection) = selected_scene_item {
            scene_commands.push(SceneCommand::DuplicateSceneItem(selection));
        }
        if delete_selection && let Some(selection) = selected_scene_item {
            scene_commands.push(SceneCommand::DeleteSceneItem(selection));
        }
        if scene_modified {
            self.mark_scene_dirty();
        }
        self.selected_scene_item = selected_scene_item;
        self.platform
            .handle_platform_output(window, output.platform_output);

        if pick_asset {
            match Self::open_file_dialog(window, "3D models", &["glb", "gltf", "obj"], "model") {
                Ok(receiver) => {
                    self.asset_dialog = Some(receiver);
                    self.asset_status = None;
                }
                Err(error) => {
                    self.asset_status =
                        Some(Err(format!("Could not open model file dialog: {error}")));
                }
            }
        }
        if pick_environment {
            match Self::open_file_dialog(window, "HDR environment", &["hdr", "exr"], "environment")
            {
                Ok(receiver) => {
                    self.environment_dialog = Some(receiver);
                    self.status = None;
                }
                Err(error) => {
                    self.status = Some(Err(format!(
                        "Could not open HDR environment file dialog: {error}"
                    )));
                }
            }
        }
        if pick_scene_to_load {
            match Self::open_file_dialog(
                window,
                "BoneSmashing scenes",
                &["bse-scene", "json"],
                "scene-open",
            ) {
                Ok(receiver) => {
                    self.scene_load_dialog = Some(receiver);
                    self.scene_status = None;
                }
                Err(error) => {
                    self.scene_status =
                        Some(Err(format!("Could not open scene file dialog: {error}")));
                }
            }
        }
        if pick_scene_to_save {
            match Self::save_file_dialog(window) {
                Ok(receiver) => {
                    self.scene_save_dialog = Some(receiver);
                    self.scene_status = None;
                }
                Err(error) => {
                    self.scene_status =
                        Some(Err(format!("Could not open scene save dialog: {error}")));
                }
            }
        }
        if load_environment && !self.environment_path.trim().is_empty() {
            editor_commands.push(EditorCommand::LoadEnvironment(Some(
                Path::new(self.environment_path.trim()).to_path_buf(),
            )));
        }
        if render_state != initial_render_state {
            editor_commands.push(EditorCommand::ApplyState(render_state.into_state()));
        }
        editor_commands.extend(scene_commands.into_iter().map(EditorCommand::Scene));

        let size = window.inner_size();
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [size.width.max(1), size.height.max(1)],
            pixels_per_point: output.pixels_per_point,
        };
        let paint_jobs = self
            .context
            .tessellate(output.shapes, output.pixels_per_point);
        self.prepared = Some(PreparedFrame {
            paint_jobs,
            textures_delta: output.textures_delta,
            screen,
        });
        editor_commands
    }

    fn open_file_dialog(
        window: &Window,
        filter: &str,
        extensions: &[&str],
        thread_name: &str,
    ) -> std::io::Result<mpsc::Receiver<Option<PathBuf>>> {
        let (sender, receiver) = mpsc::channel();
        let dialog = rfd::FileDialog::new()
            .add_filter(filter, extensions)
            .set_parent(window);
        std::thread::Builder::new()
            .name(format!("{thread_name}-file-dialog"))
            .spawn(move || {
                let _ = sender.send(dialog.pick_file());
            })?;
        Ok(receiver)
    }

    fn save_file_dialog(window: &Window) -> std::io::Result<mpsc::Receiver<Option<PathBuf>>> {
        let (sender, receiver) = mpsc::channel();
        let dialog = rfd::FileDialog::new()
            .add_filter("BoneSmashing scenes", &["bse-scene", "json"])
            .set_file_name("scene.bse-scene")
            .set_parent(window);
        std::thread::Builder::new()
            .name("scene-save-file-dialog".to_owned())
            .spawn(move || {
                let _ = sender.send(dialog.save_file());
            })?;
        Ok(receiver)
    }

    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
    ) -> Vec<wgpu::CommandBuffer> {
        if !self.visible {
            self.prepared = None;
            return Vec::new();
        }
        let Some(prepared) = self.prepared.take() else {
            return Vec::new();
        };
        for (id, delta) in &prepared.textures_delta.set {
            self.renderer.update_texture(device, queue, *id, delta);
        }
        let user_commands = self.renderer.update_buffers(
            device,
            queue,
            encoder,
            &prepared.paint_jobs,
            &prepared.screen,
        );
        {
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("debug UI overlay"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            self.renderer.render(
                &mut pass.forget_lifetime(),
                &prepared.paint_jobs,
                &prepared.screen,
            );
        }
        for id in &prepared.textures_delta.free {
            self.renderer.free_texture(id);
        }
        user_commands
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{MaterialId, MeshId};
    use crate::scene::{ModelAnimationClip, ModelAnimationPlayback, RenderObject};

    fn test_render_state() -> RenderSnapshot {
        RenderSnapshot {
            settings: RendererSettings::default(),
            materials: vec![MaterialParams::default()],
        }
    }

    #[test]
    fn undo_redo_restores_local_light_edits() {
        let mut world = World::new();
        world
            .add_local_light(LocalLight::point("Key", [0.0, 1.0, 0.0]))
            .unwrap();
        let mut history = UndoHistory::default();
        history.record(&world, None, &test_render_state());

        world.local_light_mut(0).unwrap().intensity = 24.0;
        let mut selection = None;
        let mut render_state = test_render_state();
        assert!(history.undo(&mut world, &mut selection, &mut render_state));
        assert_eq!(world.local_lights()[0].intensity, 12.0);
        assert!(history.redo(&mut world, &mut selection, &mut render_state));
        assert_eq!(world.local_lights()[0].intensity, 24.0);
    }

    #[test]
    fn pending_local_light_edits_survive_transform_undo_and_can_be_redone() {
        let mut world = World::new();
        let object_id = world.add_object(RenderObject::new(
            Transform::default(),
            MESH_CUBE,
            MATERIAL_DEFAULT,
        ));
        world
            .add_local_light(LocalLight::point("Key", [0.0, 1.0, 0.0]))
            .unwrap();
        let mut pending_lights = world.local_lights().to_vec();
        pending_lights[0].intensity = 24.0;
        let mut history = UndoHistory::default();
        let selection = Some(SceneSelection::Object(object_id));
        let render_state = test_render_state();
        history.record_local_light(
            &world,
            Some(SceneSelection::Light(0)),
            0,
            false,
            &render_state,
        );
        history.record_transform_with_local_lights(
            &world,
            selection,
            SceneSelection::Object(object_id),
            false,
            &render_state,
            Some(&pending_lights),
        );
        world.get_object_mut(object_id).unwrap().transform.position = Vec3::X;

        let mut selected = selection;
        let mut render_state = test_render_state();
        assert!(history.undo_with_local_lights(
            &mut world,
            &mut selected,
            &mut render_state,
            Some(&pending_lights),
        ));
        assert_eq!(
            world.get_object(object_id).unwrap().transform.position,
            Vec3::ZERO
        );
        assert_eq!(world.local_lights()[0].intensity, 24.0);
        assert!(history.undo(&mut world, &mut selected, &mut render_state));
        assert_eq!(world.local_lights()[0].intensity, 12.0);
        assert!(history.redo(&mut world, &mut selected, &mut render_state));
        assert_eq!(world.local_lights()[0].intensity, 24.0);
    }

    #[test]
    fn local_light_drag_is_one_undoable_change() {
        let mut world = World::new();
        world
            .add_local_light(LocalLight::point("Key", [0.0, 1.0, 0.0]))
            .unwrap();
        let mut history = UndoHistory::default();
        let render_state = test_render_state();
        let selection = Some(SceneSelection::Light(0));

        history.record_local_light(&world, selection, 0, true, &render_state);
        world.local_light_mut(0).unwrap().position[0] = 1.0;
        history.record_local_light(&world, selection, 0, true, &render_state);
        world.local_light_mut(0).unwrap().position[0] = 2.0;

        let mut selected = selection;
        let mut render_state = test_render_state();
        assert!(history.undo(&mut world, &mut selected, &mut render_state));
        assert_eq!(world.local_lights()[0].position, [0.0, 1.0, 0.0]);
        assert!(history.redo(&mut world, &mut selected, &mut render_state));
        assert_eq!(world.local_lights()[0].position, [2.0, 1.0, 0.0]);
    }

    #[test]
    fn local_light_gizmo_drag_adds_only_one_undo_step() {
        let mut world = World::new();
        world
            .add_local_light(LocalLight::point("Key", [0.0, 1.0, 0.0]))
            .unwrap();
        let mut history = UndoHistory::default();
        let render_state = test_render_state();
        let selection = Some(SceneSelection::Light(0));
        history.record_gizmo_start(&world, selection, &render_state);

        world.local_light_mut(0).unwrap().position[0] = 1.0;
        history.record_local_light(&world, selection, 0, true, &render_state);
        world.local_light_mut(0).unwrap().position[0] = 2.0;
        history.record_local_light(&world, selection, 0, true, &render_state);

        let mut selected = selection;
        let mut render_state = test_render_state();
        assert!(history.undo(&mut world, &mut selected, &mut render_state));
        assert_eq!(world.local_lights()[0].position, [0.0, 1.0, 0.0]);
        assert!(!history.can_undo());
        assert!(history.redo(&mut world, &mut selected, &mut render_state));
        assert_eq!(world.local_lights()[0].position, [2.0, 1.0, 0.0]);
    }

    #[test]
    fn gizmo_light_drag_updates_draft_without_mutating_world() {
        let mut world = World::new();
        world
            .add_local_light(LocalLight::point("Key", [0.0, 1.0, 0.0]))
            .unwrap();
        let before = world.local_lights()[0].clone();
        let mut draft = world.local_lights().to_vec();

        assert!(drag_local_light(
            &world,
            &mut draft,
            0,
            GizmoMode::Move,
            0,
            1.5
        ));
        assert_eq!(draft[0].position, [1.5, 1.0, 0.0]);
        assert_eq!(world.local_lights()[0], before);
    }

    #[test]
    fn gizmo_axis_increments_accumulate_across_frames() {
        let direction = egui::vec2(0.0, -1.0);
        let mut previous = egui::pos2(100.0, 100.0);
        let mut total = 0.0;

        for pointer in [
            egui::pos2(100.0, 90.0),
            egui::pos2(100.0, 80.0),
            egui::pos2(100.0, 70.0),
        ] {
            total += gizmo_axis_increment(previous, pointer, direction, 0.5);
            previous = pointer;
        }

        assert!((total - 15.0).abs() < 1e-5);
    }

    #[test]
    fn multi_selection_rotation_orbits_objects_around_shared_pivot() {
        let mut world = World::new();
        let first = world.add_object(RenderObject::new(
            Transform::from_translation(Vec3::NEG_X),
            MeshId(1),
            MaterialId(0),
        ));
        let second = world.add_object(RenderObject::new(
            Transform::from_translation(Vec3::X),
            MeshId(1),
            MaterialId(0),
        ));
        let rotation = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);

        let first_transform = rotate_object_transform_around_pivot(
            &world,
            first,
            world.get_object(first).unwrap().transform,
            Vec3::ZERO,
            rotation,
        )
        .unwrap();
        let second_transform = rotate_object_transform_around_pivot(
            &world,
            second,
            world.get_object(second).unwrap().transform,
            Vec3::ZERO,
            rotation,
        )
        .unwrap();

        assert!(first_transform.position.abs_diff_eq(Vec3::NEG_Y, 1e-5));
        assert!(second_transform.position.abs_diff_eq(Vec3::Y, 1e-5));
        assert!(first_transform.rotation.abs_diff_eq(rotation, 1e-5));
        assert!(second_transform.rotation.abs_diff_eq(rotation, 1e-5));
    }

    #[test]
    fn multi_selection_rotation_respects_combined_model_parent_transform() {
        let mut world = World::new();
        let owner = world.add_model_group(
            "Assembly",
            PathBuf::from("assembly.glb"),
            Transform::default(),
        );
        let parent = world.add_empty_node(
            "Parts",
            Transform::new(
                Vec3::new(3.0, 1.0, 0.0),
                Quat::from_rotation_z(0.35),
                Vec3::ONE,
            ),
        );
        world.set_model_group_parent(parent, Some(owner)).unwrap();
        let first = world
            .add_group_object(
                owner,
                RenderObject::new(
                    Transform::from_translation(Vec3::NEG_X),
                    MeshId(1),
                    MaterialId(0),
                ),
            )
            .unwrap();
        let second = world
            .add_group_object(
                owner,
                RenderObject::new(
                    Transform::from_translation(Vec3::X),
                    MeshId(1),
                    MaterialId(0),
                ),
            )
            .unwrap();
        world.set_object_parent_node(first, Some(parent)).unwrap();
        world.set_object_parent_node(second, Some(parent)).unwrap();

        let pivot = world
            .model_group_world_matrix(parent)
            .transform_point3(Vec3::ZERO);
        let rotation = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        for object_id in [first, second] {
            let initial = world.get_object(object_id).unwrap().transform;
            let initial_world = world
                .group_model_matrix_for_id(object_id)
                .unwrap()
                .transform_point3(Vec3::ZERO);
            let rotated =
                rotate_object_transform_around_pivot(&world, object_id, initial, pivot, rotation)
                    .unwrap();
            let rotated_world = world
                .model_group_world_matrix(parent)
                .transform_point3(rotated.position);
            let expected_world = pivot + rotation * (initial_world - pivot);

            assert!(rotated_world.abs_diff_eq(expected_world, 1e-5));
        }
    }

    #[test]
    fn rotation_drag_uses_linear_pointer_motion() {
        let start = egui::pos2(100.0, 100.0);
        let end = egui::pos2(150.0, 100.0);
        let angle = gizmo_axis_increment(start, end, egui::vec2(1.0, 0.0), 0.01);

        assert!((angle - 0.5).abs() < 1e-5);
    }

    #[test]
    fn world_space_gizmo_move_respects_mirrored_parent_transforms() {
        let mut world = World::new();
        let parent = world.add_empty_node(
            "Mirrored parent",
            Transform::new(Vec3::ZERO, Quat::IDENTITY, Vec3::new(-1.0, 1.0, 1.0)),
        );
        let child = world.add_empty_node("Child", Transform::default());
        world.set_model_group_parent(child, Some(parent)).unwrap();

        let parent_matrix =
            selected_parent_world_matrix(&world, Some(SceneSelection::Model(child)));
        let local_delta = parent_matrix.inverse().transform_vector3(Vec3::X);
        world.model_group_mut(child).unwrap().transform.position += local_delta;

        let world_position = world
            .model_group_world_matrix(child)
            .transform_point3(Vec3::ZERO);
        assert!(world_position.abs_diff_eq(Vec3::X, 1e-5));
    }

    #[test]
    fn rotation_ring_orientation_matches_its_axis() {
        for axis in 0..3 {
            let (u, v) = rotation_ring_basis(axis);
            assert!(u.cross(v).dot(axis_vector(axis)) > 0.999);
        }
    }

    #[test]
    fn multi_selection_pivot_is_the_average_object_world_position() {
        let mut world = World::new();
        let first = world.add_object(RenderObject::new(
            Transform::from_translation(Vec3::new(-2.0, 0.0, 0.0)),
            MeshId(1),
            MaterialId(0),
        ));
        let second = world.add_object(RenderObject::new(
            Transform::from_translation(Vec3::new(2.0, 0.0, 0.0)),
            MeshId(1),
            MaterialId(0),
        ));

        assert_eq!(
            multi_selection_world_position(&world, &[first, second]),
            Some(Vec3::ZERO)
        );
    }

    #[test]
    fn multiple_transform_edit_moves_all_selected_objects() {
        let mut world = World::new();
        let first = world.add_object(RenderObject::new(
            Transform::from_translation(Vec3::ZERO),
            MeshId(1),
            MaterialId(0),
        ));
        let second = world.add_object(RenderObject::new(
            Transform::from_translation(Vec3::X),
            MeshId(1),
            MaterialId(0),
        ));
        let edit = SceneEdit::SetMultipleTransforms(vec![
            (first, Transform::from_translation(Vec3::new(0.0, 1.0, 0.0))),
            (
                second,
                Transform::from_translation(Vec3::new(1.0, 1.0, 0.0)),
            ),
        ]);

        assert!(edit.apply(&mut world).unwrap());
        assert_eq!(world.get_object(first).unwrap().transform.position, Vec3::Y);
        assert_eq!(
            world.get_object(second).unwrap().transform.position,
            Vec3::new(1.0, 1.0, 0.0)
        );
    }

    #[test]
    fn marquee_selects_objects_whose_centers_are_inside_the_rect() {
        let camera = Camera {
            eye: Vec3::new(0.0, 2.0, 6.0),
            yaw: -90.0_f32.to_radians(),
            pitch: -15.0_f32.to_radians(),
            up: Vec3::Y,
            aspect: 16.0 / 9.0,
        };
        let mut world = World::new();
        for x in [-2.0_f32, 0.0, 2.0] {
            world.add_object(RenderObject::new(
                Transform::from_translation(Vec3::new(x, 0.0, 0.0)),
                MeshId(1),
                MaterialId(0),
            ));
        }
        let screen_rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 720.0));
        let projection = camera.build_view_projection_matrix();
        let left = project_to_screen(Vec3::new(-2.0, 0.0, 0.0), projection, screen_rect).unwrap();
        let right = project_to_screen(Vec3::new(2.0, 0.0, 0.0), projection, screen_rect).unwrap();
        let rect = egui::Rect::from_two_pos(
            egui::pos2((left.x - 20.0).min(right.x - 20.0), left.y - 100.0),
            egui::pos2((left.x + 20.0).max(right.x + 20.0), right.y + 100.0),
        );

        let selected = marquee_scene_objects(rect, screen_rect, &camera, &world);
        assert_eq!(selected.len(), 3);
    }

    #[test]
    fn viewport_picking_prefers_the_object_under_the_pointer_to_the_floor() {
        let camera = Camera {
            eye: Vec3::new(0.0, 2.0, 6.0),
            yaw: -90.0_f32.to_radians(),
            pitch: -15.0_f32.to_radians(),
            up: Vec3::Y,
            aspect: 16.0 / 9.0,
        };
        let mut world = World::new();
        world.add_object(RenderObject::new(
            Transform::from_translation(Vec3::new(0.0, -1.0, 0.0)),
            MeshId(0),
            MaterialId(0),
        ));
        world.add_object(RenderObject::new(
            Transform::new(
                Vec3::new(0.0, -0.32, 0.0),
                Quat::IDENTITY,
                Vec3::splat(0.68),
            ),
            MeshId(1),
            MaterialId(0),
        ));

        let screen_rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 720.0));
        let sphere_center = project_to_screen(
            Vec3::new(0.0, -0.32, 0.0),
            camera.build_view_projection_matrix(),
            screen_rect,
        )
        .unwrap();

        let sphere_id = world.object_id_at(1).unwrap();
        assert!(matches!(
            pick_scene_object(sphere_center, screen_rect, &camera, &world),
            Some(SceneSelection::Part(id)) if id == sphere_id
        ));
    }

    #[test]
    fn light_icon_can_be_picked_over_a_scene_object() {
        let camera = Camera {
            eye: Vec3::new(0.0, 2.0, 6.0),
            yaw: -90.0_f32.to_radians(),
            pitch: -15.0_f32.to_radians(),
            up: Vec3::Y,
            aspect: 16.0 / 9.0,
        };
        let mut world = World::new();
        world.add_object(RenderObject::new(
            Transform::default(),
            MeshId(0),
            MaterialId(0),
        ));
        world
            .add_local_light(LocalLight::point("Key", [0.0, 0.0, 0.0]))
            .unwrap();
        let screen_rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 720.0));
        let center = project_to_screen(
            Vec3::ZERO,
            camera.build_view_projection_matrix(),
            screen_rect,
        )
        .unwrap();

        assert!(pick_scene_object(center, screen_rect, &camera, &world).is_some());
        assert_eq!(
            pick_local_light_icon(center, screen_rect, screen_rect, &camera, &world),
            Some(0)
        );
    }

    #[test]
    fn viewport_projection_rejects_points_behind_the_camera() {
        let camera = Camera {
            eye: Vec3::new(0.0, 2.0, 6.0),
            yaw: -90.0_f32.to_radians(),
            pitch: -15.0_f32.to_radians(),
            up: Vec3::Y,
            aspect: 16.0 / 9.0,
        };
        let point_behind_camera = camera.eye + Vec3::Z;
        let screen_rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 720.0));

        assert!(
            project_to_screen(
                point_behind_camera,
                camera.build_view_projection_matrix(),
                screen_rect
            )
            .is_none()
        );
    }

    #[test]
    fn undo_redo_restores_objects_without_reusing_ids() {
        let mut world = World::new();
        world.add_object(RenderObject::new(
            Transform::default(),
            MeshId(0),
            MaterialId(0),
        ));
        let mut history = UndoHistory::default();
        let mut render_state = test_render_state();
        history.record(&world, None, &render_state);

        let group =
            world.add_model_group("Model", PathBuf::from("model.glb"), Transform::default());
        let added = world
            .add_group_object(
                group,
                RenderObject::new(Transform::default(), MeshId(1), MaterialId(0)),
            )
            .unwrap();
        let mut selection = Some(SceneSelection::Part(added));

        assert!(history.undo(&mut world, &mut selection, &mut render_state));
        assert!(world.get_object(added).is_none());
        assert!(world.model_group(group).is_none());
        assert_eq!(world.objects().len(), 1);
        assert!(selection.is_none());

        assert!(history.redo(&mut world, &mut selection, &mut render_state));
        assert!(world.get_object(added).is_some());
        assert!(world.model_group(group).is_some());
        assert!(selection == Some(SceneSelection::Part(added)));

        assert!(history.undo(&mut world, &mut selection, &mut render_state));
        let branched_group = world.add_model_group(
            "Branched",
            PathBuf::from("branched.glb"),
            Transform::default(),
        );
        let branched = world.add_object(RenderObject::new(
            Transform::default(),
            MeshId(2),
            MaterialId(0),
        ));
        assert_ne!(branched, added);
        assert_ne!(branched_group, group);
    }

    #[test]
    fn pending_scene_edits_are_included_in_undo_redo_snapshots() {
        let mut world = World::new();
        let object_id = world.add_object(
            RenderObject::new(Transform::default(), MESH_CUBE, MATERIAL_DEFAULT)
                .with_name("Before"),
        );
        let mut history = UndoHistory::default();
        let selection = Some(SceneSelection::Object(object_id));
        let render_state = test_render_state();
        history.record(&world, selection, &render_state);

        let pending_edit =
            SceneEdit::SetName(SceneSelection::Object(object_id), "After".to_owned());
        let mut undo_world =
            world_with_pending_edits(&world, &[pending_edit], None, None, None).unwrap();
        let mut selected = selection;
        let mut render_state = render_state.clone();
        assert!(history.undo(&mut undo_world, &mut selected, &mut render_state));
        assert_eq!(undo_world.get_object(object_id).unwrap().name, "Before");
        assert!(history.redo(&mut undo_world, &mut selected, &mut render_state));
        assert_eq!(undo_world.get_object(object_id).unwrap().name, "After");
    }

    #[test]
    fn undo_redo_restores_transform_changes() {
        let mut world = World::new();
        let id = world.add_object(RenderObject::new(
            Transform::default(),
            MeshId(0),
            MaterialId(0),
        ));
        let mut history = UndoHistory::default();
        let mut render_state = test_render_state();
        history.record_transform(
            &world,
            Some(SceneSelection::Object(id)),
            SceneSelection::Object(id),
            false,
            &render_state,
        );
        world.get_object_mut(id).unwrap().transform.position = Vec3::X;
        let mut selection = Some(SceneSelection::Object(id));

        assert!(history.undo(&mut world, &mut selection, &mut render_state));
        assert_eq!(world.get_object(id).unwrap().transform.position, Vec3::ZERO);
        assert!(history.redo(&mut world, &mut selection, &mut render_state));
        assert_eq!(world.get_object(id).unwrap().transform.position, Vec3::X);
    }

    #[test]
    fn recording_after_undo_clears_the_redo_branch() {
        let mut world = World::new();
        world.add_object(RenderObject::new(
            Transform::default(),
            MeshId(0),
            MaterialId(0),
        ));
        let mut history = UndoHistory::default();
        let mut render_state = test_render_state();
        history.record(&world, None, &render_state);
        world.add_object(RenderObject::new(
            Transform::default(),
            MeshId(1),
            MaterialId(0),
        ));
        let mut selection = None;

        assert!(history.undo(&mut world, &mut selection, &mut render_state));
        assert!(history.can_redo());
        history.record(&world, selection, &render_state);
        assert!(!history.can_redo());
    }

    #[test]
    fn undo_redo_restores_model_group_parent_changes() {
        let mut world = World::new();
        let parent = world.add_empty_node(
            "Parent",
            Transform::from_translation(Vec3::new(1.0, 0.0, 0.0)),
        );
        let child = world.add_empty_node("Child", Transform::from_translation(Vec3::Y));
        let selection = Some(SceneSelection::Model(child));
        let mut history = UndoHistory::default();
        let mut render_state = test_render_state();
        history.record(&world, selection, &render_state);
        world
            .reparent_model_group_preserving_world(child, Some(parent))
            .unwrap();
        let parented_transform = world.model_group(child).unwrap().transform;
        let mut selection = selection;

        assert!(history.undo(&mut world, &mut selection, &mut render_state));
        assert_eq!(world.model_group_parent(child), None);
        assert_eq!(
            world.model_group(child).unwrap().transform.position,
            Vec3::Y
        );
        assert!(history.redo(&mut world, &mut selection, &mut render_state));
        assert_eq!(world.model_group_parent(child), Some(parent));
        assert_eq!(
            world.model_group(child).unwrap().transform.position,
            parented_transform.position
        );
    }

    #[test]
    fn undo_redo_restores_render_settings_and_material_parameters() {
        let mut world = World::new();
        let mut history = UndoHistory::default();
        let mut render_state = test_render_state();
        history.record(&world, None, &render_state);

        render_state.settings.exposure_ev = 2.0;
        render_state.materials[0].metallic = 0.9;
        let mut selection = None;

        assert!(history.undo(&mut world, &mut selection, &mut render_state));
        assert_eq!(render_state.settings, RendererSettings::default());
        assert_eq!(render_state.materials[0].metallic, 0.0);

        assert!(history.redo(&mut world, &mut selection, &mut render_state));
        assert_eq!(render_state.settings.exposure_ev, 2.0);
        assert_eq!(render_state.materials[0].metallic, 0.9);
    }

    #[test]
    fn undo_redo_restores_renamed_objects() {
        let mut world = World::new();
        let id = world.add_object(
            RenderObject::new(Transform::default(), MeshId(0), MaterialId(0)).with_name("Cube"),
        );
        let mut history = UndoHistory::default();
        let render_state = test_render_state();
        history.record(&world, Some(SceneSelection::Object(id)), &render_state);
        world.get_object_mut(id).unwrap().name = "Named cube".to_owned();
        let mut selection = Some(SceneSelection::Object(id));
        let mut render_state = render_state;

        assert!(history.undo(&mut world, &mut selection, &mut render_state));
        assert_eq!(world.get_object(id).unwrap().name, "Cube");
        assert!(history.redo(&mut world, &mut selection, &mut render_state));
        assert_eq!(world.get_object(id).unwrap().name, "Named cube");
    }

    #[test]
    fn undo_redo_restores_animation_playback_settings() {
        let mut world = World::new();
        let group =
            world.add_model_group("Animated", PathBuf::from("model.glb"), Transform::default());
        let group_data = world.model_group_mut(group).unwrap();
        group_data.animation_clips = vec![
            ModelAnimationClip {
                name: "Idle".to_owned(),
                duration: 1.0,
            },
            ModelAnimationClip {
                name: "Walk".to_owned(),
                duration: 2.0,
            },
        ];
        group_data.animation = Some(ModelAnimationPlayback::default());

        let mut history = UndoHistory::default();
        let mut render_state = test_render_state();
        let selection = Some(SceneSelection::Model(group));
        history.record(&world, selection, &render_state);
        world.model_group_mut(group).unwrap().animation = Some(ModelAnimationPlayback {
            clip_index: 1,
            speed: 1.5,
            looping: false,
            playing: true,
            crossfade_duration: 0.8,
            ..ModelAnimationPlayback::default()
        });
        let mut selection = selection;

        assert!(history.undo(&mut world, &mut selection, &mut render_state));
        assert_eq!(
            world.model_group(group).unwrap().animation,
            Some(ModelAnimationPlayback::default())
        );
        assert!(history.redo(&mut world, &mut selection, &mut render_state));
        let playback = world.model_group(group).unwrap().animation.unwrap();
        assert_eq!(playback.clip_index, 1);
        assert_eq!(playback.speed, 1.5);
        assert!(!playback.looping);
        assert!(playback.playing);
        assert_eq!(playback.crossfade_duration, 0.8);
    }

    #[test]
    fn profile_summary_uses_median_and_p95_and_ignores_non_finite_samples() {
        let summary = summarize_profile_metric([1.0, 2.0, 3.0, 100.0, f32::NAN].into_iter());

        assert_eq!(summary.sample_count, 4);
        assert_eq!(summary.median, Some(2.5));
        assert_eq!(summary.p95, Some(100.0));
    }
}
