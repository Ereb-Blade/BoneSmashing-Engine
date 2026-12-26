use glam::{Quat, Vec3};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::{
    application::ApplicationHandler,
    dpi::PhysicalSize,
    event::{DeviceEvent, DeviceId, ElementState, WindowEvent},
    event_loop::ActiveEventLoop,
    keyboard::{KeyCode, PhysicalKey},
    window::{CursorGrabMode, Fullscreen, Window, WindowId},
};

use crate::asset::gltf::LoadedGltfModel;
use crate::camera::{Camera, CameraController};
use crate::config::{CAMERA_SENSITIVITY, CAMERA_SPEED};
use crate::core::{
    MATERIAL_CHROME, MATERIAL_DEFAULT, MATERIAL_GLASS, MATERIAL_GOLD, MATERIAL_RED_SHINY,
    MATERIAL_SILVER, MESH_CUBE, MESH_PLANE, MESH_SPHERE,
};
use crate::editor::{
    CameraControlMode, CameraLookButton, DebugUi, SceneCommand, SceneEdit, SceneSelection,
};
use crate::engine::Engine;
use crate::input::Input;
use crate::math::Transform;
use crate::render_settings::RendererSettings;
use crate::renderer::state::Renderer;
use crate::scene::{
    AnimationKeyboardControl, ModelAnimationClip, ModelAnimationPlayback, ModelGroupId,
    ObjectComponent, ObjectId, RenderObject, SceneFile, World,
};

mod benchmark;
mod commands;
mod frame;
mod gameplay_demo;
mod runtime;
mod upload;

use gameplay_demo::GameplayDemo;
use runtime::{
    animation_controller_target_clip, create_gltf_node_groups, prepare_loaded_scene, restore_scene,
};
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

enum SceneCommandOutcome {
    Applied(Option<SceneSelection>),
    AppliedPreservingSelection,
    AppliedPreservingSelectionWithoutUndo,
    AppliedRuntimeOnly,
    AppliedWithoutUndo,
    NoChange,
}

fn model_group_is_in_subtree(world: &World, root: ModelGroupId, group_id: ModelGroupId) -> bool {
    let mut current = Some(group_id);
    let mut remaining = world.model_group_ids().len();
    while let Some(id) = current {
        if id == root {
            return true;
        }
        if remaining == 0 {
            return false;
        }
        current = world.model_group_parent(id);
        remaining -= 1;
    }
    false
}

fn object_is_in_model_group_subtree(
    world: &World,
    object: &RenderObject,
    root: ModelGroupId,
) -> bool {
    object
        .model_group()
        .is_some_and(|group_id| model_group_is_in_subtree(world, root, group_id))
        || object
            .parent_node()
            .is_some_and(|group_id| model_group_is_in_subtree(world, root, group_id))
}

fn model_group_subtree_object_ids(world: &World, root: ModelGroupId) -> Vec<ObjectId> {
    world
        .objects()
        .iter()
        .enumerate()
        .filter(|(_, object)| object_is_in_model_group_subtree(world, object, root))
        .filter_map(|(index, _)| world.object_id_at(index))
        .collect()
}

