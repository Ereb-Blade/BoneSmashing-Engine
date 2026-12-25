use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use glam::Vec3;

use crate::asset::gltf::{
    AnimationClipSample, GltfNodeInfo, GltfPrimitiveInstance, LoadedGltfModel,
};
use crate::asset::{MaterialParams, ParsedAsset, parse_asset};
use crate::camera::Camera;
use crate::input::{GameplayAction, Input};
use crate::io_jobs::{IoJobId, IoJobKind, IoJobPoll, IoJobQueue};
use crate::math::Transform;
use crate::render_settings::RendererSettings;
use crate::renderer::assets::LoadedAsset;
use crate::scene::{
    AnimationKeyboardControl, LoadedScene, ModelAnimationClip, ModelAnimationPlayback,
    ModelAnimationTransition, ModelGroupId, ObjectId, RenderObject, SceneFile, World, load_scene,
};

const FIXED_UPDATE_STEP: f64 = 1.0 / 60.0;
const MAX_FRAME_DELTA: f64 = 0.1;

pub trait FrameSimulation {
    fn update(&mut self, world: &mut World, input: &Input, dt: f32) -> Option<Vec3>;

    fn handle_action(&mut self, action: GameplayAction);

    fn attach_player_model(
        &mut self,
        world: &mut World,
        group_id: ModelGroupId,
    ) -> Result<(), String>;

