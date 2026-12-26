use glam::{Quat, Vec3};
use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::keyboard::KeyCode;
use winit::window::Window;

use crate::asset::gltf::LoadedGltfModel;
use crate::camera::{Camera, CameraController};
use crate::config::{CAMERA_SENSITIVITY, CAMERA_SPEED};
use crate::core::{
    MATERIAL_CHROME, MATERIAL_DEFAULT, MATERIAL_GLASS, MATERIAL_GOLD, MATERIAL_RED_SHINY,
    MATERIAL_SILVER, MESH_CUBE, MESH_PLANE, MESH_SPHERE,
};
use crate::editor::{CameraControlMode, CameraLookButton, DebugUi};
use crate::engine::Engine;
use crate::input::Input;
use crate::math::Transform;
use crate::render_settings::RendererSettings;
use crate::renderer::state::Renderer;
use crate::scene::{
    AnimationKeyboardControl, ModelAnimationClip, ModelAnimationPlayback, ModelGroupId,
    ObjectComponent, RenderObject, SceneFile, World,
};

mod benchmark;
mod commands;
mod events;
mod frame;
mod gameplay_demo;
mod runtime;
mod scene_commands;
mod upload;

use gameplay_demo::GameplayDemo;
use runtime::{
    animation_controller_target_clip, create_gltf_node_groups, prepare_loaded_scene, restore_scene,
};
use scene_commands::{SceneCommandOutcome, apply_scene_command};
use upload::PendingUploads;

pub use benchmark::BenchmarkConfig;
use benchmark::build_object_benchmark_world;

fn adaptive_render_scale_step(current: f32, fps: f32) -> f32 {
    if fps < 55.0 {
        (current - 0.05).max(0.5)
    } else if fps > 65.0 {
        (current + 0.05).min(1.0)
    } else {
        current
    }
}

fn should_load_gameplay_scene(gameplay_demo_mode: bool, engine: &Engine) -> bool {
    gameplay_demo_mode
        || (engine.has_frame_simulation()
            && engine.simulation_mode() != crate::engine::SimulationMode::Editing)
}

fn should_load_sample_assets(
    sample_assets_mode: bool,
    benchmark: Option<&BenchmarkConfig>,
    gameplay_demo_mode: bool,
) -> bool {
    sample_assets_mode && benchmark.is_none() && !gameplay_demo_mode
}

