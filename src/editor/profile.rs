use crate::camera::Camera;
use crate::renderer::state::{RenderTimings, RendererProfileSnapshot};
use crate::scene::World;
use serde::Serialize;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub(crate) const PROFILE_WARMUP: Duration = Duration::from_secs(2);
pub(crate) const PROFILE_DURATION: Duration = Duration::from_secs(10);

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
pub(super) struct ProfileSample {
    elapsed_ms: f32,
    fps: f32,
    cpu_frame_ms: f32,
    cpu_ui_ms: f32,
    cpu_world_update_ms: f32,
    pub(super) cpu_animation_ms: f32,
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
pub(super) struct ProfileMetricSummary {
    pub(super) sample_count: usize,
    pub(super) median: Option<f32>,
    pub(super) p95: Option<f32>,
}

#[derive(Serialize)]
pub(super) struct ProfileSummary {
    cpu_frame_ms: ProfileMetricSummary,
    cpu_world_update_ms: ProfileMetricSummary,
    pub(super) cpu_animation_ms: ProfileMetricSummary,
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
pub(super) enum ProfileCapturePhase {
    Warmup,
    Recording,
}

pub(super) struct ProfileCapture {
    pub(super) phase: ProfileCapturePhase,
    phase_started_at: Instant,
    last_gpu_sample_id: u64,
    scene_path: String,
    gpu_adapter: String,
    camera: ProfileCamera,
    render: ProfileRenderSettings,
    scene: ProfileSceneSnapshot,
    pub(super) samples: Vec<ProfileSample>,
}

impl ProfileCapture {
    pub(super) fn new(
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

    pub(super) fn tick(&mut self, timings: RenderTimings, cpu_frame_ms: f32, fps: f32) -> bool {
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

    pub(super) fn progress_text(&self) -> String {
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

    pub(super) fn write_log(self) -> Result<String, String> {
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
    pub(super) fn from_samples(samples: &[ProfileSample]) -> Self {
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

pub(super) fn summarize_profile_metric(values: impl Iterator<Item = f32>) -> ProfileMetricSummary {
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
