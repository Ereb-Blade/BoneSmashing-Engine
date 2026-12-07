use glam::{Quat, Vec3};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use winit::{
    application::ApplicationHandler,
    dpi::PhysicalSize,
    event::{DeviceEvent, DeviceId, ElementState, WindowEvent},
    event_loop::ActiveEventLoop,
    keyboard::{KeyCode, PhysicalKey},
    window::{CursorGrabMode, Fullscreen, Window, WindowId},
};

use crate::asset::ParsedAsset;
use crate::asset::gltf::LoadedGltfModel;
use crate::camera::{Camera, CameraController};
use crate::config::{CAMERA_SENSITIVITY, CAMERA_SPEED};
use crate::core::{
    MATERIAL_CHROME, MATERIAL_DEFAULT, MATERIAL_GLASS, MATERIAL_GOLD, MATERIAL_RED_SHINY,
    MATERIAL_SILVER, MESH_CUBE, MESH_PLANE, MESH_SPHERE,
};
use crate::editor::{
    CameraControlMode, CameraLookButton, DebugUi, EditorCommand, SceneCommand, SceneEdit,
    SceneSelection,
};
use crate::engine::Engine;
use crate::input::Input;
use crate::math::Transform;
use crate::render_settings::RendererSettings;
use crate::renderer::assets::LoadedAsset;
use crate::renderer::state::Renderer;
use crate::scene::{
    AnimationKeyboardControl, ModelAnimationClip, ModelAnimationPlayback, ModelGroupId,
    ObjectComponent, ObjectId, RenderObject, SceneFile, World, build_world,
};

mod gameplay_demo;
mod runtime;

use gameplay_demo::GameplayDemo;
use runtime::{animation_controller_target_clip, create_gltf_node_groups, ensure_gltf_node_groups};

#[derive(Clone, Debug)]
pub struct BenchmarkConfig {
    pub scene_path: PathBuf,
    pub object_count: Option<usize>,
    pub runs: u32,
    pub width: u32,
    pub height: u32,
    pub render_scale: Option<f32>,
    pub shadows_enabled: Option<bool>,
    pub shadow_pcf_samples: Option<u32>,
    pub msaa_samples: Option<u32>,
    pub fullscreen: bool,
}

impl BenchmarkConfig {
    pub fn from_args(mut args: impl Iterator<Item = String>) -> Result<Option<Self>, String> {
        let mut benchmark = false;
        let mut scene_path = None;
        let mut object_count = None;
        let mut runs = 1;
        let mut width = 1280;
        let mut height = 720;
        let mut render_scale = None;
        let mut shadows_enabled = None;
        let mut shadow_pcf_samples = None;
        let mut msaa_samples = None;
        let mut fullscreen = false;

        while let Some(argument) = args.next() {
            match argument.as_str() {
                "--benchmark" => benchmark = true,
                "--benchmark-size" => {
                    benchmark = true;
                    let value = args
                        .next()
                        .ok_or_else(|| "--benchmark-size requires WIDTHxHEIGHT".to_owned())?;
                    let (w, h) = value
                        .split_once('x')
                        .ok_or_else(|| "--benchmark-size must use WIDTHxHEIGHT".to_owned())?;
                    width = w.parse().map_err(|_| {
                        "--benchmark-size width must be a positive integer".to_owned()
                    })?;
                    height = h.parse().map_err(|_| {
                        "--benchmark-size height must be a positive integer".to_owned()
                    })?;
                    if width == 0 || height == 0 {
                        return Err("--benchmark-size dimensions must be positive".to_owned());
                    }
                }
                "--benchmark-scene" => {
                    benchmark = true;
                    let value = args
                        .next()
                        .ok_or_else(|| "--benchmark-scene requires a scene path".to_owned())?;
                    scene_path = Some(PathBuf::from(value));
                }
                "--benchmark-objects" => {
                    benchmark = true;
                    let value = args.next().ok_or_else(|| {
                        "--benchmark-objects requires 1000, 10000, or 100000".to_owned()
                    })?;
                    let count = value.parse::<usize>().map_err(|_| {
                        "--benchmark-objects requires 1000, 10000, or 100000".to_owned()
                    })?;
                    if ![1_000, 10_000, 100_000].contains(&count) {
                        return Err(
                            "--benchmark-objects requires 1000, 10000, or 100000".to_owned()
                        );
                    }
                    object_count = Some(count);
                }
                "--benchmark-runs" => {
                    benchmark = true;
                    let value = args.next().ok_or_else(|| {
                        "--benchmark-runs requires a value from 1 to 10".to_owned()
                    })?;
                    runs = value
                        .parse::<u32>()
                        .map_err(|_| "--benchmark-runs requires a value from 1 to 10".to_owned())?;
                    if !(1..=10).contains(&runs) {
                        return Err("--benchmark-runs requires a value from 1 to 10".to_owned());
                    }
                }
                "--benchmark-render-scale" => {
                    benchmark = true;
                    let value = args.next().ok_or_else(|| {
                        "--benchmark-render-scale requires a value from 0.5 to 1.0".to_owned()
                    })?;
                    let scale = value.parse::<f32>().map_err(|_| {
                        "--benchmark-render-scale must be between 0.5 and 1.0".to_owned()
                    })?;
                    if !scale.is_finite() || !(0.5..=1.0).contains(&scale) {
                        return Err(
                            "--benchmark-render-scale must be between 0.5 and 1.0".to_owned()
                        );
                    }
                    render_scale = Some(scale);
                }
                "--benchmark-shadows" => {
                    benchmark = true;
                    shadows_enabled = Some(true);
                }
                "--benchmark-no-shadows" => {
                    benchmark = true;
                    shadows_enabled = Some(false);
                }
                "--benchmark-shadow-pcf-samples" => {
                    benchmark = true;
                    let value = args.next().ok_or_else(|| {
                        "--benchmark-shadow-pcf-samples requires 2, 4, 8, or 16".to_owned()
                    })?;
                    let samples = value.parse::<u32>().map_err(|_| {
                        "--benchmark-shadow-pcf-samples must be 2, 4, 8, or 16".to_owned()
                    })?;
                    if ![2, 4, 8, 16].contains(&samples) {
                        return Err(
                            "--benchmark-shadow-pcf-samples must be 2, 4, 8, or 16".to_owned()
                        );
                    }
                    shadow_pcf_samples = Some(samples);
                }
                "--benchmark-msaa-samples" => {
                    benchmark = true;
                    let value = args.next().ok_or_else(|| {
                        "--benchmark-msaa-samples requires 1, 2, 4, or 8".to_owned()
                    })?;
                    let samples = value
                        .parse::<u32>()
                        .map_err(|_| "--benchmark-msaa-samples must be 1, 2, 4, or 8".to_owned())?;
                    if ![1, 2, 4, 8].contains(&samples) {
                        return Err("--benchmark-msaa-samples must be 1, 2, 4, or 8".to_owned());
                    }
                    msaa_samples = Some(samples);
                }
                "--benchmark-fullscreen" => {
                    benchmark = true;
                    fullscreen = true;
                }
                other if !other.starts_with('-') && benchmark && scene_path.is_none() => {
                    scene_path = Some(PathBuf::from(other));
                }
                other if other.starts_with("--") => {
                    return Err(format!("Unknown benchmark option: {other}"));
                }
                _ => {}
            }
        }

        if !benchmark {
            return Ok(None);
        }
        if object_count.is_some() && scene_path.is_some() {
            return Err("--benchmark-objects cannot be combined with --benchmark-scene".to_owned());
        }
        let scene_path = scene_path.unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("assets")
                .join("scenes")
                .join("benchmark.bse-scene")
        });
        Ok(Some(Self {
            scene_path,
            object_count,
            runs,
            width,
            height,
            render_scale,
            shadows_enabled,
            shadow_pcf_samples,
            msaa_samples,
            fullscreen,
        }))
    }
}