fn split_update_timings(total: Duration, animation: Duration) -> (f32, f32) {
    (
        total.saturating_sub(animation).as_secs_f32() * 1000.0,
        animation.as_secs_f32() * 1000.0,
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct KeyboardAnimationControllerState {
    group_id: ModelGroupId,
    active: bool,
}

pub struct App {
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    benchmark: Option<BenchmarkConfig>,
    gameplay_demo_mode: bool,
    sample_assets_mode: bool,
    startup_scene: Option<PathBuf>,
    pending_uploads: PendingUploads,
    play_mode_snapshot: Option<(World, Camera)>,
    pending_world_update_cpu_time: Duration,
    pending_animation_cpu_time: Duration,
    gameplay_environment_load_started: bool,
    benchmark_capture_started: bool,
    benchmark_run_index: u32,
    benchmark_finished: bool,
    input: Input,
    engine: Engine,
    camera_controller: CameraController,
    last_time: Instant,
    debug_ui: Option<DebugUi>,
    keyboard_animation_controller: Option<KeyboardAnimationControllerState>,
    fps_frames: u32,
    fps_elapsed: f32,
    adaptive_render_scale_elapsed: f32,
    displayed_fps: f32,
    displayed_cpu_frame_time: f32,
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

impl App {
    pub fn engine_mut(&mut self) -> &mut Engine {
        &mut self.engine
    }

    pub fn new() -> Self {
        Self {
            window: None,
            renderer: None,
            benchmark: None,
            gameplay_demo_mode: false,
            sample_assets_mode: false,
            startup_scene: None,
            pending_uploads: PendingUploads::default(),
            play_mode_snapshot: None,
            pending_world_update_cpu_time: Duration::ZERO,
            pending_animation_cpu_time: Duration::ZERO,
            gameplay_environment_load_started: false,
            benchmark_capture_started: false,
            benchmark_run_index: 0,
            benchmark_finished: false,
            input: Input::new(),
            camera_controller: CameraController::new(CAMERA_SPEED, CAMERA_SENSITIVITY),
            last_time: Instant::now(),
            engine: Engine::new(
                World::new(),
                Camera {
                    eye: Vec3::new(0.0, 2.0, 6.0),
                    yaw: -90.0_f32.to_radians(),
                    pitch: -15.0_f32.to_radians(),
                    up: Vec3::Y,
                    aspect: 1.0,
                },
            ),
            debug_ui: None,
            keyboard_animation_controller: None,
            fps_frames: 0,
            fps_elapsed: 0.0,
            adaptive_render_scale_elapsed: 0.0,
            displayed_fps: 0.0,
            displayed_cpu_frame_time: 0.0,
        }
    }

    pub fn with_benchmark(benchmark: BenchmarkConfig) -> Self {
        let mut app = Self::new();
        app.benchmark = Some(benchmark);
        app
    }

    pub fn with_gameplay_demo(mut self) -> Self {
        self.gameplay_demo_mode = true;
        self
    }

    pub fn with_sample_assets(mut self) -> Self {
        self.sample_assets_mode = true;
        self
    }

    pub fn with_scene(mut self, path: impl Into<PathBuf>) -> Self {
        self.startup_scene = Some(path.into());
        self
    }

    fn start_gameplay_demo(
        &mut self,
        world: World,
        file: SceneFile,
        animation_models: HashMap<PathBuf, LoadedGltfModel>,
    ) -> Result<(), String> {
        self.engine
            .apply_loaded_scene(world, &file, animation_models);
        let gameplay_demo = GameplayDemo::from_loaded_scene(self.engine.world_mut())?;
        self.engine.set_frame_simulation(Box::new(gameplay_demo));
        self.engine.world_mut().initialize_trigger_actions();
        self.engine.enter_play_mode();
        Ok(())
    }

    pub fn benchmark_completed(&self) -> bool {
        self.benchmark.is_none() || self.benchmark_finished
    }

    fn update_keyboard_animation_controller(
        controller: &mut Option<KeyboardAnimationControllerState>,
        input: &Input,
        world: &mut World,
        debug_ui: Option<&mut DebugUi>,
    ) -> bool {
        let group_id = debug_ui
            .as_deref()
            .and_then(|debug_ui| debug_ui.animation_controller_target(world));
        let Some(group_id) = group_id else {
            *controller = None;
            return false;
        };
        let Some(group) = world.model_group(group_id) else {
            *controller = None;
            return false;
        };
        let Some(playback) = group.animation else {
            *controller = None;
            return false;
        };
        let settings = playback.keyboard_control;
        if !settings.enabled
            || [
                settings.idle_clip_index,
                settings.walk_clip_index,
                settings.run_clip_index,
            ]
            .iter()
            .any(|clip_index| *clip_index >= group.animation_clips.len())
        {
            *controller = None;
            return false;
        }

        let controller_active =
            controller.is_some_and(|state| state.group_id == group_id && state.active);
        let walk_pressed = input.is_key_pressed(KeyCode::KeyW);
        let run_pressed =
            input.is_key_pressed(KeyCode::ShiftLeft) || input.is_key_pressed(KeyCode::ShiftRight);
        let movement_key_pressed = walk_pressed || run_pressed;
        let target_clip = animation_controller_target_clip(
            settings,
            walk_pressed,
            run_pressed,
            controller_active,
        );
        let Some(target_clip) = target_clip else {
            *controller = Some(KeyboardAnimationControllerState {
                group_id,
                active: false,
            });
            return false;
        };

        let mut active = controller_active || movement_key_pressed;
        let mut scene_changed = false;
        if let Some(group) = world.model_group_mut(group_id)
            && let Some(playback) = group.animation.as_mut()
        {
            if movement_key_pressed && !playback.playing {
                playback.playing = true;
                scene_changed = true;
            }
            scene_changed |= playback.switch_to_clip(target_clip);
            if !movement_key_pressed
                && target_clip == settings.idle_clip_index
                && playback.clip_index == settings.idle_clip_index
                && playback.transition.is_none()
            {
                active = false;
            }
        } else {
            active = false;
        }
        if scene_changed && let Some(debug_ui) = debug_ui {
            debug_ui.mark_scene_dirty();
        }
        *controller = Some(KeyboardAnimationControllerState { group_id, active });
        active
    }
}

#[cfg(test)]
mod tests;