    fn update_camera(&mut self, camera: &mut Camera, target: Vec3, input: &Input);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineIoJobStatus {
    Idle,
    Loading,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SimulationMode {
    Editing,
    Playing,
    Paused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AnimationSampleState {
    clip_index: usize,
    time_bits: u32,
    transition: Option<(usize, u32, u32)>,
}

fn animation_sample_state(playback: ModelAnimationPlayback) -> AnimationSampleState {
    let transition = playback.transition.map(|transition| {
        (
            transition.from_clip_index,
            transition.from_time.to_bits(),
            ModelAnimationTransition::progress(transition).to_bits(),
        )
    });
    AnimationSampleState {
        clip_index: playback.clip_index,
        time_bits: playback.time.to_bits(),
        transition,
    }
}

pub struct Engine {
    world: World,
    camera: Camera,
    simulation_mode: SimulationMode,
    frame_simulation: Option<Box<dyn FrameSimulation>>,
    frame_simulation_target: Option<Vec3>,
    io_jobs: IoJobQueue,
    animation_models: HashMap<PathBuf, LoadedGltfModel>,
    sampled_animations: HashMap<ModelGroupId, AnimationSampleState>,
    animated_instances: Vec<GltfPrimitiveInstance>,
    animated_node_transforms: Vec<(usize, Transform)>,
    update_accumulator: f64,
    fixed_step_count: u64,
}

impl Engine {
    pub fn new(world: World, camera: Camera) -> Self {
        Self {
            world,
            camera,
            simulation_mode: SimulationMode::Editing,
            frame_simulation: None,
            frame_simulation_target: None,
            io_jobs: IoJobQueue::default(),
            animation_models: HashMap::new(),
            sampled_animations: HashMap::new(),
            animated_instances: Vec::new(),
            animated_node_transforms: Vec::new(),
            update_accumulator: 0.0,
            fixed_step_count: 0,
        }
    }

    pub fn world(&self) -> &World {
        &self.world
    }

    pub fn world_mut(&mut self) -> &mut World {
        &mut self.world
    }

    pub fn drain_world_events(&mut self) -> Vec<crate::scene::WorldEvent> {
        self.world.drain_events()
    }

    pub fn replace_world(&mut self, world: World) {
        let id_sequences = self.world.id_sequences();
        self.world = world;
        self.world.drain_events();
        self.world.preserve_id_sequences(id_sequences);
        self.update_accumulator = 0.0;
        self.frame_simulation_target = None;
        self.sampled_animations.clear();
        self.animated_instances.clear();
        self.animated_node_transforms.clear();
    }

    pub fn simulation_mode(&self) -> SimulationMode {
        self.simulation_mode
    }

    pub fn enter_play_mode(&mut self) {
        self.simulation_mode = SimulationMode::Playing;
        self.update_accumulator = 0.0;
        self.fixed_step_count = 0;
    }

    pub fn pause(&mut self) {
        if self.simulation_mode == SimulationMode::Playing {
            self.simulation_mode = SimulationMode::Paused;
        }
    }

    pub fn resume(&mut self) {
        if self.simulation_mode == SimulationMode::Paused {
            self.simulation_mode = SimulationMode::Playing;
        }
    }

    pub fn stop_play_mode(&mut self) {
        self.simulation_mode = SimulationMode::Editing;
        self.update_accumulator = 0.0;
        self.frame_simulation_target = None;
    }

    pub fn step_simulation(&mut self, input: &Input) {
        let _ = self.step_simulation_with_clock(input, None);
    }

    pub(crate) fn step_simulation_timed(&mut self, input: &Input) -> Duration {
        if self.simulation_mode != SimulationMode::Paused {
            return Duration::ZERO;
        }
        let timer_started = Instant::now();
        let mut now = || timer_started.elapsed();
        self.step_simulation_with_clock(input, Some(&mut now))
    }

    fn step_simulation_with_clock(
        &mut self,
        input: &Input,
        now: Option<&mut dyn FnMut() -> Duration>,
    ) -> Duration {
        if self.simulation_mode != SimulationMode::Paused {
            return Duration::ZERO;
        }
        let animation_cpu_time = self.step_fixed_update(FIXED_UPDATE_STEP as f32, input, now);
        self.fixed_step_count = self.fixed_step_count.saturating_add(1);
        animation_cpu_time
    }

    pub fn fixed_step_count(&self) -> u64 {
        self.fixed_step_count
    }

    fn step_fixed_update(
        &mut self,
        dt: f32,
        input: &Input,
        now: Option<&mut dyn FnMut() -> Duration>,
    ) -> Duration {
        if let Err(error) = self.world.update(dt) {
            eprintln!("Не удалось обновить физическое тело сцены: {error}");
        }
        self.frame_simulation_target = self
            .frame_simulation
            .as_mut()
            .and_then(|simulation| simulation.update(&mut self.world, input, dt));
        self.update_animations_with_clock(1, now)
    }

    pub fn set_frame_simulation(&mut self, simulation: Box<dyn FrameSimulation>) {
        self.frame_simulation = Some(simulation);
        self.frame_simulation_target = None;
    }

    pub fn clear_frame_simulation(&mut self) {
        self.frame_simulation = None;
        self.frame_simulation_target = None;
    }

    pub fn has_frame_simulation(&self) -> bool {
        self.frame_simulation.is_some()
    }

    pub fn handle_frame_action(&mut self, action: GameplayAction) {
        if let Some(simulation) = self.frame_simulation.as_mut() {
            simulation.handle_action(action);
        }
    }

    pub fn attach_frame_simulation_player_model(
        &mut self,
        group_id: ModelGroupId,
    ) -> Result<(), String> {
        let Some(simulation) = self.frame_simulation.as_mut() else {
            return Err("No frame simulation is active".to_owned());
        };
        simulation.attach_player_model(&mut self.world, group_id)
    }

    pub fn update_frame_simulation_camera(&mut self, input: &Input) {
        if let (Some(simulation), Some(target)) =
            (self.frame_simulation.as_mut(), self.frame_simulation_target)
        {
            simulation.update_camera(&mut self.camera, target, input);
        }
    }

    pub fn register_animation_model(&mut self, path: PathBuf, model: LoadedGltfModel) {
        self.animation_models.insert(path, model);
        self.sampled_animations.clear();
    }

    pub fn replace_animation_models(
        &mut self,
        animation_models: HashMap<PathBuf, LoadedGltfModel>,
    ) {
        self.animation_models = animation_models;
        self.sampled_animations.clear();
        self.animated_instances.clear();
        self.animated_node_transforms.clear();
    }

    pub fn add_object(&mut self, object: RenderObject) -> ObjectId {
        self.world.add_object(object)
    }

    pub fn remove_object(&mut self, id: ObjectId) -> Option<RenderObject> {
        self.world.remove_object(id)
    }

    pub fn add_empty_node(
        &mut self,
        name: impl Into<String>,
        transform: Transform,
    ) -> ModelGroupId {
        self.world.add_empty_node(name, transform)
    }

    pub fn remove_model_group(
        &mut self,
        id: ModelGroupId,
    ) -> Option<crate::scene::world::ModelGroup> {
        self.world.remove_model_group(id)
    }

    pub fn set_object_transform(
        &mut self,
        id: ObjectId,
        transform: Transform,
    ) -> Result<(), String> {
        let object = self
            .world
            .get_object_mut(id)
            .ok_or_else(|| "Scene object no longer exists".to_owned())?;
        object.transform = transform;
        Ok(())
    }

    pub fn set_model_group_transform(
        &mut self,
        id: ModelGroupId,
        transform: Transform,
    ) -> Result<(), String> {
        let group = self
            .world
            .model_group_mut(id)
            .ok_or_else(|| "Model group no longer exists".to_owned())?;
        group.transform = transform;
        Ok(())
    }

    pub fn reparent_model_group(
        &mut self,
        id: ModelGroupId,
        parent: Option<ModelGroupId>,
    ) -> Result<(), String> {
        self.world.reparent_model_group_preserving_world(id, parent)
    }

    pub fn camera(&self) -> &Camera {
        &self.camera
    }

    pub fn camera_mut(&mut self) -> &mut Camera {
        &mut self.camera
    }

    pub fn set_camera(&mut self, camera: Camera) {
        self.camera = camera;
    }

    pub fn set_camera_position(&mut self, position: glam::Vec3) {
        self.camera.eye = position;
    }

    pub fn set_camera_orientation(&mut self, yaw: f32, pitch: f32) {
        self.camera.yaw = yaw;
        self.camera.pitch = pitch;
    }

    pub fn set_camera_aspect(&mut self, aspect: f32) {
        if aspect.is_finite() && aspect > 0.0 {
            self.camera.aspect = aspect;
        }
    }

    pub fn import_loaded_asset(
        &mut self,
        path: &Path,
        loaded: LoadedAsset,
    ) -> Result<(String, ModelGroupId), String> {
        let position = self.camera.eye
            + Vec3::new(
                self.camera.yaw.cos() * self.camera.pitch.cos(),
                self.camera.pitch.sin(),
                self.camera.yaw.sin() * self.camera.pitch.cos(),
            )
            .normalize()
                * 4.0;

        match loaded {
            LoadedAsset::Gltf(model) => {
                let count = model.instances.len();
                let name = path
                    .file_stem()
                    .and_then(|name| name.to_str())
                    .unwrap_or("Model");
                let group = self.world.add_model_group(
                    name,
                    path.to_path_buf(),
                    Transform::from_translation(position),
                );
                let node_ids =
                    create_gltf_node_groups(&mut self.world, group, &model.node_hierarchy)?;
                if !model.animations.is_empty()
                    && let Some(group) = self.world.model_group_mut(group)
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
                    let object_id = self
                        .world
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
                    self.world
                        .set_object_parent_node(object_id, Some(node_id))
                        .map_err(|error| {
                            format!("Could not attach model part to its glTF node: {error}")
                        })?;
                }
                self.register_animation_model(path.to_path_buf(), *model);
                Ok((format!("Imported {count} model parts"), group))
            }
            LoadedAsset::Obj(model) => {
                let name = path
                    .file_stem()
                    .and_then(|name| name.to_str())
                    .unwrap_or("Model");
                let group = self.world.add_model_group(
                    name,
                    path.to_path_buf(),
                    Transform::from_translation(position),
                );
                let count = model.instances.len();
                for (instance_index, instance) in model.instances.into_iter().enumerate() {
                    self.world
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

    pub fn load_asset(&mut self, path: &Path) -> Result<ParsedAsset, String> {
        parse_asset(path)
    }

    pub fn load_scene(&mut self, path: &Path) -> Result<LoadedScene, String> {
        load_scene(path)
    }

    pub fn start_asset_import(&mut self, path: &Path) -> Result<IoJobId, String> {
        self.io_jobs
            .start_asset_import(path.to_path_buf())
            .map_err(|error| format!("Could not start model import: {error}"))
    }

    pub fn start_scene_load(&mut self, path: &Path) -> Result<IoJobId, String> {
        self.io_jobs
            .start_scene_load(path.to_path_buf())
            .map_err(|error| format!("Could not start scene loading: {error}"))
    }

    pub fn poll_io_job(&mut self) -> IoJobPoll {
        self.io_jobs.poll()
    }

    pub fn io_job_status(&self, kind: IoJobKind) -> EngineIoJobStatus {
        if self.io_jobs.is_busy_kind(kind) {
            EngineIoJobStatus::Loading
        } else {
            EngineIoJobStatus::Idle
        }
    }

    pub fn is_io_busy(&self) -> bool {
        self.io_jobs.is_busy()
    }

    pub fn cancel_io_job(&mut self, id: IoJobId) {
        self.io_jobs.cancel_job(id);
    }

    pub fn cancel_all_io_jobs(&mut self) {
        self.io_jobs.cancel();
    }

    pub fn save_scene(&self, path: &Path, file: &SceneFile) -> Result<(), String> {
        file.write(path)
    }

    pub fn save_world_scene(
        &self,
        path: &Path,
        renderer_settings: RendererSettings,
        environment_path: Option<&Path>,
        material_params: &[MaterialParams],
    ) -> Result<(), String> {
        let mut file = SceneFile::from_world(&self.world, path)?;
        file.capture_editor_state(
            &self.world,
            path,
            &self.camera,
            renderer_settings,
            environment_path,
            material_params,
        )?;
        file.write(path)
    }

    pub fn apply_loaded_scene(
        &mut self,
        world: World,
        file: &SceneFile,
        animation_models: HashMap<PathBuf, LoadedGltfModel>,
    ) {
        self.replace_world(world);
        self.replace_animation_models(animation_models);
        if let Some(camera) = &file.camera {
            camera.apply_to(&mut self.camera);
        }
    }

    pub fn set_animation_playback(
        &mut self,
        group_id: ModelGroupId,
        playback: ModelAnimationPlayback,
    ) -> Result<(), String> {
        let group = self
            .world
            .model_group_mut(group_id)
            .ok_or_else(|| "Model group no longer exists".to_owned())?;
        if group.animation.is_none() {
            return Err("Model group has no animation playback".to_owned());
        }
        group.animation = Some(playback);
        Ok(())
    }

    pub fn play_animation(&mut self, group_id: ModelGroupId) -> Result<(), String> {
        self.update_animation_playback(group_id, |playback| playback.playing = true)
    }

    pub fn pause_animation(&mut self, group_id: ModelGroupId) -> Result<(), String> {
        self.update_animation_playback(group_id, |playback| playback.playing = false)
    }

    pub fn restart_animation(&mut self, group_id: ModelGroupId) -> Result<(), String> {
        self.update_animation_playback(group_id, |playback| playback.time = 0.0)
    }

    pub fn set_animation_time(&mut self, group_id: ModelGroupId, time: f32) -> Result<(), String> {
        if !time.is_finite() || time < 0.0 {
            return Err("Animation time must be a finite non-negative value".to_owned());
        }
        self.update_animation_playback(group_id, |playback| playback.time = time)
    }

    fn update_animation_playback(
        &mut self,
        group_id: ModelGroupId,
        update: impl FnOnce(&mut ModelAnimationPlayback),
    ) -> Result<(), String> {
        let playback = self
            .world
            .model_group_mut(group_id)
            .and_then(|group| group.animation.as_mut())
            .ok_or_else(|| "Model group has no animation playback".to_owned())?;
        update(playback);
        Ok(())
    }

    pub fn advance_animations(&mut self, dt: f32) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        let group_ids = self.world.model_group_ids().to_vec();
        for group_id in group_ids {
            if !self.world.is_model_group_active(group_id) {
                continue;
            }
            let Some(group) = self.world.model_group_mut(group_id) else {
                continue;
            };
            let Some(mut playback) = group.animation else {
                continue;
            };
            advance_animation_playback(&mut playback, &group.animation_clips, dt);
            group.animation = Some(playback);
        }
    }

    /// Advances playback for the editor preview without entering play mode.
    pub fn advance_editor_animations(&mut self, dt: f32) {
        self.advance_animations(dt);
        self.update_gltf_animations();
    }

    pub fn tick(&mut self, dt: f32) {
        let input = Input::new();
        self.tick_with_input(dt, &input);
    }

    pub fn tick_with_input(&mut self, dt: f32, input: &Input) {
        let _ = self.tick_with_input_with_clock(dt, input, None);
    }

    pub(crate) fn tick_with_input_timed(&mut self, dt: f32, input: &Input) -> Duration {
        if self.simulation_mode != SimulationMode::Playing {
            return Duration::ZERO;
        }
        let timer_started = Instant::now();
        let mut now = || timer_started.elapsed();
        self.tick_with_input_with_clock(dt, input, Some(&mut now))
    }

    fn tick_with_input_with_clock(
        &mut self,
        dt: f32,
        input: &Input,
        now: Option<&mut dyn FnMut() -> Duration>,
    ) -> Duration {
        if self.simulation_mode != SimulationMode::Playing {
            return Duration::ZERO;
        }
        let mut fixed_updates = 0;
        if dt.is_finite() && dt > 0.0 {
            self.update_accumulator += f64::from(dt).min(MAX_FRAME_DELTA);
            while self.update_accumulator >= FIXED_UPDATE_STEP {
                if let Err(error) = self.world.update(FIXED_UPDATE_STEP as f32) {
                    eprintln!("Не удалось обновить физическое тело сцены: {error}");
                }
                self.update_accumulator -= FIXED_UPDATE_STEP;
                fixed_updates += 1;
            }
        }
        self.frame_simulation_target = self
            .frame_simulation
            .as_mut()
            .and_then(|simulation| simulation.update(&mut self.world, input, dt));
        self.update_animations_with_clock(fixed_updates, now)
    }

    fn update_animations_with_clock(
        &mut self,
        fixed_updates: u32,
        mut now: Option<&mut dyn FnMut() -> Duration>,
    ) -> Duration {
        let mut animation_cpu_time = Duration::ZERO;
        // Advance clips only after the simulation has reacted to this frame's actions.
        for _ in 0..fixed_updates {
            if let Some(now) = now.as_deref_mut() {
                let started = now();
                self.advance_animations(FIXED_UPDATE_STEP as f32);
                animation_cpu_time += now().saturating_sub(started);
            } else {
                self.advance_animations(FIXED_UPDATE_STEP as f32);
            }
        }
        if let Some(now) = now {
            let started = now();
            self.update_gltf_animations();
            animation_cpu_time += now().saturating_sub(started);
        } else {
            self.update_gltf_animations();
        }
        animation_cpu_time
    }

    pub fn update_gltf_animations(&mut self) {
        self.sampled_animations
            .retain(|group_id, _| self.world.model_group(*group_id).is_some());
        let group_ids = self.world.model_group_ids().to_vec();
        for group_id in group_ids {
            if !self.world.is_model_group_active(group_id) {
                continue;
            }
            let Some((path, clip_index, time, transition, animation_state, should_sample)) = ({
                let Some(group) = self.world.model_group_mut(group_id) else {
                    continue;
                };
                let Some(path) = group.source_path.clone() else {
                    continue;
                };
                let Some(playback) = group.animation.as_mut() else {
                    continue;
                };
                if group.animation_clips.get(playback.clip_index).is_none() {
                    playback.playing = false;
                    playback.transition = None;
                    continue;
                }
                let transition = playback.transition.map(|transition| {
                    (
                        transition.from_clip_index,
                        transition.from_time,
                        ModelAnimationTransition::progress(transition),
                    )
                });
                let animation_state = animation_sample_state(*playback);
                let should_sample = playback.playing
                    || transition.is_some()
                    || self.sampled_animations.get(&group_id) != Some(&animation_state);
                Some((
                    path,
                    playback.clip_index,
                    playback.time,
                    transition,
                    animation_state,
                    should_sample,
                ))
            }) else {
                continue;
            };
            if !should_sample {
                continue;
            }
            let Some(model) = self.animation_models.get_mut(&path) else {
                if let Some(group) = self.world.model_group_mut(group_id)
                    && let Some(playback) = group.animation.as_mut()
                {
                    playback.playing = false;
                }
                continue;
            };
            self.animated_instances.clear();
            self.animated_node_transforms.clear();
            let sample_result = if let Some((from_clip_index, from_time, weight)) = transition {
                model.sample_blended_animations_with_nodes_into(
                    AnimationClipSample {
                        clip_index: from_clip_index,
                        time: from_time,
                    },
                    AnimationClipSample { clip_index, time },
                    weight,
                    &mut self.animated_instances,
                    &mut self.animated_node_transforms,
                )
            } else {
                model.sample_animation_with_nodes_into(
                    clip_index,
                    time,
                    &mut self.animated_instances,
                    &mut self.animated_node_transforms,
                )
            };
            if let Err(error) = sample_result {
                eprintln!("Could not sample animation for {}: {error}", path.display());
                let failed_state = if let Some(group) = self.world.model_group_mut(group_id)
                    && let Some(playback) = group.animation.as_mut()
                {
                    playback.playing = false;
                    playback.transition = None;
                    Some(animation_sample_state(*playback))
                } else {
                    None
                };
                if let Some(failed_state) = failed_state {
                    self.sampled_animations.insert(group_id, failed_state);
                }
                continue;
            }
            self.sampled_animations.insert(group_id, animation_state);
            let node_groups = self.world.gltf_node_groups(group_id);
            for &(node_index, transform) in &self.animated_node_transforms {
                if let Some((_, node_id)) = node_groups
                    .iter()
                    .find(|(candidate_index, _)| *candidate_index == node_index)
                    && let Some(node) = self.world.model_group_mut(*node_id)
                {
                    node.transform = transform;
                }
            }
            let Some(group) = self.world.model_group(group_id) else {
                continue;
            };
            let object_ids = group.objects.clone();
            for object_id in object_ids {
                let instance_index = self
                    .world
                    .get_object(object_id)
                    .and_then(|object| object.asset_source())
                    .filter(|asset| asset.path == path)
                    .map(|asset| asset.instance_index);
                let Some(instance) =
                    instance_index.and_then(|index| self.animated_instances.get(index))
                else {
                    continue;
                };
                if let Some(object) = self.world.get_object_mut(object_id) {
                    object.set_skin_matrices(&instance.skin_matrices);
                    object.set_morph_weights(&instance.morph_weights);
                }
            }
        }
    }
}

fn advance_animation_playback(
    playback: &mut ModelAnimationPlayback,
    clips: &[ModelAnimationClip],
    dt: f32,
) {
    let Some(clip) = clips.get(playback.clip_index) else {
        playback.playing = false;
        playback.transition = None;
        return;
    };
    let was_playing = playback.playing;
    advance_clip_time(
        &mut playback.time,
        &mut playback.playing,
        playback.speed,
        playback.looping,
        clip.duration,
        dt,
    );

    let Some(mut transition) = playback.transition else {
        return;
    };
    if was_playing && let Some(from_clip) = clips.get(transition.from_clip_index) {
        let mut from_playing = true;
        advance_clip_time(
            &mut transition.from_time,
            &mut from_playing,
            playback.speed,
            playback.looping,
            from_clip.duration,
            dt,
        );
    }
    transition.elapsed = (transition.elapsed + dt).min(transition.duration);
    playback.transition = (transition.duration > 0.0 && transition.elapsed < transition.duration)
        .then_some(transition);
}

fn advance_clip_time(
    time: &mut f32,
    playing: &mut bool,
    speed: f32,
    looping: bool,
    duration: f32,
    dt: f32,
) {
    if !*playing {
        return;
    }
    if duration <= 0.0 {
        *time = 0.0;
        *playing = false;
        return;
    }
    *time += dt * speed;
    if *time >= duration {
        if looping {
            *time %= duration;
        } else {
            *time = duration;
            *playing = false;
        }
    }
}

pub(crate) fn create_gltf_node_groups(
    world: &mut World,
    model_group: ModelGroupId,
    nodes: &[GltfNodeInfo],
) -> Result<Vec<ModelGroupId>, String> {
    ensure_gltf_node_groups(world, model_group, nodes)
}

pub(crate) fn ensure_gltf_node_groups(
    world: &mut World,
    model_group: ModelGroupId,
    nodes: &[GltfNodeInfo],
) -> Result<Vec<ModelGroupId>, String> {
    let mut node_ids = vec![None; nodes.len()];
    let mut existing_nodes = vec![false; nodes.len()];
    for (node_index, node_id) in world.gltf_node_groups(model_group) {
        let Some(slot) = node_ids.get_mut(node_index) else {
            return Err(format!(
                "Scene model group references missing glTF node {node_index}"
            ));
        };
        if slot.replace(node_id).is_some() {
            return Err(format!(
                "Scene model group contains duplicate glTF node index {node_index}"
            ));
        }
        existing_nodes[node_index] = true;
    }

    for (index, node) in nodes.iter().enumerate() {
        if node_ids[index].is_none() {
            let id = world.add_empty_node(node.name.clone(), node.transform);
            world
                .set_gltf_node_index(id, Some(index))
                .map_err(|error| format!("Could not tag glTF node {index}: {error}"))?;
            node_ids[index] = Some(id);
        }
    }
    for (index, node) in nodes.iter().enumerate() {
        if existing_nodes[index] {
            continue;
        }
        let parent = match node.parent_index {
            Some(parent_index) => {
                node_ids
                    .get(parent_index)
                    .copied()
                    .flatten()
                    .ok_or_else(|| {
                        format!("glTF node {index} references missing parent {parent_index}")
                    })?
            }
            None => model_group,
        };
        let id = node_ids[index].expect("all glTF nodes were created");
        world
            .set_model_group_parent(id, Some(parent))
            .map_err(|error| format!("Could not build glTF node hierarchy: {error}"))?;
    }
    node_ids
        .into_iter()
        .map(|id| id.ok_or_else(|| "Could not create glTF node".to_owned()))
        .collect()
}

impl Default for Engine {
    fn default() -> Self {
        let camera = Camera {
            eye: glam::Vec3::new(0.0, 2.0, 6.0),
            yaw: -90.0_f32.to_radians(),
            pitch: 0.0,
            up: glam::Vec3::Y,
            aspect: 16.0 / 9.0,
        };
        Self::new(World::new(), camera)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{MATERIAL_DEFAULT, MESH_CUBE};
    use crate::renderer::assets::{LoadedObjInstance, LoadedObjModel};
    use glam::Quat;

    #[derive(Default)]
    struct TestFrameSimulation {
        actions: usize,
        target: Option<Vec3>,
    }

    impl FrameSimulation for TestFrameSimulation {
        fn update(&mut self, _world: &mut World, _input: &Input, _dt: f32) -> Option<Vec3> {
            self.target = Some(Vec3::new(1.0, 2.0, 3.0));
            self.target
        }

        fn handle_action(&mut self, _action: GameplayAction) {
            self.actions += 1;
        }

        fn attach_player_model(
            &mut self,
            _world: &mut World,
            _group_id: ModelGroupId,
        ) -> Result<(), String> {
            Ok(())
        }

        fn update_camera(&mut self, camera: &mut Camera, target: Vec3, _input: &Input) {
            camera.eye = target;
        }
    }

    fn test_engine() -> Engine {
        Engine::default()
    }

    #[test]
    fn engine_owns_frame_simulation_lifecycle() {
        let mut engine = test_engine();
        engine.set_frame_simulation(Box::new(TestFrameSimulation::default()));
        assert!(engine.has_frame_simulation());
        engine.handle_frame_action(GameplayAction::Jump);
        engine.enter_play_mode();
        engine.tick_with_input(1.0 / 60.0, &Input::new());
        engine.update_frame_simulation_camera(&Input::new());

        assert_eq!(engine.camera().eye, Vec3::new(1.0, 2.0, 3.0));
        engine.clear_frame_simulation();
    }

    #[test]
    fn simulation_modes_pause_and_step_fixed_updates() {
        let mut engine = test_engine();
        engine.set_frame_simulation(Box::new(TestFrameSimulation::default()));

        assert_eq!(engine.simulation_mode(), SimulationMode::Editing);
        engine.enter_play_mode();
        assert_eq!(engine.simulation_mode(), SimulationMode::Playing);
        engine.pause();
        assert_eq!(engine.simulation_mode(), SimulationMode::Paused);

        engine.tick_with_input(1.0 / 60.0, &Input::new());
        assert_eq!(engine.camera().eye, Vec3::new(0.0, 2.0, 6.0));

        engine.step_simulation(&Input::new());
        engine.update_frame_simulation_camera(&Input::new());
        assert_eq!(engine.camera().eye, Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(engine.fixed_step_count(), 1);

        engine.resume();
        assert_eq!(engine.simulation_mode(), SimulationMode::Playing);
        engine.stop_play_mode();
        assert_eq!(engine.simulation_mode(), SimulationMode::Editing);
        assert_eq!(engine.frame_simulation_target, None);
    }

    #[test]
    fn ecs_components_only_update_in_play_mode() {
        let mut engine = test_engine();
        let object = engine.world_mut().add_object(
            RenderObject::new(
                crate::math::Transform::default(),
                MESH_CUBE,
                crate::core::MATERIAL_DEFAULT,
            )
            .with_component(crate::scene::ObjectComponent::Spin {
                axis: [0.0, 1.0, 0.0],
                degrees_per_second: 60.0,
            }),
        );

        engine.tick_with_input(1.0 / 60.0, &Input::new());
        assert_eq!(
            engine
                .world()
                .get_object(object)
                .unwrap()
                .transform
                .rotation,
            Quat::IDENTITY
        );

        engine.enter_play_mode();
        engine.tick_with_input(1.0 / 60.0, &Input::new());
        assert_ne!(
            engine
                .world()
                .get_object(object)
                .unwrap()
                .transform
                .rotation,
            Quat::IDENTITY
        );

        let played_rotation = engine
            .world()
            .get_object(object)
            .unwrap()
            .transform
            .rotation;
        engine.pause();
        engine.tick_with_input(1.0 / 60.0, &Input::new());
        assert_eq!(
            engine
                .world()
                .get_object(object)
                .unwrap()
                .transform
                .rotation,
            played_rotation
        );

        engine.stop_play_mode();
        engine.tick_with_input(1.0 / 60.0, &Input::new());
        assert_eq!(
            engine
                .world()
                .get_object(object)
                .unwrap()
                .transform
                .rotation,
            played_rotation
        );
    }

    #[test]
    fn engine_import_loaded_obj_creates_runtime_model_group() {
        let mut engine = test_engine();
        let loaded = LoadedAsset::Obj(LoadedObjModel {
            instances: vec![LoadedObjInstance {
                name: "Cube".to_owned(),
                mesh_id: MESH_CUBE,
                material_id: MATERIAL_DEFAULT,
            }],
        });

        let (status, group_id) = engine
            .import_loaded_asset(Path::new("sample.obj"), loaded)
            .unwrap();

        assert_eq!(status, "Imported OBJ model (1 parts)");
        let group = engine.world().model_group(group_id).unwrap();
        assert_eq!(group.source_path.as_deref(), Some(Path::new("sample.obj")));
        assert_eq!(group.objects.len(), 1);
        assert_eq!(
            engine
                .world()
                .get_object(group.objects[0])
                .unwrap()
                .asset_source()
                .unwrap()
                .path,
            PathBuf::from("sample.obj")
        );
    }

    #[test]
    fn engine_scene_api_adds_and_removes_objects() {
        let mut engine = test_engine();
        let object_id = engine.add_object(RenderObject::new(
            Transform::default(),
            MESH_CUBE,
            MATERIAL_DEFAULT,
        ));
        assert!(engine.world().get_object(object_id).is_some());
        engine.remove_object(object_id).unwrap();
        assert!(engine.world().get_object(object_id).is_none());
    }

    #[test]
    fn engine_async_io_job_status_and_overlap() {
        let mut engine = test_engine();
        assert_eq!(
            engine.io_job_status(IoJobKind::AssetImport),
            EngineIoJobStatus::Idle
        );
        let asset_id = engine
            .start_asset_import(&std::env::temp_dir().join("missing-model.glb"))
            .unwrap();
        assert_eq!(
            engine.io_job_status(IoJobKind::AssetImport),
            EngineIoJobStatus::Loading
        );
        let scene_id = engine
            .start_scene_load(&std::env::temp_dir().join("missing-scene.json"))
            .unwrap();
        assert_eq!(
            engine.io_job_status(IoJobKind::SceneLoad),
            EngineIoJobStatus::Loading
        );
        engine.cancel_io_job(asset_id);
        assert_eq!(
            engine.io_job_status(IoJobKind::AssetImport),
            EngineIoJobStatus::Idle
        );
        engine.cancel_io_job(scene_id);
        assert_eq!(
            engine.io_job_status(IoJobKind::AssetImport),
            EngineIoJobStatus::Idle
        );
    }

    #[test]
    fn engine_camera_api_updates_position_orientation_and_aspect() {
        let mut engine = test_engine();
        engine.set_camera_position(glam::Vec3::new(1.0, 2.0, 3.0));
        engine.set_camera_orientation(0.25, -0.5);
        engine.set_camera_aspect(2.0);
        assert_eq!(engine.camera().eye, glam::Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(engine.camera().yaw, 0.25);
        assert_eq!(engine.camera().pitch, -0.5);
        assert_eq!(engine.camera().aspect, 2.0);
    }

    #[test]
    fn engine_mutable_access_applies_to_the_owned_runtime() {
        let mut engine = test_engine();
        let object_id = engine.add_object(RenderObject::new(
            Transform::default(),
            MESH_CUBE,
            MATERIAL_DEFAULT,
        ));
        engine
            .world_mut()
            .get_object_mut(object_id)
            .unwrap()
            .transform = Transform::from_translation(glam::Vec3::X);
        engine.camera_mut().eye = glam::Vec3::new(4.0, 5.0, 6.0);
        assert_eq!(
            engine
                .world()
                .get_object(object_id)
                .unwrap()
                .transform
                .position,
            glam::Vec3::X
        );
        assert_eq!(engine.camera().eye, glam::Vec3::new(4.0, 5.0, 6.0));
    }

    #[test]
    fn engine_animation_api_controls_playback() {
        let mut world = World::new();
        let group_id = world.add_empty_node("Animated", Transform::default());
        world.model_group_mut(group_id).unwrap().animation =
            Some(ModelAnimationPlayback::default());
        let mut engine = Engine::new(world, test_engine().camera);
        engine.play_animation(group_id).unwrap();
        assert!(
            engine
                .world()
                .model_group(group_id)
                .unwrap()
                .animation
                .unwrap()
                .playing
        );
        engine.pause_animation(group_id).unwrap();
        engine.set_animation_time(group_id, 0.25).unwrap();
        let playback = engine
            .world()
            .model_group(group_id)
            .unwrap()
            .animation
            .unwrap();
        assert!(!playback.playing);
        assert_eq!(playback.time, 0.25);
    }

    #[test]
    fn editor_animation_preview_advances_playback_without_play_mode() {
        let mut world = World::new();
        let group_id = world.add_empty_node("Animated", Transform::default());
        world.model_group_mut(group_id).unwrap().animation_clips = vec![ModelAnimationClip {
            name: "Idle".to_owned(),
            duration: 1.0,
        }];
        world.model_group_mut(group_id).unwrap().animation = Some(ModelAnimationPlayback {
            playing: true,
            looping: true,
            ..ModelAnimationPlayback::default()
        });
        let mut engine = Engine::new(world, test_engine().camera);
        assert_eq!(engine.simulation_mode(), SimulationMode::Editing);

        engine.advance_editor_animations(0.25);

        assert_eq!(engine.simulation_mode(), SimulationMode::Editing);
        let playback = engine
            .world()
            .model_group(group_id)
            .unwrap()
            .animation
            .unwrap();
        assert!(playback.playing);
        assert!((playback.time - 0.25).abs() < 1e-6);
    }

    #[test]
    fn engine_tick_advances_world_and_animation_runtime() {
        let mut world = World::new();
        let cube_id = world.add_object(RenderObject::new(
            Transform::default(),
            MESH_CUBE,
            MATERIAL_DEFAULT,
        ));
        world
            .set_object_components(
                cube_id,
                vec![crate::scene::ObjectComponent::Spin {
                    axis: [0.0, 1.0, 0.0],
                    degrees_per_second: 60.0,
                }],
            )
            .unwrap();
        let group_id = world.add_empty_node("Animated", Transform::default());
        world.model_group_mut(group_id).unwrap().animation_clips = vec![ModelAnimationClip {
            name: "Idle".to_owned(),
            duration: 1.0,
        }];
        world.model_group_mut(group_id).unwrap().animation = Some(ModelAnimationPlayback {
            playing: true,
            looping: false,
            ..ModelAnimationPlayback::default()
        });
        let mut engine = Engine::new(world, test_engine().camera);

        engine.enter_play_mode();
        engine.tick(0.1);

        let animation_time = engine
            .world()
            .model_group(group_id)
            .unwrap()
            .animation
            .unwrap()
            .time;
        assert!((animation_time - 0.1).abs() < 1e-6);
        assert_ne!(
            engine
                .world()
                .get_object(cube_id)
                .unwrap()
                .transform
                .rotation,
            glam::Quat::IDENTITY
        );
    }

    #[test]
    fn engine_animation_timing_sums_each_fixed_step_and_gltf_sampling() {
        let mut world = World::new();
        let group_id = world.add_empty_node("Animated", Transform::default());
        world.model_group_mut(group_id).unwrap().animation_clips = vec![ModelAnimationClip {
            name: "Idle".to_owned(),
            duration: 1.0,
        }];
        world.model_group_mut(group_id).unwrap().animation = Some(ModelAnimationPlayback {
            playing: true,
            looping: true,
            ..ModelAnimationPlayback::default()
        });
        let mut engine = Engine::new(world, test_engine().camera);
        engine.enter_play_mode();
        let mut fake_time = Duration::ZERO;
        let mut now = || {
            let now = fake_time;
            fake_time += Duration::from_millis(2);
            now
        };

        let animation_cpu_time =
            engine.tick_with_input_with_clock(0.1, &Input::new(), Some(&mut now));

        assert_eq!(animation_cpu_time, Duration::from_millis(14));
        let animation_time = engine
            .world()
            .model_group(group_id)
            .unwrap()
            .animation
            .unwrap()
            .time;
        assert!((animation_time - 0.1).abs() < 1e-6);
    }

    #[test]
    fn engine_animation_timing_is_zero_when_simulation_does_not_run() {
        let mut engine = Engine::default();
        let clock_calls = std::cell::Cell::new(0);
        let mut now = || {
            clock_calls.set(clock_calls.get() + 1);
            Duration::from_millis(clock_calls.get())
        };

        let animation_cpu_time =
            engine.tick_with_input_with_clock(0.1, &Input::new(), Some(&mut now));

        assert_eq!(animation_cpu_time, Duration::ZERO);
        assert_eq!(clock_calls.get(), 0);

        engine.enter_play_mode();
        engine.pause();
        let animation_cpu_time =
            engine.tick_with_input_with_clock(0.1, &Input::new(), Some(&mut now));

        assert_eq!(animation_cpu_time, Duration::ZERO);
        assert_eq!(clock_calls.get(), 0);
    }

    #[test]
    fn engine_animation_timing_includes_a_paused_single_step() {
        let mut world = World::new();
        let group_id = world.add_empty_node("Animated", Transform::default());
        world.model_group_mut(group_id).unwrap().animation_clips = vec![ModelAnimationClip {
            name: "Idle".to_owned(),
            duration: 1.0,
        }];
        world.model_group_mut(group_id).unwrap().animation = Some(ModelAnimationPlayback {
            playing: true,
            looping: true,
            ..ModelAnimationPlayback::default()
        });
        let mut engine = Engine::new(world, test_engine().camera);
        engine.enter_play_mode();
        engine.pause();
        let mut fake_time = Duration::ZERO;
        let mut now = || {
            let now = fake_time;
            fake_time += Duration::from_millis(2);
            now
        };

        let animation_cpu_time = engine.step_simulation_with_clock(&Input::new(), Some(&mut now));

        assert_eq!(animation_cpu_time, Duration::from_millis(4));
        assert_eq!(engine.fixed_step_count(), 1);
        let animation_time = engine
            .world()
            .model_group(group_id)
            .unwrap()
            .animation
            .unwrap()
            .time;
        assert!((animation_time - FIXED_UPDATE_STEP as f32).abs() < 1e-6);
    }

    #[test]
    fn engine_tick_is_consistent_across_frame_rates() {
        fn engine_with_moving_object() -> (Engine, ObjectId) {
            let mut world = World::new();
            let object_id = world.add_object(RenderObject::new(
                Transform::default(),
                MESH_CUBE,
                MATERIAL_DEFAULT,
            ));
            world
                .set_object_components(
                    object_id,
                    vec![crate::scene::ObjectComponent::MoveTo {
                        target_position: [5.0, 0.0, 0.0],
                        speed: 1.0,
                    }],
                )
                .unwrap();
            let mut engine = Engine::new(world, test_engine().camera);
            engine.enter_play_mode();
            (engine, object_id)
        }

        let (mut sixty_fps, sixty_fps_object) = engine_with_moving_object();
        let (mut thirty_fps, thirty_fps_object) = engine_with_moving_object();

        for _ in 0..30 {
            sixty_fps.tick(1.0 / 60.0);
        }
        for _ in 0..15 {
            thirty_fps.tick(1.0 / 30.0);
        }

        let sixty_fps_position = sixty_fps
            .world()
            .get_object(sixty_fps_object)
            .unwrap()
            .transform
            .position;
        let thirty_fps_position = thirty_fps
            .world()
            .get_object(thirty_fps_object)
            .unwrap()
            .transform
            .position;
        assert!(sixty_fps_position.distance(thirty_fps_position) < 1e-5);
    }

    #[test]
    fn engine_tick_limits_catch_up_after_a_long_frame() {
        let mut world = World::new();
        let object_id = world.add_object(RenderObject::new(
            Transform::default(),
            MESH_CUBE,
            MATERIAL_DEFAULT,
        ));
        world
            .set_object_components(
                object_id,
                vec![crate::scene::ObjectComponent::MoveTo {
                    target_position: [1.0, 0.0, 0.0],
                    speed: 1.0,
                }],
            )
            .unwrap();
        let mut engine = Engine::new(world, test_engine().camera);

        engine.enter_play_mode();
        engine.tick(1.0);

        let position = engine
            .world()
            .get_object(object_id)
            .unwrap()
            .transform
            .position;
        assert!((position.x - 0.1).abs() < 1e-5);
    }

    #[test]
    fn engine_animation_runtime_handles_crossfade() {
        let mut world = World::new();
        let group_id = world.add_empty_node("Animated", Transform::default());
        world.model_group_mut(group_id).unwrap().animation_clips = vec![
            ModelAnimationClip {
                name: "Idle".to_owned(),
                duration: 1.0,
            },
            ModelAnimationClip {
                name: "Run".to_owned(),
                duration: 1.0,
            },
        ];
        world.model_group_mut(group_id).unwrap().animation = Some(ModelAnimationPlayback {
            clip_index: 1,
            time: 0.8,
            playing: true,
            looping: false,
            transition: Some(crate::scene::ModelAnimationTransition {
                from_clip_index: 0,
                from_time: 0.2,
                elapsed: 0.0,
                duration: 0.5,
            }),
            ..ModelAnimationPlayback::default()
        });
        let mut engine = Engine::new(world, test_engine().camera);

        engine.advance_animations(0.25);
        let playback = engine
            .world()
            .model_group(group_id)
            .unwrap()
            .animation
            .unwrap();
        assert_eq!(playback.time, 1.0);
        assert_eq!(playback.transition.unwrap().from_time, 0.45);

        engine.advance_animations(0.25);
        let playback = engine
            .world()
            .model_group(group_id)
            .unwrap()
            .animation
            .unwrap();
        assert!(playback.transition.is_none());
    }
}