fn delete_scene_items(
    world: &mut World,
    selections: &[SceneSelection],
    promote_complete_model_selections: bool,
) -> bool {
    let mut selected_objects = Vec::new();
    let mut model_groups = Vec::new();
    let mut local_lights = Vec::new();
    for selection in selections {
        match selection {
            SceneSelection::Model(id) => {
                if world.model_group(*id).is_none() {
                    return false;
                }
                model_groups.push(*id);
            }
            SceneSelection::Part(id) | SceneSelection::Object(id) => {
                if world.get_object(*id).is_none() {
                    return false;
                }
                selected_objects.push(*id);
            }
            SceneSelection::Light(index) => {
                if world.local_lights().get(*index).is_none() {
                    return false;
                }
                local_lights.push(*index);
            }
        }
    }

    let selected_object_set: HashSet<_> = selected_objects.iter().copied().collect();
    if promote_complete_model_selections {
        for &object_id in &selected_objects {
            let Some(model_group) = world
                .get_object(object_id)
                .and_then(RenderObject::model_group)
            else {
                continue;
            };
            if model_groups.contains(&model_group) {
                continue;
            }
            let group_objects = model_group_subtree_object_ids(world, model_group);
            if !group_objects.is_empty()
                && group_objects
                    .iter()
                    .all(|id| selected_object_set.contains(id))
            {
                model_groups.push(model_group);
            }
        }
    }
    model_groups.sort_unstable_by_key(|id| id.0);
    model_groups.dedup();
    let model_groups: Vec<_> = model_groups
        .iter()
        .copied()
        .filter(|&group_id| {
            !model_groups.iter().copied().any(|candidate| {
                candidate != group_id && model_group_is_in_subtree(world, candidate, group_id)
            })
        })
        .collect();
    local_lights.sort_unstable();
    local_lights.dedup();
    let selected_objects: Vec<_> = selected_objects
        .into_iter()
        .filter(|&object_id| {
            world.get_object(object_id).is_some_and(|object| {
                !model_groups
                    .iter()
                    .any(|&group_id| object_is_in_model_group_subtree(world, object, group_id))
            })
        })
        .collect();

    let mut deleted = false;
    for index in local_lights.into_iter().rev() {
        deleted |= world.remove_local_light(index).is_some();
    }
    for group_id in model_groups {
        deleted |= world.remove_model_group(group_id).is_some();
    }
    for object_id in selected_objects {
        deleted |= world.remove_object(object_id).is_some();
    }
    deleted
}