fn build_object_benchmark_world(object_count: usize) -> World {
    let mut world = World::new();
    let columns = 100;
    let spacing = 0.75;
    for index in 0..object_count {
        let column = index % columns;
        let row = index / columns;
        let position = Vec3::new(
            column as f32 * spacing - (columns as f32 - 1.0) * spacing * 0.5,
            0.0,
            -(row as f32 * spacing + 3.0),
        );
        world.add_object(RenderObject::new(
            Transform::new(position, Quat::IDENTITY, Vec3::splat(0.25)),
            MESH_CUBE,
            MATERIAL_DEFAULT,
        ));
    }
    world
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
    gameplay_demo: Option<GameplayDemo>,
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
            gameplay_demo: None,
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

    pub fn benchmark_completed(&self) -> bool {
        self.benchmark.is_none() || self.benchmark_finished
    }

    fn import_asset(
        renderer: &mut Renderer,
        engine: &mut Engine,
        path: &Path,
        parsed: ParsedAsset,
    ) -> Result<(String, ModelGroupId), String> {
        let camera = *engine.camera();
        let position = camera.eye
            + Vec3::new(
                camera.yaw.cos() * camera.pitch.cos(),
                camera.pitch.sin(),
                camera.yaw.sin() * camera.pitch.cos(),
            )
            .normalize()
                * 4.0;

        match renderer.load_parsed_asset(parsed, path)? {
            LoadedAsset::Gltf(model) => {
                let count = model.instances.len();
                let name = path
                    .file_stem()
                    .and_then(|name| name.to_str())
                    .unwrap_or("Model");
                let world = engine.world_mut();
                let group = world.add_model_group(
                    name,
                    path.to_path_buf(),
                    Transform::from_translation(position),
                );
                let node_ids = create_gltf_node_groups(world, group, &model.node_hierarchy)?;
                if !model.animations.is_empty()
                    && let Some(group) = world.model_group_mut(group)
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
                        keyboard_control: AnimationKeyboardControl::for_clips(
                            &group.animation_clips,
                        ),
                        ..ModelAnimationPlayback::default()
                    });
                }
                for (instance_index, instance) in model.instances.iter().enumerate() {
                    let node_id = *node_ids.get(instance.node_index).ok_or_else(|| {
                        format!(
                            "Model instance {instance_index} references missing glTF node {}",
                            instance.node_index
                        )
                    })?;
                    let object_id = world
                        .add_group_object(
                            group,
                            RenderObject::new(
                                Transform::default(),
                                instance.mesh_id,
                                instance.material_id,
                            )
                            .with_name(instance.name.clone())
                            .with_skin_matrices(instance.skin_matrices.clone())
                            .with_morph_weights(instance.morph_weights.clone())
                            .with_morph_target_names(instance.morph_target_names.clone())
                            .with_asset_source(path.to_path_buf(), instance_index),
                        )
                        .ok_or_else(|| {
                            format!("Could not create model group for {}", path.display())
                        })?;
                    world
                        .set_object_parent_node(object_id, Some(node_id))
                        .map_err(|error| {
                            format!("Could not attach model part to its glTF node: {error}")
                        })?;
                }
                engine.register_animation_model(path.to_path_buf(), *model);
                Ok((format!("Imported {count} model parts"), group))
            }
            LoadedAsset::Obj(model) => {
                let world = engine.world_mut();
                let group = world.add_model_group(
                    path.file_stem()
                        .and_then(|name| name.to_str())
                        .unwrap_or("Model"),
                    path.to_path_buf(),
                    Transform::from_translation(position),
                );
                let count = model.instances.len();
                for (instance_index, instance) in model.instances.into_iter().enumerate() {
                    world
                        .add_group_object(
                            group,
                            RenderObject::new(
                                Transform::default(),
                                instance.mesh_id,
                                instance.material_id,
                            )
                            .with_name(instance.name)
                            .with_asset_source(path.to_path_buf(), instance_index),
                        )
                        .ok_or_else(|| {
                            format!("Could not create model group for {}", path.display())
                        })?;
                }
                Ok((format!("Imported OBJ model ({count} parts)"), group))
            }
        }
    }

    fn restore_scene(
        renderer: &mut Renderer,
        loaded: crate::scene::LoadedScene,
    ) -> Result<(World, SceneFile, HashMap<PathBuf, LoadedGltfModel>), String> {
        let original_mesh_count = renderer.meshes.len();
        let original_material_count = renderer.materials.len();
        let crate::scene::LoadedScene { file, assets } = loaded;
        let result = (|| {
            let mut asset_instances = std::collections::HashMap::with_capacity(assets.len());
            let mut animation_models = HashMap::new();
            for (path, parsed) in assets {
                let instances = match renderer.load_parsed_asset(parsed, &path)? {
                    LoadedAsset::Gltf(model) => {
                        let instances = model
                            .instances
                            .iter()
                            .enumerate()
                            .map(|(index, instance)| {
                                RenderObject::new(
                                    Transform::default(),
                                    instance.mesh_id,
                                    instance.material_id,
                                )
                                .with_name(instance.name.clone())
                                .with_skin_matrices(instance.skin_matrices.clone())
                                .with_morph_weights(instance.morph_weights.clone())
                                .with_morph_target_names(instance.morph_target_names.clone())
                                .with_asset_source(path.clone(), index)
                            })
                            .collect();
                        animation_models.insert(path.clone(), *model);
                        instances
                    }
                    LoadedAsset::Obj(model) => model
                        .instances
                        .into_iter()
                        .enumerate()
                        .map(|(index, instance)| {
                            RenderObject::new(
                                Transform::default(),
                                instance.mesh_id,
                                instance.material_id,
                            )
                            .with_name(instance.name)
                            .with_asset_source(path.clone(), index)
                        })
                        .collect(),
                };
                asset_instances.insert(path, instances);
            }
            let mut world = build_world(
                &file,
                crate::core::MESH_SPHERE.0 + 1,
                crate::core::MATERIAL_GLASS.0 + 1,
                asset_instances,
            )?;
            let model_group_ids = world.model_group_ids().to_vec();
            for model_group_id in &model_group_ids {
                let Some(path) = world
                    .model_group(*model_group_id)
                    .and_then(|group| group.source_path.clone())
                else {
                    continue;
                };
                let Some(model) = animation_models.get(&path) else {
                    continue;
                };
                let node_ids =
                    ensure_gltf_node_groups(&mut world, *model_group_id, &model.node_hierarchy)?;
                let object_ids = world
                    .model_group(*model_group_id)
                    .expect("model group must exist")
                    .objects
                    .clone();
                for object_id in object_ids {
                    let Some(asset) = world
                        .get_object(object_id)
                        .and_then(|object| object.asset_source())
                    else {
                        continue;
                    };
                    if asset.path != path
                        || world
                            .get_object(object_id)
                            .is_some_and(|object| object.parent_node().is_some())
                    {
                        continue;
                    }
                    let instance = model.instances.get(asset.instance_index).ok_or_else(|| {
                        format!(
                            "Scene object references invalid model instance {}",
                            asset.instance_index
                        )
                    })?;
                    let parent_node = *node_ids.get(instance.node_index).ok_or_else(|| {
                        format!(
                            "Model instance references missing glTF node {}",
                            instance.node_index
                        )
                    })?;
                    world
                        .set_object_parent_node(object_id, Some(parent_node))
                        .map_err(|error| {
                            format!("Could not restore glTF object hierarchy: {error}")
                        })?;
                }
            }
            let saved_group_ids: Vec<_> = world
                .model_group_ids()
                .iter()
                .take(file.groups.len())
                .copied()
                .collect();
            for (index, group_id) in saved_group_ids.into_iter().enumerate() {
                let group_path = world
                    .model_group(group_id)
                    .ok_or_else(|| format!("Scene model group {index} was not created"))?
                    .source_path
                    .clone();
                let saved_animation = file.groups[index].animation;
                let Some(group_path) = group_path else {
                    continue;
                };
                let Some(model) = animation_models.get(&group_path) else {
                    if saved_animation.is_some() {
                        return Err(format!(
                            "Scene model group '{}' has animation settings but its model has no animation data",
                            file.groups[index].name
                        ));
                    }
                    continue;
                };
                let clips: Vec<_> = model
                    .animations
                    .iter()
                    .map(|animation| ModelAnimationClip {
                        name: animation.name.clone(),
                        duration: animation.duration,
                    })
                    .collect();
                if clips.is_empty() {
                    if saved_animation.is_some() {
                        return Err(format!(
                            "Scene model group '{}' has animation settings but its model has no animation data",
                            file.groups[index].name
                        ));
                    }
                    continue;
                }
                if let Some(saved_animation) = saved_animation
                    && saved_animation.clip_index >= clips.len()
                {
                    return Err(format!(
                        "Scene model group '{}' references a missing animation clip",
                        file.groups[index].name
                    ));
                }
                let mut playback = ModelAnimationPlayback {
                    keyboard_control: AnimationKeyboardControl::for_clips(&clips),
                    ..ModelAnimationPlayback::default()
                };
                if let Some(saved_animation) = saved_animation {
                    playback.clip_index = saved_animation.clip_index;
                    playback.speed = saved_animation.speed;
                    playback.looping = saved_animation.looping;
                    playback.playing = saved_animation.playing;
                    playback.crossfade_duration = saved_animation.crossfade_duration;
                    if let Some(keyboard_control) = saved_animation.keyboard_control {
                        if [
                            keyboard_control.idle_clip_index,
                            keyboard_control.walk_clip_index,
                            keyboard_control.run_clip_index,
                        ]
                        .iter()
                        .any(|clip_index| *clip_index >= clips.len())
                        {
                            return Err(format!(
                                "Scene model group '{}' keyboard controller references a missing animation clip",
                                file.groups[index].name
                            ));
                        }
                        playback.keyboard_control = keyboard_control;
                    }
                }
                let group = world
                    .model_group_mut(group_id)
                    .ok_or_else(|| format!("Scene model group {index} was not created"))?;
                group.animation_clips = clips;
                group.animation = Some(playback);
            }
            renderer.retain_scene_assets(
                world.objects_mut(),
                crate::core::MESH_SPHERE.0 + 1,
                crate::core::MATERIAL_GLASS.0 + 1,
            )?;
            for (saved_object, object) in file.objects.iter().zip(world.objects()) {
                if let Some(material_override) = saved_object.material_override {
                    let mut params =
                        renderer
                            .material_params(object.material_id.0)
                            .ok_or_else(|| {
                                format!(
                                    "Scene object '{}' references a missing material",
                                    saved_object.name
                                )
                            })?;
                    params.roughness = material_override.roughness;
                    params.metallic = material_override.metallic;
                    renderer.set_material_params(object.material_id.0, params);
                }
            }
            Ok((world, file, animation_models))
        })();
        if result.is_err() {
            renderer.discard_assets_after(original_mesh_count, original_material_count);
        }
        result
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
                    self.debug_ui = Some(DebugUi::new(
                        &window,
                        &renderer.device,
                        renderer.surface_format(),
                    ));
                    self.renderer = Some(renderer);
                    self.window = Some(window.clone());
                }
                Err(error) => {
                    eprintln!("Could not initialize renderer: {error}");
                    event_loop.exit();
                    return;
                }
            }

            if self.gameplay_demo_mode {
                let mut world = World::new();
                match GameplayDemo::create(&mut world) {
                    Ok(gameplay_demo) => self.gameplay_demo = Some(gameplay_demo),
                    Err(error) => {
                        eprintln!("Could not create gameplay demo: {error}");
                        event_loop.exit();
                        return;
                    }
                }
                self.engine.replace_world(world);
                let player_model_path = Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("assets")
                    .join("models")
                    .join("QuaterniusPlatformer")
                    .join("Character.glb");
                let player_import = match crate::asset::parse_asset(&player_model_path) {
                    Ok(parsed) => match self.renderer.as_mut() {
                        Some(renderer) => Self::import_asset(
                            renderer,
                            &mut self.engine,
                            &player_model_path,
                            parsed,
                        ),
                        None => Err("Gameplay renderer is unavailable".to_owned()),
                    },
                    Err(error) => Err(error),
                };
                match player_import {
                    Ok((_, group_id)) => {
                        if let Some(gameplay_demo) = self.gameplay_demo.as_mut()
                            && let Err(error) =
                                gameplay_demo.attach_player_model(self.engine.world_mut(), group_id)
                        {
                            eprintln!("Could not attach animated gameplay character: {error}");
                        }
                    }
                    Err(error) => {
                        eprintln!(
                            "Could not load gameplay character; using cube placeholder: {error}"
                        );
                    }
                }
                self.debug_ui = None;
                window.set_title("BoneSmashing Engine - Gameplay Demo");
                eprintln!(
                    "Gameplay demo: WASD move, Shift run, Space jump, 1 weapon stance, \
                     Q duck, F punch, H hit, R shoot, G wave, Y/N yes/no, K death"
                );
            } else if let (Some(benchmark), Some(renderer), Some(debug_ui)) = (
                self.benchmark.clone(),
                self.renderer.as_mut(),
                self.debug_ui.as_mut(),
            ) && benchmark.object_count.is_none()
            {
                match crate::scene::load_scene(&benchmark.scene_path)
                    .and_then(|loaded| Self::restore_scene(renderer, loaded))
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
                self.engine.world_mut().add_object(RenderObject::new(
                    Transform::from_translation(Vec3::new(0.0, -1.0, 0.0)),
                    MESH_PLANE,
                    MATERIAL_DEFAULT,
                ));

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

            if self.benchmark.is_none()
                && !self.gameplay_demo_mode
                && std::env::args().any(|argument| argument == "--sample-assets")
            {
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
        let Some(window) = &self.window else { return };
        let ui_consumed = self
            .debug_ui
            .as_mut()
            .is_some_and(|debug_ui| debug_ui.on_window_event(window, &event));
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
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };

        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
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
                    if self.gameplay_demo_mode
                        && is_pressed
                        && !self.input.is_key_pressed(keycode)
                        && let Some(gameplay_demo) = self.gameplay_demo.as_mut()
                    {
                        match keycode {
                            KeyCode::Space => gameplay_demo.request_jump(),
                            KeyCode::KeyE => gameplay_demo.request_spawn(),
                            _ => gameplay_demo.handle_animation_key(keycode),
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
                    if !ui_consumed
                        || keycode == KeyCode::F1
                        || keycode == KeyCode::Escape
                        || !is_pressed
                    {
                        self.input.process_key(keycode, is_pressed);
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
            WindowEvent::RedrawRequested => {
                if !renderer.is_surface_ready() {
                    window.request_redraw();
                    return;
                }
                let now = Instant::now();
                let dt = now.duration_since(self.last_time).as_secs_f32().min(0.1);
                self.last_time = now;
                self.fps_frames += 1;
                self.fps_elapsed += dt;
                if self.fps_elapsed >= 0.25 {
                    self.displayed_fps = self.fps_frames as f32 / self.fps_elapsed;
                    self.fps_frames = 0;
                    self.fps_elapsed = 0.0;
                }

                let profile_capture_active = self
                    .debug_ui
                    .as_ref()
                    .is_some_and(DebugUi::profile_capture_active);
                let keyboard_controller_active = !profile_capture_active
                    && Self::update_keyboard_animation_controller(
                        &mut self.keyboard_animation_controller,
                        &self.input,
                        self.engine.world_mut(),
                        self.debug_ui.as_mut(),
                    );
                let camera_before = (
                    self.engine.camera().eye,
                    self.engine.camera().yaw,
                    self.engine.camera().pitch,
                );
                if let Some(gameplay_demo) = self.gameplay_demo.as_mut() {
                    if let Some(target) =
                        gameplay_demo.update(self.engine.world_mut(), &self.input, dt)
                    {
                        gameplay_demo.update_camera(self.engine.camera_mut(), target, &self.input);
                    }
                } else if !profile_capture_active && !keyboard_controller_active {
                    self.camera_controller
                        .update_camera(self.engine.camera_mut(), &self.input, dt);
                }
                if camera_before
                    != (
                        self.engine.camera().eye,
                        self.engine.camera().yaw,
                        self.engine.camera().pitch,
                    )
                    && let Some(debug_ui) = self.debug_ui.as_mut()
                {
                    debug_ui.mark_scene_dirty();
                }
                self.input.reset_mouse_delta();

                let world_update_started = Instant::now();
                if !profile_capture_active {
                    self.engine.tick(dt);
                }
                let world_update_cpu_ms = world_update_started.elapsed().as_secs_f32() * 1000.0;
                let animation_started = Instant::now();
                let animation_cpu_ms = animation_started.elapsed().as_secs_f32() * 1000.0;
                renderer.record_update_timings(world_update_cpu_ms, animation_cpu_ms);

                if let Some(debug_ui) = self.debug_ui.as_mut() {
                    if let Some(path) = debug_ui.take_scene_save_request() {
                        let result = (|| {
                            let material_params = self
                                .engine
                                .world()
                                .objects()
                                .iter()
                                .map(|object| {
                                    renderer.material_params(object.material_id.0).ok_or_else(
                                        || {
                                            format!(
                                                "Object '{}' references a missing material",
                                                object.name
                                            )
                                        },
                                    )
                                })
                                .collect::<Result<Vec<_>, _>>()?;
                            self.engine.save_world_scene(
                                &path,
                                renderer.settings(),
                                renderer.environment_path(),
                                &material_params,
                            )?;
                            Ok(format!("Saved scene to {}", path.display()))
                        })();
                        debug_ui.scene_save_finished(path, result);
                    }
                    if let Some((path, loaded)) = debug_ui.take_scene_load_request() {
                        match loaded.and_then(|loaded| Self::restore_scene(renderer, loaded)) {
                            Ok((world, file, animation_models)) => {
                                self.engine
                                    .apply_loaded_scene(world, &file, animation_models);
                                self.keyboard_animation_controller = None;
                                let mut status = "Scene loaded".to_owned();
                                if let Some(settings) = file.renderer_settings {
                                    let mut settings: RendererSettings = settings.into();
                                    if !renderer
                                        .supported_msaa_samples()
                                        .contains(&settings.msaa_samples)
                                    {
                                        let requested = settings.msaa_samples;
                                        settings.msaa_samples = renderer
                                            .supported_msaa_samples()
                                            .iter()
                                            .copied()
                                            .filter(|&samples| samples < requested)
                                            .max()
                                            .or_else(|| {
                                                renderer.supported_msaa_samples().first().copied()
                                            })
                                            .unwrap_or(1);
                                        status = format!(
                                            "Scene loaded; MSAA {requested}x unavailable, using {}x",
                                            settings.msaa_samples
                                        );
                                    }
                                    renderer.set_settings(settings);
                                }
                                debug_ui.scene_loaded(path, file.environment.clone());
                                debug_ui.set_scene_status(Ok(status));
                            }
                            Err(error) => debug_ui.set_scene_status(Err(error)),
                        }
                    }
                    if let Some((path, parsed)) = debug_ui.take_asset_request() {
                        let result = match parsed {
                            Ok(parsed) => {
                                let snapshot = self.engine.world().clone();
                                let result =
                                    Self::import_asset(renderer, &mut self.engine, &path, parsed);
                                if result.is_ok() {
                                    debug_ui
                                        .record_undo_snapshot(snapshot, renderer.state_snapshot());
                                    debug_ui.mark_scene_dirty();
                                }
                                result.map(|(status, _)| status)
                            }
                            Err(error) => Err(error),
                        };
                        debug_ui.set_asset_status(result);
                    }
                    let render_started = Instant::now();
                    let timings = renderer.poll_gpu_timings();
                    let environment_load_result = renderer.poll_environment_load();
                    let ui_started = Instant::now();
                    let renderer_state = renderer.state_snapshot();
                    let renderer_view = renderer.editor_snapshot();
                    let editor_commands = debug_ui.prepare_frame(
                        &mut self.engine,
                        window,
                        self.input.cursor_locked,
                        dt,
                        self.displayed_fps,
                        self.displayed_cpu_frame_time,
                        timings,
                        environment_load_result,
                        &renderer_state,
                        &renderer_view,
                    );
                    for command in editor_commands {
                        match command {
                            EditorCommand::ApplyState(state) => {
                                renderer.apply_state_snapshot(state);
                            }
                            EditorCommand::LoadEnvironment(path) => {
                                let result = match path {
                                    Some(path) => renderer.begin_environment_load(path),
                                    None => renderer.begin_default_environment_load(),
                                };
                                debug_ui.environment_load_started(result);
                            }
                            EditorCommand::StartProfileCapture => {
                                let profile_snapshot = renderer
                                    .profile_snapshot(self.engine.camera(), self.engine.world());
                                debug_ui.start_profile_capture(
                                    self.engine.camera(),
                                    profile_snapshot,
                                    self.engine.world(),
                                    timings,
                                );
                            }
                            EditorCommand::Scene(command) => {
                                let previous_world = if matches!(
                                    &command,
                                    SceneCommand::SetLocalLights(_)
                                        | SceneCommand::SetTransform(_, _)
                                        | SceneCommand::SetAnimationTime(_, _)
                                        | SceneCommand::RestoreWorld(_)
                                ) {
                                    None
                                } else {
                                    Some(self.engine.world().clone())
                                };
                                match apply_scene_command(self.engine.world_mut(), command) {
                                    Ok(SceneCommandOutcome::Applied(selection)) => {
                                        debug_ui.scene_command_applied(
                                            previous_world.expect(
                                                "undoable scene commands must capture prior world",
                                            ),
                                            renderer.state_snapshot(),
                                            selection,
                                        );
                                    }
                                    Ok(SceneCommandOutcome::AppliedPreservingSelection) => {
                                        debug_ui.scene_edit_applied(
                                            previous_world.expect(
                                                "undoable scene edits must capture prior world",
                                            ),
                                            renderer.state_snapshot(),
                                        );
                                    }
                                    Ok(
                                        SceneCommandOutcome::AppliedPreservingSelectionWithoutUndo,
                                    ) => {
                                        debug_ui.scene_transform_applied();
                                    }
                                    Ok(SceneCommandOutcome::AppliedRuntimeOnly) => {}
                                    Ok(SceneCommandOutcome::AppliedWithoutUndo) => {
                                        debug_ui.mark_scene_dirty();
                                    }
                                    Ok(SceneCommandOutcome::NoChange) => {}
                                    Err(error) => debug_ui.set_scene_status(Err(error)),
                                }
                            }
                        }
                    }
                    let ui_cpu_ms = ui_started.elapsed().as_secs_f32() * 1000.0;
                    let camera = *self.engine.camera();
                    let selected_objects = debug_ui.selected_object_ids(self.engine.world());
                    renderer.render(
                        &camera,
                        self.engine.world_mut(),
                        &selected_objects,
                        ui_cpu_ms,
                        |device, queue, encoder, target| {
                            debug_ui.render(device, queue, encoder, target)
                        },
                    );
                    if self.benchmark.is_some()
                        && !self.benchmark_capture_started
                        && self.debug_ui.as_ref().is_some_and(|debug_ui| {
                            debug_ui.profile_environment_ready(renderer.environment_is_loading())
                        })
                        && let Some(debug_ui) = self.debug_ui.as_mut()
                    {
                        let profile_snapshot =
                            renderer.profile_snapshot(self.engine.camera(), self.engine.world());
                        debug_ui.start_profile_capture(
                            self.engine.camera(),
                            profile_snapshot,
                            self.engine.world(),
                            renderer.current_timings(),
                        );
                        self.benchmark_capture_started = true;
                    }
                    if let Some(benchmark) = self.benchmark.as_ref()
                        && self.benchmark_capture_started
                        && !self
                            .debug_ui
                            .as_ref()
                            .is_some_and(DebugUi::profile_capture_active)
                        && !self.benchmark_finished
                        && let Some(debug_ui) = self.debug_ui.as_mut()
                        && let Some(status) = debug_ui.take_profile_status()
                    {
                        match status {
                            Ok(path) => {
                                self.benchmark_run_index += 1;
                                println!(
                                    "Benchmark run {}/{}: {path}",
                                    self.benchmark_run_index, benchmark.runs
                                );
                                if self.benchmark_run_index < benchmark.runs {
                                    let profile_snapshot = renderer.profile_snapshot(
                                        self.engine.camera(),
                                        self.engine.world(),
                                    );
                                    debug_ui.start_profile_capture(
                                        self.engine.camera(),
                                        profile_snapshot,
                                        self.engine.world(),
                                        renderer.current_timings(),
                                    );
                                } else {
                                    self.benchmark_finished = true;
                                    event_loop.exit();
                                }
                            }
                            Err(error) => {
                                eprintln!("Benchmark capture failed: {error}");
                                event_loop.exit();
                            }
                        }
                    }
                    self.displayed_cpu_frame_time = render_started.elapsed().as_secs_f32() * 1000.0;
                } else {
                    if let Some(result) = renderer.poll_environment_load() {
                        match result {
                            Ok(Some(path)) => {
                                eprintln!("Gameplay HDR environment loaded: {}", path.display())
                            }
                            Ok(None) => {}
                            Err(error) => {
                                eprintln!("Could not load gameplay HDR environment: {error}")
                            }
                        }
                    }
                    if !self.gameplay_environment_load_started && !renderer.environment_is_loading()
                    {
                        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                            .join("assets")
                            .join("environments")
                            .join("dikhololo_night_2k.hdr");
                        if let Err(error) = renderer.begin_environment_load(path) {
                            eprintln!("Could not start gameplay HDR environment load: {error}");
                        }
                        self.gameplay_environment_load_started = true;
                    }
                    let camera = *self.engine.camera();
                    renderer.render(&camera, self.engine.world_mut(), &[], 0.0, |_, _, _, _| {
                        Vec::new()
                    });
                }
                window.request_redraw();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{LocalLight, ModelAnimationClip, ModelAnimationPlayback, ObjectId};

    #[test]
    fn scene_commands_add_duplicate_and_delete_scene_objects() {
        let mut world = World::new();
        let added = apply_scene_command(
            &mut world,
            SceneCommand::AddObject(
                RenderObject::new(Transform::default(), MESH_CUBE, MATERIAL_DEFAULT)
                    .with_name("Cube"),
            ),
        );
        let Ok(SceneCommandOutcome::Applied(Some(SceneSelection::Object(object_id)))) = added
        else {
            panic!("adding an object should return its selection");
        };
        assert_eq!(world.objects().len(), 1);

        let duplicate = apply_scene_command(
            &mut world,
            SceneCommand::DuplicateSceneItem(SceneSelection::Object(object_id)),
        );
        let Ok(SceneCommandOutcome::Applied(Some(SceneSelection::Object(duplicate_id)))) =
            duplicate
        else {
            panic!("duplicating an object should return its selection");
        };
        assert_ne!(duplicate_id, object_id);
        assert_eq!(world.objects().len(), 2);

        assert!(matches!(
            apply_scene_command(
                &mut world,
                SceneCommand::DeleteSceneItem(SceneSelection::Object(duplicate_id)),
            ),
            Ok(SceneCommandOutcome::Applied(None))
        ));
        assert_eq!(world.objects().len(), 1);
        assert!(
            apply_scene_command(
                &mut world,
                SceneCommand::DeleteSceneItem(SceneSelection::Object(duplicate_id)),
            )
            .is_ok_and(|outcome| matches!(outcome, SceneCommandOutcome::NoChange))
        );
    }

    #[test]
    fn scene_commands_add_duplicate_and_delete_model_groups() {
        let mut world = World::new();
        let added = apply_scene_command(
            &mut world,
            SceneCommand::AddEmptyNode {
                name: "Empty node".to_owned(),
                transform: Transform::default(),
            },
        );
        let Ok(SceneCommandOutcome::Applied(Some(SceneSelection::Model(group_id)))) = added else {
            panic!("adding a model group should return its selection");
        };
        assert_eq!(world.model_groups().len(), 1);

        let duplicate = apply_scene_command(
            &mut world,
            SceneCommand::DuplicateSceneItem(SceneSelection::Model(group_id)),
        );
        let Ok(SceneCommandOutcome::Applied(Some(SceneSelection::Model(duplicate_id)))) = duplicate
        else {
            panic!("duplicating a model group should return its selection");
        };
        assert_ne!(duplicate_id, group_id);
        assert_eq!(world.model_groups().len(), 2);

        assert!(matches!(
            apply_scene_command(
                &mut world,
                SceneCommand::DeleteSceneItem(SceneSelection::Model(duplicate_id)),
            ),
            Ok(SceneCommandOutcome::Applied(None))
        ));
        assert_eq!(world.model_groups().len(), 1);
    }

    #[test]
    fn deleting_all_marquee_selected_model_parts_removes_the_model_subtree() {
        let mut world = World::new();
        let model_path = PathBuf::from("animated.glb");
        let root = world.add_model_group("Animated", model_path, Transform::default());
        let node = world.add_empty_node("Animated node", Transform::default());
        world.set_model_group_parent(node, Some(root)).unwrap();
        let group = world.model_group_mut(root).unwrap();
        group.animation_clips = vec![ModelAnimationClip {
            name: "Walk".to_owned(),
            duration: 1.0,
        }];
        group.animation = Some(ModelAnimationPlayback {
            playing: true,
            ..ModelAnimationPlayback::default()
        });
        let first = world
            .add_group_object(
                root,
                RenderObject::new(Transform::default(), MESH_CUBE, MATERIAL_DEFAULT),
            )
            .unwrap();
        let second = world
            .add_group_object(
                root,
                RenderObject::new(
                    Transform::from_translation(Vec3::X),
                    MESH_CUBE,
                    MATERIAL_DEFAULT,
                ),
            )
            .unwrap();

        let multi_selection = [first, second];
        let delete_command = SceneCommand::DeleteSceneItems(
            multi_selection
                .iter()
                .copied()
                .map(SceneSelection::Part)
                .collect(),
        );
        apply_scene_command(&mut world, delete_command).unwrap();

        assert!(world.get_object(first).is_none());
        assert!(
            world.get_object(second).is_none(),
            "deleting a marquee-selected model must remove every selected part"
        );
        assert!(world.model_group(root).is_none());
        assert!(world.model_group(node).is_none());
    }

    #[test]
    fn deleting_multiple_standalone_objects_is_atomic() {
        let mut world = World::new();
        let first = world.add_object(RenderObject::new(
            Transform::default(),
            MESH_CUBE,
            MATERIAL_DEFAULT,
        ));
        let second = world.add_object(RenderObject::new(
            Transform::from_translation(Vec3::X),
            MESH_CUBE,
            MATERIAL_DEFAULT,
        ));
        let missing = ObjectId(usize::MAX);

        assert!(matches!(
            apply_scene_command(
                &mut world,
                SceneCommand::DeleteSceneItems(vec![
                    SceneSelection::Object(first),
                    SceneSelection::Object(second),
                    SceneSelection::Object(missing),
                ]),
            ),
            Ok(SceneCommandOutcome::NoChange)
        ));
        assert_eq!(world.objects().len(), 2);

        assert!(matches!(
            apply_scene_command(
                &mut world,
                SceneCommand::DeleteSceneItems(vec![
                    SceneSelection::Object(first),
                    SceneSelection::Object(second),
                ]),
            ),
            Ok(SceneCommandOutcome::Applied(None))
        ));
        assert!(world.objects().is_empty());
    }

    #[test]
    fn deleting_one_model_part_keeps_the_rest_of_its_subtree() {
        let mut world = World::new();
        let root = world.add_model_group("Model", PathBuf::from("model.glb"), Transform::default());
        let node = world.add_empty_node("Node", Transform::default());
        world.set_model_group_parent(node, Some(root)).unwrap();
        let selected = world
            .add_group_object(
                root,
                RenderObject::new(Transform::default(), MESH_CUBE, MATERIAL_DEFAULT),
            )
            .unwrap();
        let remaining = world
            .add_group_object(
                root,
                RenderObject::new(
                    Transform::from_translation(Vec3::X),
                    MESH_CUBE,
                    MATERIAL_DEFAULT,
                ),
            )
            .unwrap();

        assert!(matches!(
            apply_scene_command(
                &mut world,
                SceneCommand::DeleteSceneItems(vec![SceneSelection::Part(selected)]),
            ),
            Ok(SceneCommandOutcome::Applied(None))
        ));
        assert!(world.get_object(selected).is_none());
        assert!(world.get_object(remaining).is_some());
        assert!(world.model_group(root).is_some());
        assert!(world.model_group(node).is_some());
    }

    #[test]
    fn deleting_a_part_during_gltf_animation_does_not_restore_it() {
        use crate::camera::Camera;
        use crate::engine::Engine;

        let model_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets")
            .join("models")
            .join("Verity.glb");
        let animation_model = crate::asset::gltf::GltfModelData::load(&model_path)
            .unwrap()
            .into_loaded(0, 0)
            .unwrap();
        let animation = animation_model.animations[0].clone();
        let node_hierarchy = animation_model.node_hierarchy.clone();
        let instance = animation_model.instances.first().unwrap();
        let node_index = instance.node_index;
        let object_name = instance.name.clone();
        let mesh_id = instance.mesh_id;
        let material_id = instance.material_id;
        let skin_matrices = instance.skin_matrices.clone();
        let morph_weights = instance.morph_weights.clone();
        let morph_target_names = instance.morph_target_names.clone();

        let mut world = World::new();
        let root = world.add_model_group("Animated", model_path.clone(), Transform::default());
        let node_ids = create_gltf_node_groups(&mut world, root, &node_hierarchy).unwrap();
        let object_id = world
            .add_group_object(
                root,
                RenderObject::new(node_hierarchy[node_index].transform, mesh_id, material_id)
                    .with_name(object_name)
                    .with_skin_matrices(skin_matrices)
                    .with_morph_weights(morph_weights)
                    .with_morph_target_names(morph_target_names)
                    .with_asset_source(model_path.clone(), 0),
            )
            .unwrap();
        world
            .set_object_parent_node(object_id, Some(node_ids[node_index]))
            .unwrap();
        let second_object = world
            .add_group_object(root, world.get_object(object_id).unwrap().clone())
            .unwrap();
        world
            .set_object_parent_node(second_object, Some(node_ids[node_index]))
            .unwrap();
        let group = world.model_group_mut(root).unwrap();
        group.animation_clips = vec![ModelAnimationClip {
            name: animation.name,
            duration: animation.duration,
        }];
        group.animation = Some(ModelAnimationPlayback {
            playing: true,
            ..ModelAnimationPlayback::default()
        });

        let mut engine = Engine::new(
            world,
            Camera {
                eye: Vec3::new(0.0, 2.0, 6.0),
                yaw: -90.0_f32.to_radians(),
                pitch: 0.0,
                up: Vec3::Y,
                aspect: 16.0 / 9.0,
            },
        );
        engine.register_animation_model(model_path, animation_model);
        let dt = animation.duration * 0.25;
        engine.advance_animations(dt);
        engine.update_gltf_animations();
        let time_before_delete = engine
            .world()
            .model_group(root)
            .unwrap()
            .animation
            .unwrap()
            .time;

        assert!(matches!(
            apply_scene_command(
                engine.world_mut(),
                SceneCommand::DeleteSceneItems(vec![SceneSelection::Part(object_id)]),
            ),
            Ok(SceneCommandOutcome::Applied(None))
        ));
        engine.advance_animations(dt);
        engine.update_gltf_animations();

        assert!(engine.world().get_object(object_id).is_none());
        assert!(engine.world().get_object(second_object).is_some());
        assert!(engine.world().model_group(root).is_some());
        let playback = engine.world().model_group(root).unwrap().animation.unwrap();
        assert!(playback.playing);
        assert!(playback.time > time_before_delete);
    }

    #[test]
    fn deleting_a_playing_model_preserves_animation_in_undo_and_redo_snapshots() {
        use crate::camera::Camera;
        use crate::engine::Engine;

        let mut world = World::new();
        let root = world.add_model_group(
            "Animated",
            PathBuf::from("animated.glb"),
            Transform::default(),
        );
        let node = world.add_empty_node("Animated node", Transform::default());
        world.set_model_group_parent(node, Some(root)).unwrap();
        let group = world.model_group_mut(root).unwrap();
        group.animation_clips = vec![ModelAnimationClip {
            name: "Walk".to_owned(),
            duration: 1.0,
        }];
        group.animation = Some(ModelAnimationPlayback {
            playing: true,
            ..ModelAnimationPlayback::default()
        });
        let first = world
            .add_group_object(
                root,
                RenderObject::new(Transform::default(), MESH_CUBE, MATERIAL_DEFAULT),
            )
            .unwrap();
        let second = world
            .add_group_object(
                root,
                RenderObject::new(
                    Transform::from_translation(Vec3::X),
                    MESH_CUBE,
                    MATERIAL_DEFAULT,
                ),
            )
            .unwrap();
        let camera = Camera {
            eye: Vec3::new(0.0, 0.0, 5.0),
            yaw: -90.0_f32.to_radians(),
            pitch: 0.0,
            up: Vec3::Y,
            aspect: 16.0 / 9.0,
        };
        let mut engine = Engine::new(world, camera);
        engine.advance_animations(0.25);
        assert_eq!(
            engine
                .world()
                .model_group(root)
                .unwrap()
                .animation
                .unwrap()
                .time,
            0.25
        );
        let undo_snapshot = engine.world().clone();

        assert!(matches!(
            apply_scene_command(
                engine.world_mut(),
                SceneCommand::DeleteSceneItems(vec![
                    SceneSelection::Part(first),
                    SceneSelection::Part(second),
                ]),
            ),
            Ok(SceneCommandOutcome::Applied(None))
        ));
        let redo_snapshot = engine.world().clone();
        engine.update_gltf_animations();
        engine.advance_animations(0.25);
        assert!(engine.world().model_group(root).is_none());
        assert!(engine.world().model_group(node).is_none());
        assert!(engine.world().get_object(first).is_none());
        assert!(engine.world().get_object(second).is_none());

        assert!(matches!(
            apply_scene_command(
                engine.world_mut(),
                SceneCommand::RestoreWorld(Box::new(undo_snapshot)),
            ),
            Ok(SceneCommandOutcome::AppliedWithoutUndo)
        ));
        let playback = engine.world().model_group(root).unwrap().animation.unwrap();
        assert!(playback.playing);
        assert_eq!(playback.time, 0.25);
        assert!(engine.world().get_object(first).is_some());
        assert!(engine.world().get_object(second).is_some());

        assert!(matches!(
            apply_scene_command(
                engine.world_mut(),
                SceneCommand::RestoreWorld(Box::new(redo_snapshot)),
            ),
            Ok(SceneCommandOutcome::AppliedWithoutUndo)
        ));
        engine.advance_animations(0.25);
        engine.update_gltf_animations();
        assert!(engine.world().model_group(root).is_none());
        assert!(engine.world().get_object(first).is_none());
        assert!(engine.world().get_object(second).is_none());
    }

    #[test]
    fn scene_edit_commands_apply_as_one_selection_preserving_batch() {
        let mut world = World::new();
        let object_id = world.add_object(
            RenderObject::new(Transform::default(), MESH_CUBE, MATERIAL_DEFAULT)
                .with_name("Before")
                .with_morph_weights(vec![0.0]),
        );
        let group_id = world.add_empty_node("Animated", Transform::default());
        world.model_group_mut(group_id).unwrap().animation =
            Some(ModelAnimationPlayback::default());
        let playback = ModelAnimationPlayback {
            playing: true,
            ..ModelAnimationPlayback::default()
        };

        assert!(matches!(
            apply_scene_command(
                &mut world,
                SceneCommand::Edit(vec![
                    SceneEdit::SetName(SceneSelection::Object(object_id), "After".to_owned()),
                    SceneEdit::SetTransform(
                        SceneSelection::Object(object_id),
                        Transform::from_translation(Vec3::X),
                    ),
                    SceneEdit::SetMorphWeights(object_id, vec![0.75]),
                    SceneEdit::SetAnimationPlayback(group_id, playback),
                ]),
            ),
            Ok(SceneCommandOutcome::AppliedPreservingSelection)
        ));
        let object = world.get_object(object_id).unwrap();
        assert_eq!(object.name, "After");
        assert_eq!(object.transform.position, Vec3::X);
        assert_eq!(object.morph_weights(), &[0.75]);
        assert_eq!(
            world.model_group(group_id).unwrap().animation,
            Some(playback)
        );
    }

    #[test]
    fn failed_scene_edit_batch_does_not_apply_partial_changes() {
        let mut world = World::new();
        let object_id = world.add_object(
            RenderObject::new(Transform::default(), MESH_CUBE, MATERIAL_DEFAULT)
                .with_name("Before"),
        );
        let group_id = world.add_empty_node("Group", Transform::default());

        assert!(
            apply_scene_command(
                &mut world,
                SceneCommand::Edit(vec![
                    SceneEdit::SetName(SceneSelection::Object(object_id), "After".to_owned()),
                    SceneEdit::ReparentModelGroup(group_id, Some(ModelGroupId(usize::MAX))),
                ]),
            )
            .is_err()
        );
        assert_eq!(world.get_object(object_id).unwrap().name, "Before");
        assert_eq!(world.model_group_parent(group_id), None);
    }

    #[test]
    fn failed_non_structural_scene_edit_batch_is_atomic() {
        let mut world = World::new();
        let object_id = world.add_object(
            RenderObject::new(Transform::default(), MESH_CUBE, MATERIAL_DEFAULT)
                .with_name("Before"),
        );
        let missing_id = ObjectId(usize::MAX);

        assert_eq!(
            apply_scene_command(
                &mut world,
                SceneCommand::Edit(vec![
                    SceneEdit::SetName(SceneSelection::Object(object_id), "After".to_owned(),),
                    SceneEdit::SetTransform(
                        SceneSelection::Object(missing_id),
                        Transform::from_translation(Vec3::X),
                    ),
                ]),
            )
            .err()
            .unwrap(),
            "Scene object no longer exists"
        );
        assert_eq!(world.get_object(object_id).unwrap().name, "Before");
        let transform = &world.get_object(object_id).unwrap().transform;
        assert_eq!(transform.position, Vec3::ZERO);
        assert_eq!(transform.rotation, Transform::default().rotation);
        assert_eq!(transform.scale, Transform::default().scale);
    }

    #[test]
    fn multiple_transform_edit_batch_matches_clone_based_application() {
        let mut world = World::new();
        let first = world.add_object(
            RenderObject::new(Transform::default(), MESH_CUBE, MATERIAL_DEFAULT).with_name("First"),
        );
        let second = world.add_object(
            RenderObject::new(
                Transform::from_translation(Vec3::X),
                MESH_CUBE,
                MATERIAL_DEFAULT,
            )
            .with_name("Second"),
        );
        let edits = vec![SceneEdit::SetMultipleTransforms(vec![
            (first, Transform::from_translation(Vec3::new(0.0, 1.0, 0.0))),
            (
                second,
                Transform::from_translation(Vec3::new(1.0, 1.0, 0.0)),
            ),
        ])];

        let mut expected = world.clone();
        for edit in &edits {
            edit.apply(&mut expected).unwrap();
        }

        assert!(matches!(
            apply_scene_command(&mut world, SceneCommand::Edit(edits)),
            Ok(SceneCommandOutcome::AppliedPreservingSelection)
        ));
        for object_id in [first, second] {
            let actual = &world.get_object(object_id).unwrap().transform;
            let expected = &expected.get_object(object_id).unwrap().transform;
            assert_eq!(actual.position, expected.position);
            assert_eq!(actual.rotation, expected.rotation);
            assert_eq!(actual.scale, expected.scale);
        }
    }

    #[test]
    fn scene_edit_batch_with_reparent_preserves_existing_behavior() {
        let mut world = World::new();
        let object_id = world.add_object(
            RenderObject::new(Transform::default(), MESH_CUBE, MATERIAL_DEFAULT)
                .with_name("Before"),
        );
        let parent = world.add_empty_node(
            "Parent",
            Transform::from_translation(Vec3::new(2.0, 0.0, 0.0)),
        );
        let child = world.add_empty_node(
            "Child",
            Transform::from_translation(Vec3::new(0.0, 1.0, 0.0)),
        );
        let edits = vec![
            SceneEdit::SetName(SceneSelection::Object(object_id), "After".to_owned()),
            SceneEdit::ReparentModelGroup(child, Some(parent)),
        ];
        let original_child_world = world.model_group_world_matrix(child);

        let mut expected = world.clone();
        for edit in &edits {
            edit.apply(&mut expected).unwrap();
        }

        assert!(matches!(
            apply_scene_command(&mut world, SceneCommand::Edit(edits)),
            Ok(SceneCommandOutcome::AppliedPreservingSelection)
        ));
        assert_eq!(world.get_object(object_id).unwrap().name, "After");
        assert_eq!(world.model_group_parent(child), Some(parent));
        assert_eq!(
            world.model_group(child).unwrap().transform.position,
            expected.model_group(child).unwrap().transform.position
        );
        assert_eq!(world.model_group_world_matrix(child), original_child_world);
    }

    #[test]
    fn morph_weight_edit_rejects_a_mismatched_target_count() {
        let mut world = World::new();
        let object_id = world.add_object(
            RenderObject::new(Transform::default(), MESH_CUBE, MATERIAL_DEFAULT)
                .with_morph_weights(vec![0.0]),
        );
        let edit = SceneEdit::SetMorphWeights(object_id, vec![0.25, 0.75]);

        assert_eq!(
            edit.validate(&world).unwrap_err(),
            "Scene object morph weight count does not match its morph targets"
        );
        assert_eq!(
            edit.apply(&mut world).unwrap_err(),
            "Scene object morph weight count does not match its morph targets"
        );
        assert_eq!(world.get_object(object_id).unwrap().morph_weights(), &[0.0]);
    }

    #[test]
    fn animation_time_command_is_runtime_only() {
        let mut world = World::new();
        let group_id = world.add_empty_node("Animated", Transform::default());
        world.model_group_mut(group_id).unwrap().animation =
            Some(ModelAnimationPlayback::default());

        assert!(matches!(
            apply_scene_command(&mut world, SceneCommand::SetAnimationTime(group_id, 0.5)),
            Ok(SceneCommandOutcome::AppliedRuntimeOnly)
        ));
        assert_eq!(
            world.model_group(group_id).unwrap().animation.unwrap().time,
            0.5
        );
    }

    #[test]
    fn restore_world_command_replaces_scene_without_recording_another_edit() {
        let mut world = World::new();
        world.add_object(RenderObject::new(
            Transform::default(),
            MESH_CUBE,
            MATERIAL_DEFAULT,
        ));
        let mut restored = World::new();
        let restored_id = restored.add_object(
            RenderObject::new(
                Transform::from_translation(Vec3::X),
                MESH_CUBE,
                MATERIAL_DEFAULT,
            )
            .with_name("Restored"),
        );

        assert!(matches!(
            apply_scene_command(&mut world, SceneCommand::RestoreWorld(Box::new(restored))),
            Ok(SceneCommandOutcome::AppliedWithoutUndo)
        ));
        assert_eq!(world.objects().len(), 1);
        assert_eq!(world.get_object(restored_id).unwrap().name, "Restored");
        assert_eq!(
            world.get_object(restored_id).unwrap().transform.position,
            Vec3::X
        );
    }

    #[test]
    fn set_local_lights_scene_command_applies_panel_changes() {
        let mut world = World::new();
        let lights = vec![LocalLight::point("Point Light 1", [0.0, 0.0, 0.0])];
        let result = apply_scene_command(&mut world, SceneCommand::SetLocalLights(lights.clone()));

        assert!(matches!(
            result,
            Ok(SceneCommandOutcome::AppliedWithoutUndo)
        ));
        assert_eq!(world.local_lights(), lights);
    }

    #[test]
    fn benchmark_arguments_accept_scene_and_fixed_window_size() {
        let config = BenchmarkConfig::from_args(
            [
                "--benchmark-scene".to_owned(),
                "assets/scenes/test.bse-scene".to_owned(),
                "--benchmark-size".to_owned(),
                "1920x1080".to_owned(),
                "--benchmark-render-scale".to_owned(),
                "0.5".to_owned(),
                "--benchmark-shadows".to_owned(),
                "--benchmark-shadow-pcf-samples".to_owned(),
                "4".to_owned(),
                "--benchmark-msaa-samples".to_owned(),
                "4".to_owned(),
                "--benchmark-fullscreen".to_owned(),
            ]
            .into_iter(),
        )
        .unwrap()
        .unwrap();

        assert_eq!(
            config.scene_path,
            PathBuf::from("assets/scenes/test.bse-scene")
        );
        assert_eq!(config.object_count, None);
        assert_eq!(config.runs, 1);
        assert_eq!(config.width, 1920);
        assert_eq!(config.height, 1080);
        assert_eq!(config.render_scale, Some(0.5));
        assert_eq!(config.shadows_enabled, Some(true));
        assert_eq!(config.shadow_pcf_samples, Some(4));
        assert_eq!(config.msaa_samples, Some(4));
        assert!(config.fullscreen);
    }

    #[test]
    fn benchmark_arguments_can_disable_shadows() {
        let config = BenchmarkConfig::from_args(["--benchmark-no-shadows".to_owned()].into_iter())
            .unwrap()
            .unwrap();

        assert_eq!(config.shadows_enabled, Some(false));
    }

    #[test]
    fn benchmark_arguments_accept_default_scene() {
        let config = BenchmarkConfig::from_args(["--benchmark".to_owned()].into_iter())
            .unwrap()
            .unwrap();

        assert_eq!(config.width, 1280);
        assert_eq!(config.height, 720);
        assert_eq!(config.object_count, None);
        assert_eq!(config.runs, 1);
        assert_eq!(config.render_scale, None);
        assert_eq!(config.shadows_enabled, None);
        assert_eq!(config.shadow_pcf_samples, None);
        assert_eq!(config.msaa_samples, None);
        assert!(!config.fullscreen);
        assert_eq!(
            config.scene_path.file_name().and_then(|name| name.to_str()),
            Some("benchmark.bse-scene")
        );
    }

    #[test]
    fn benchmark_arguments_reject_out_of_range_render_scale() {
        let result = BenchmarkConfig::from_args(
            ["--benchmark-render-scale".to_owned(), "0.25".to_owned()].into_iter(),
        );

        assert!(result.is_err());
    }

    #[test]
    fn benchmark_arguments_accept_fixed_object_counts_and_multiple_runs() {
        let config = BenchmarkConfig::from_args(
            [
                "--benchmark-objects".to_owned(),
                "10000".to_owned(),
                "--benchmark-runs".to_owned(),
                "3".to_owned(),
            ]
            .into_iter(),
        )
        .unwrap()
        .unwrap();

        assert_eq!(config.object_count, Some(10_000));
        assert_eq!(config.runs, 3);
    }

    #[test]
    fn benchmark_arguments_reject_unsupported_object_counts_and_run_counts() {
        for arguments in [
            vec!["--benchmark-objects".to_owned(), "5000".to_owned()],
            vec!["--benchmark-runs".to_owned(), "0".to_owned()],
            vec!["--benchmark-runs".to_owned(), "11".to_owned()],
            vec![
                "--benchmark-objects".to_owned(),
                "1000".to_owned(),
                "--benchmark-scene".to_owned(),
                "scene.bse-scene".to_owned(),
            ],
        ] {
            assert!(BenchmarkConfig::from_args(arguments.into_iter()).is_err());
        }
    }

    #[test]
    fn synthetic_benchmark_worlds_have_the_requested_population() {
        for object_count in [1_000, 10_000, 100_000] {
            let world = build_object_benchmark_world(object_count);
            assert_eq!(world.objects().len(), object_count);
        }
    }

    #[test]
    fn benchmark_arguments_reject_unsupported_shadow_pcf_samples() {
        let result = BenchmarkConfig::from_args(
            ["--benchmark-shadow-pcf-samples".to_owned(), "6".to_owned()].into_iter(),
        );

        assert!(result.is_err());
    }

    #[test]
    fn benchmark_arguments_reject_unsupported_msaa_samples() {
        let result = BenchmarkConfig::from_args(
            ["--benchmark-msaa-samples".to_owned(), "3".to_owned()].into_iter(),
        );

        assert!(result.is_err());
    }

    #[test]
    fn keyboard_controller_maps_keys_and_release_to_configured_clips() {
        let settings = AnimationKeyboardControl {
            enabled: true,
            idle_clip_index: 2,
            walk_clip_index: 1,
            run_clip_index: 0,
        };

        assert_eq!(
            animation_controller_target_clip(settings, false, false, false),
            None
        );
        assert_eq!(
            animation_controller_target_clip(settings, true, false, false),
            Some(1)
        );
        assert_eq!(
            animation_controller_target_clip(settings, false, true, false),
            Some(0)
        );
        assert_eq!(
            animation_controller_target_clip(settings, false, false, true),
            Some(2)
        );
        assert_eq!(
            animation_controller_target_clip(settings, true, true, false),
            Some(0)
        );
    }

    #[test]
    fn animation_updates_imported_node_transforms() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets")
            .join("models")
            .join("Verity.glb");
        let mut model = crate::asset::gltf::GltfModelData::load(&path)
            .unwrap()
            .into_loaded(0, 0)
            .unwrap();
        let animation = model.animations[0].clone();
        let node_hierarchy = model.node_hierarchy.clone();
        let mut world = World::new();
        let model_group = world.add_model_group("Model", path.clone(), Transform::default());
        let node_ids = create_gltf_node_groups(&mut world, model_group, &node_hierarchy).unwrap();

        let animation_time = animation.duration * 0.5;
        if let Some(group) = world.model_group_mut(model_group) {
            group.animation_clips = vec![ModelAnimationClip {
                name: animation.name,
                duration: animation.duration,
            }];
            group.animation = Some(ModelAnimationPlayback {
                time: animation_time,
                playing: false,
                ..ModelAnimationPlayback::default()
            });
        }

        let mut expected = Vec::new();
        model
            .sample_animation_with_nodes_into(0, animation_time, &mut Vec::new(), &mut expected)
            .unwrap();
        assert!(expected.iter().any(|(index, transform)| {
            let base = node_hierarchy[*index].transform.to_matrix();
            !base.abs_diff_eq(transform.to_matrix(), 1e-5)
        }));

        let mut engine = crate::engine::Engine::new(
            world.clone(),
            crate::camera::Camera {
                eye: Vec3::new(0.0, 2.0, 6.0),
                yaw: -90.0_f32.to_radians(),
                pitch: 0.0,
                up: Vec3::Y,
                aspect: 16.0 / 9.0,
            },
        );
        engine.register_animation_model(path, model);
        engine.update_gltf_animations();
        world = engine.world().clone();

        for &(node_index, expected_transform) in &expected {
            let actual = world.model_group(node_ids[node_index]).unwrap();
            assert!(
                actual
                    .transform
                    .to_matrix()
                    .abs_diff_eq(expected_transform.to_matrix(), 1e-5)
            );
        }

        let edited_node = expected[0].0;
        let edited_transform = Transform::from_translation(Vec3::splat(3.0));
        engine
            .world_mut()
            .model_group_mut(node_ids[edited_node])
            .unwrap()
            .transform = edited_transform;
        engine.update_gltf_animations();
        world = engine.world().clone();
        assert!(
            world
                .model_group(node_ids[edited_node])
                .unwrap()
                .transform
                .to_matrix()
                .abs_diff_eq(edited_transform.to_matrix(), 1e-5)
        );
    }
}