fn apply_scene_command(
    world: &mut World,
    command: SceneCommand,
) -> Result<SceneCommandOutcome, String> {
    match command {
        SceneCommand::AddObject(object) => Ok(SceneCommandOutcome::Applied(Some(
            SceneSelection::Object(world.add_object(object)),
        ))),
        SceneCommand::AddEmptyNode { name, transform } => Ok(SceneCommandOutcome::Applied(Some(
            SceneSelection::Model(world.add_empty_node(&name, transform)),
        ))),
        SceneCommand::SetLocalLights(lights) => {
            world.set_local_lights(lights);
            Ok(SceneCommandOutcome::AppliedWithoutUndo)
        }
        SceneCommand::Edit(edits) => {
            if edits
                .iter()
                .any(|edit| matches!(edit, SceneEdit::ReparentModelGroup(..)))
            {
                let mut candidate = world.clone();
                let mut changed = false;
                for edit in edits {
                    changed |= edit.apply(&mut candidate)?;
                }
                if changed {
                    *world = candidate;
                    Ok(SceneCommandOutcome::AppliedPreservingSelection)
                } else {
                    Ok(SceneCommandOutcome::NoChange)
                }
            } else {
                for edit in &edits {
                    edit.validate(world)?;
                }
                let mut changed = false;
                for edit in edits {
                    changed |= edit.apply_after_validation(world)?;
                }
                if changed {
                    Ok(SceneCommandOutcome::AppliedPreservingSelection)
                } else {
                    Ok(SceneCommandOutcome::NoChange)
                }
            }
        }
        SceneCommand::SetTransform(selection, transform) => {
            if SceneEdit::SetTransform(selection, transform).apply(world)? {
                Ok(SceneCommandOutcome::AppliedPreservingSelectionWithoutUndo)
            } else {
                Ok(SceneCommandOutcome::NoChange)
            }
        }
        SceneCommand::SetAnimationTime(group_id, time) => {
            let playback = world
                .model_group_mut(group_id)
                .ok_or("Model group no longer exists")?
                .animation
                .as_mut()
                .ok_or("Model group has no animation playback")?;
            if playback.time == time {
                Ok(SceneCommandOutcome::NoChange)
            } else {
                playback.time = time;
                Ok(SceneCommandOutcome::AppliedRuntimeOnly)
            }
        }
        SceneCommand::RestoreWorld(snapshot) => {
            *world = *snapshot;
            Ok(SceneCommandOutcome::AppliedWithoutUndo)
        }
        SceneCommand::DuplicateSceneItem(selection) => {
            let duplicate = match selection {
                SceneSelection::Model(id) => {
                    world.duplicate_model_group(id).map(SceneSelection::Model)
                }
                SceneSelection::Part(id) => world.duplicate_object(id).map(SceneSelection::Part),
                SceneSelection::Object(id) => {
                    world.duplicate_object(id).map(SceneSelection::Object)
                }
                SceneSelection::Light(index) => world
                    .duplicate_local_light(index)
                    .map(SceneSelection::Light),
            };
            Ok(
                duplicate.map_or(SceneCommandOutcome::NoChange, |selection| {
                    SceneCommandOutcome::Applied(Some(selection))
                }),
            )
        }
        SceneCommand::DeleteSceneItem(selection) => {
            let deleted = delete_scene_items(world, &[selection], false);
            Ok(if deleted {
                SceneCommandOutcome::Applied(None)
            } else {
                SceneCommandOutcome::NoChange
            })
        }
        SceneCommand::DeleteSceneItems(selections) => {
            let deleted = delete_scene_items(world, &selections, true);
            Ok(if deleted {
                SceneCommandOutcome::Applied(None)
            } else {
                SceneCommandOutcome::NoChange
            })
        }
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

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_none() {
            let mut window_attributes =
                Window::default_attributes().with_title("BoneSmashing Engine");
            if let Some(benchmark) = &self.benchmark {
                if benchmark.fullscreen {
                    window_attributes = window_attributes
                        .with_decorations(false)
                        .with_fullscreen(Some(Fullscreen::Borderless(None)));
                } else {
                    window_attributes = window_attributes
                        .with_inner_size(PhysicalSize::new(benchmark.width, benchmark.height));
                }
            }
            let window = match event_loop.create_window(window_attributes) {
                Ok(window) => Arc::new(window),
                Err(error) => {
                    eprintln!("Could not create application window: {error}");
                    event_loop.exit();
                    return;
                }
            };
            let size = window.inner_size();
            if size.width > 0 && size.height > 0 {
                self.engine.camera_mut().aspect = size.width as f32 / size.height as f32;
            }
            self.last_time = Instant::now();
            match pollster::block_on(Renderer::new(window.clone())) {
                Ok(renderer) => {
                    let mut debug_ui =
                        DebugUi::new(&window, &renderer.device, renderer.surface_format());
                    if self.benchmark.is_some() {
                        debug_ui.set_visible(false);
                    }
                    self.debug_ui = Some(debug_ui);
                    self.renderer = Some(renderer);
                    self.window = Some(window.clone());
                }
                Err(error) => {
                    eprintln!("Could not initialize renderer: {error}");
                    event_loop.exit();
                    return;
                }
            }

            if should_load_gameplay_scene(self.gameplay_demo_mode, &self.engine) {
                let scene_path = Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("assets")
                    .join("scenes")
                    .join("training_yard.bse-scene");
                let gameplay_scene = crate::scene::load_scene(&scene_path)
                    .and_then(prepare_loaded_scene)
                    .and_then(|loaded| {
                        let renderer = self
                            .renderer
                            .as_mut()
                            .ok_or_else(|| "Gameplay renderer is unavailable".to_owned())?;
                        restore_scene(renderer, loaded)
                    });
                match gameplay_scene {
                    Ok((world, file, animation_models)) => {
                        if let Err(error) = self.start_gameplay_demo(world, file, animation_models)
                        {
                            eprintln!("Could not initialize gameplay character: {error}");
                            event_loop.exit();
                            return;
                        }
                    }
                    Err(error) => {
                        eprintln!("Could not load gameplay scene: {error}");
                        event_loop.exit();
                        return;
                    }
                }
                self.debug_ui = None;
                window.set_title("BoneSmashing Engine - Gameplay Demo");
                eprintln!("Gameplay demo: WASD move, Shift run, Space jump, E spawn cube, G wave");
            } else if let Some(scene_path) = self.startup_scene.clone() {
                match self
                    .pending_uploads
                    .begin_startup_scene_load(scene_path.clone())
                {
                    Ok(()) => {
                        if let Some(debug_ui) = self.debug_ui.as_mut() {
                            debug_ui.set_scene_status(Ok(format!(
                                "Loading startup scene {} in background...",
                                scene_path.display()
                            )));
                        }
                        window.request_redraw();
                        return;
                    }
                    Err(error) => {
                        eprintln!(
                            "Could not start startup scene loading {}: {error}",
                            scene_path.display()
                        );
                        event_loop.exit();
                        return;
                    }
                }
            } else if let (Some(benchmark), Some(renderer), Some(debug_ui)) = (
                self.benchmark.clone(),
                self.renderer.as_mut(),
                self.debug_ui.as_mut(),
            ) && benchmark.object_count.is_none()
            {
                match crate::scene::load_scene(&benchmark.scene_path)
                    .and_then(prepare_loaded_scene)
                    .and_then(|loaded| restore_scene(renderer, loaded))
                {
                    Ok((world, file, animation_models)) => {
                        self.engine
                            .apply_loaded_scene(world, &file, animation_models);
                        self.keyboard_animation_controller = None;
                        if let Some(settings) = file.renderer_settings {
                            let mut settings: RendererSettings = settings.into();
                            if let Some(render_scale) = benchmark.render_scale {
                                settings.render_scale = render_scale;
                            }
                            if let Some(shadows_enabled) = benchmark.shadows_enabled {
                                settings.shadows_enabled = shadows_enabled;
                            }
                            if let Some(shadow_pcf_samples) = benchmark.shadow_pcf_samples {
                                settings.shadow_pcf_samples = shadow_pcf_samples;
                            }
                            if let Some(msaa_samples) = benchmark.msaa_samples {
                                settings.msaa_samples = msaa_samples;
                            }
                            renderer.set_settings(settings);
                            if let Some(requested) = benchmark.msaa_samples
                                && renderer.settings().msaa_samples != requested
                            {
                                eprintln!(
                                    "Requested benchmark MSAA {requested}x is unsupported; using {}x",
                                    renderer.settings().msaa_samples
                                );
                            }
                        } else if benchmark.render_scale.is_some()
                            || benchmark.shadows_enabled.is_some()
                            || benchmark.shadow_pcf_samples.is_some()
                            || benchmark.msaa_samples.is_some()
                        {
                            let mut settings = renderer.settings();
                            if let Some(render_scale) = benchmark.render_scale {
                                settings.render_scale = render_scale;
                            }
                            if let Some(shadows_enabled) = benchmark.shadows_enabled {
                                settings.shadows_enabled = shadows_enabled;
                            }
                            if let Some(shadow_pcf_samples) = benchmark.shadow_pcf_samples {
                                settings.shadow_pcf_samples = shadow_pcf_samples;
                            }
                            if let Some(msaa_samples) = benchmark.msaa_samples {
                                settings.msaa_samples = msaa_samples;
                            }
                            renderer.set_settings(settings);
                            if let Some(requested) = benchmark.msaa_samples
                                && renderer.settings().msaa_samples != requested
                            {
                                eprintln!(
                                    "Requested benchmark MSAA {requested}x is unsupported; using {}x",
                                    renderer.settings().msaa_samples
                                );
                            }
                        }
                        debug_ui
                            .scene_loaded(benchmark.scene_path.clone(), file.environment.clone());
                        eprintln!("Benchmark scene loaded: {}", benchmark.scene_path.display());
                    }
                    Err(error) => {
                        eprintln!(
                            "Could not load benchmark scene {}: {error}",
                            benchmark.scene_path.display()
                        );
                        event_loop.exit();
                        return;
                    }
                }
            } else if let (Some(benchmark), Some(renderer), Some(debug_ui)) = (
                self.benchmark.clone(),
                self.renderer.as_mut(),
                self.debug_ui.as_mut(),
            ) && let Some(object_count) = benchmark.object_count
            {
                self.engine
                    .replace_world(build_object_benchmark_world(object_count));
                let mut settings = renderer.settings();
                settings.render_scale = benchmark.render_scale.unwrap_or(1.0);
                settings.shadows_enabled = benchmark.shadows_enabled.unwrap_or(false);
                settings.shadow_pcf_samples = benchmark.shadow_pcf_samples.unwrap_or(8);
                settings.msaa_samples = benchmark.msaa_samples.unwrap_or(1);
                settings.unlocked_fps = true;
                renderer.set_settings(settings);
                let scene_path = PathBuf::from(format!("synthetic://objects/{object_count}"));
                debug_ui.scene_loaded(scene_path, None);
                eprintln!("Synthetic benchmark scene loaded: {object_count} objects");
            } else {
                self.engine.world_mut().add_object(
                    RenderObject::new(
                        Transform::from_translation(Vec3::new(0.0, -1.0, 0.0)),
                        MESH_PLANE,
                        MATERIAL_DEFAULT,
                    )
                    .with_component(ObjectComponent::BoxCollider {
                        center: [0.0, -0.01, 0.0],
                        half_extents: [10.0, 0.01, 10.0],
                    }),
                );

                self.engine.world_mut().add_object(RenderObject::new(
                    Transform::new(
                        Vec3::new(-2.0, -0.32, 0.0),
                        Quat::IDENTITY,
                        Vec3::splat(0.68),
                    ),
                    MESH_SPHERE,
                    MATERIAL_GOLD,
                ));
                self.engine.world_mut().add_object(RenderObject::new(
                    Transform::new(
                        Vec3::new(0.0, -0.32, 0.0),
                        Quat::IDENTITY,
                        Vec3::splat(0.68),
                    ),
                    MESH_SPHERE,
                    MATERIAL_SILVER,
                ));
                self.engine.world_mut().add_object(RenderObject::new(
                    Transform::new(
                        Vec3::new(2.0, -0.32, 0.0),
                        Quat::IDENTITY,
                        Vec3::splat(0.68),
                    ),
                    MESH_SPHERE,
                    MATERIAL_GLASS,
                ));
            }

            if should_load_sample_assets(
                self.sample_assets_mode,
                self.benchmark.as_ref(),
                self.gameplay_demo_mode,
            ) {
                let rotating_cube_id = self.engine.world_mut().add_object(RenderObject::new(
                    Transform::from_translation(Vec3::new(0.0, 0.0, -2.0)),
                    MESH_CUBE,
                    MATERIAL_DEFAULT,
                ));
                self.engine
                    .world_mut()
                    .set_object_components(
                        rotating_cube_id,
                        vec![ObjectComponent::Spin {
                            axis: [0.0, 1.0, 0.0],
                            degrees_per_second: 60.0,
                        }],
                    )
                    .expect("new rotating cube must accept its component");
                self.engine.world_mut().add_object(RenderObject::new(
                    Transform::new(Vec3::new(-3.0, 0.0, -2.0), Quat::IDENTITY, Vec3::splat(0.5)),
                    MESH_CUBE,
                    MATERIAL_RED_SHINY,
                ));
                self.engine.world_mut().add_object(RenderObject::new(
                    Transform::new(
                        Vec3::new(3.0, 0.5, -2.0),
                        Quat::from_rotation_z(45.0_f32.to_radians()),
                        Vec3::new(0.8, 1.8, 0.8),
                    ),
                    MESH_CUBE,
                    MATERIAL_CHROME,
                ));

                let sample_model = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("assets")
                    .join("models")
                    .join("Verity.glb");
                if let Some(renderer) = self.renderer.as_mut() {
                    match renderer.load_gltf(&sample_model) {
                        Ok(model) => {
                            let group = self.engine.world_mut().add_model_group(
                                sample_model
                                    .file_stem()
                                    .and_then(|name| name.to_str())
                                    .unwrap_or("Model"),
                                sample_model.clone(),
                                Transform::new(
                                    Vec3::new(0.0, 1.5, -4.0),
                                    Quat::IDENTITY,
                                    Vec3::splat(0.75),
                                ),
                            );
                            match create_gltf_node_groups(
                                self.engine.world_mut(),
                                group,
                                &model.node_hierarchy,
                            ) {
                                Ok(node_ids) => {
                                    if !model.animations.is_empty()
                                        && let Some(group) =
                                            self.engine.world_mut().model_group_mut(group)
                                    {
                                        group.animation_clips = model
                                            .animations
                                            .iter()
                                            .map(|animation| ModelAnimationClip {
                                                name: animation.name.clone(),
                                                duration: animation.duration,
                                            })
                                            .collect();
                                        group.animation = Some(ModelAnimationPlayback {
                                            playing: true,
                                            keyboard_control: AnimationKeyboardControl::for_clips(
                                                &group.animation_clips,
                                            ),
                                            ..ModelAnimationPlayback::default()
                                        });
                                    }
                                    for (instance_index, instance) in
                                        model.instances.iter().enumerate()
                                    {
                                        let Some(&node_id) = node_ids.get(instance.node_index)
                                        else {
                                            eprintln!(
                                                "Sample model instance {instance_index} references missing glTF node {}",
                                                instance.node_index
                                            );
                                            continue;
                                        };
                                        let Some(object_id) =
                                            self.engine.world_mut().add_group_object(
                                                group,
                                                RenderObject::new(
                                                    Transform::default(),
                                                    instance.mesh_id,
                                                    instance.material_id,
                                                )
                                                .with_name(instance.name.clone())
                                                .with_skin_matrices(instance.skin_matrices.clone())
                                                .with_morph_weights(instance.morph_weights.clone())
                                                .with_morph_target_names(
                                                    instance.morph_target_names.clone(),
                                                )
                                                .with_asset_source(
                                                    sample_model.clone(),
                                                    instance_index,
                                                ),
                                            )
                                        else {
                                            eprintln!("Could not create sample model object");
                                            continue;
                                        };
                                        if let Err(error) = self
                                            .engine
                                            .world_mut()
                                            .set_object_parent_node(object_id, Some(node_id))
                                        {
                                            eprintln!(
                                                "Could not attach sample model part to its glTF node: {error}"
                                            );
                                        }
                                    }
                                }
                                Err(error) => {
                                    eprintln!("Could not create sample model hierarchy: {error}");
                                }
                            }
                            if let Some(animation) = model.animations.first() {
                                eprintln!("Loaded skeletal animation '{}'", animation.name);
                                self.engine
                                    .register_animation_model(sample_model.clone(), model);
                            }
                        }

                        Err(error) => eprintln!("Не удалось загрузить glTF-модель: {error}"),
                    }

                    let obj_model = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("assets")
                        .join("models")
                        .join("sample.obj");
                    match renderer.load_obj(&obj_model) {
                        Ok(mesh_id) => {
                            let group = self.engine.world_mut().add_model_group(
                                "sample",
                                obj_model.clone(),
                                Transform::new(
                                    Vec3::new(4.0, 0.0, -4.0),
                                    Quat::IDENTITY,
                                    Vec3::splat(0.6),
                                ),
                            );
                            self.engine.world_mut().add_group_object(
                                group,
                                RenderObject::new(Transform::default(), mesh_id, MATERIAL_DEFAULT)
                                    .with_name("sample")
                                    .with_asset_source(obj_model, 0),
                            );
                        }
                        Err(error) => eprintln!("Не удалось загрузить OBJ-модель: {error}"),
                    }
                }
            }
        }
    }

    fn device_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        _device_id: DeviceId,
        event: DeviceEvent,
    ) {
        if self.input.cursor_locked
            && let DeviceEvent::MouseMotion { delta } = event
        {
            self.input.process_mouse_motion(delta);
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(window) = self.window.clone() else {
            return;
        };
        let ui_consumed = self
            .debug_ui
            .as_mut()
            .is_some_and(|debug_ui| debug_ui.on_window_event(&window, &event));
        let camera_control_mode = self
            .debug_ui
            .as_ref()
            .map(DebugUi::camera_control_mode)
            .unwrap_or(CameraControlMode::ClickToCapture);
        let camera_look_button = self
            .debug_ui
            .as_ref()
            .map(DebugUi::camera_look_button)
            .unwrap_or(CameraLookButton::Right);
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                let Some(renderer) = self.renderer.as_mut() else {
                    return;
                };
                if size.width > 0 && size.height > 0 {
                    renderer.resize(size.width, size.height);
                    self.engine.camera_mut().aspect = size.width as f32 / size.height as f32;
                } else {
                    renderer.resize(0, 0);
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let is_pressed = event.state == ElementState::Pressed;
                if let PhysicalKey::Code(keycode) = event.physical_key {
                    if !ui_consumed
                        || keycode == KeyCode::F1
                        || keycode == KeyCode::Escape
                        || !is_pressed
                    {
                        self.input.process_key(keycode, is_pressed);
                    }
                    if self.engine.has_frame_simulation()
                        && self.engine.simulation_mode() == crate::engine::SimulationMode::Playing
                        && is_pressed
                    {
                        for action in self.input.take_action_edges() {
                            self.engine.handle_frame_action(action);
                        }
                    }
                    if keycode == KeyCode::F1
                        && is_pressed
                        && let Some(debug_ui) = self.debug_ui.as_mut()
                    {
                        debug_ui.toggle();
                    }
                    if keycode == KeyCode::Escape && is_pressed {
                        let _ = window.set_cursor_grab(CursorGrabMode::None);
                        window.set_cursor_visible(true);
                        self.input.cursor_locked = false;
                        self.input.reset_mouse_delta();
                    }
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let should_capture = match camera_control_mode {
                    CameraControlMode::ClickToCapture => {
                        state == ElementState::Pressed && button == winit::event::MouseButton::Left
                    }
                    CameraControlMode::HoldMouseButton => {
                        button == camera_look_button.mouse_button()
                            && state == ElementState::Pressed
                    }
                };
                let should_release = camera_control_mode == CameraControlMode::HoldMouseButton
                    && button == camera_look_button.mouse_button()
                    && state == ElementState::Released
                    && self.input.cursor_locked;
                if should_release {
                    let _ = window.set_cursor_grab(CursorGrabMode::None);
                    window.set_cursor_visible(true);
                    self.input.cursor_locked = false;
                    self.input.reset_mouse_delta();
                } else if should_capture && !ui_consumed && !self.input.cursor_locked {
                    match window
                        .set_cursor_grab(CursorGrabMode::Confined)
                        .or_else(|_| window.set_cursor_grab(CursorGrabMode::Locked))
                    {
                        Ok(()) => {
                            window.set_cursor_visible(false);
                            self.input.cursor_locked = true;
                            self.input.reset_mouse_delta();
                        }
                        Err(error) => eprintln!("failed to capture cursor: {error}"),
                    }
                }
            }
            WindowEvent::Focused(false) => {
                let _ = window.set_cursor_grab(CursorGrabMode::None);
                window.set_cursor_visible(true);
                self.input.cursor_locked = false;
                self.input.clear();
                self.last_time = Instant::now();
            }
            WindowEvent::RedrawRequested => self.redraw_requested(event_loop, &window),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
