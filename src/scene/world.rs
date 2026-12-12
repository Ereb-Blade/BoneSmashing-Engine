use glam::{Mat4, Vec3};

use crate::core::{MATERIAL_DEFAULT, MaterialId};
use crate::math::Transform;
use crate::scene::entity::{
    ObjectComponent, RenderObject, apply_components, validate_component_set,
};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ObjectId(pub usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ModelGroupId(pub usize);

pub const MAX_LOCAL_LIGHTS: usize = 16;
pub const MAX_LOCAL_SHADOW_SPOTLIGHTS: usize = 4;
pub const MAX_COMPONENTS_PER_ENTITY: usize = 32;

fn validate_components(components: &[ObjectComponent]) -> Result<(), String> {
    if components.len() > MAX_COMPONENTS_PER_ENTITY {
        return Err(format!(
            "An entity can have at most {MAX_COMPONENTS_PER_ENTITY} components"
        ));
    }
    for component in components {
        component.validate()?;
    }
    validate_component_set(components)
}

fn append_colliders(
    colliders: &mut Vec<crate::physics::Collider>,
    matrix: Mat4,
    components: &[ObjectComponent],
    material: MaterialId,
    entity_name: &str,
) -> Result<(), String> {
    let axis_x = matrix.x_axis.truncate();
    let axis_y = matrix.y_axis.truncate();
    let axis_z = matrix.z_axis.truncate();
    for component in components {
        let collider = match component {
            ObjectComponent::BoxCollider {
                center,
                half_extents,
            } => {
                let center = matrix.transform_point3(Vec3::from_array(*center));
                let local_half_extents = Vec3::from_array(*half_extents);
                let half_extents = Vec3::new(
                    axis_x.x.abs() * local_half_extents.x
                        + axis_y.x.abs() * local_half_extents.y
                        + axis_z.x.abs() * local_half_extents.z,
                    axis_x.y.abs() * local_half_extents.x
                        + axis_y.y.abs() * local_half_extents.y
                        + axis_z.y.abs() * local_half_extents.z,
                    axis_x.z.abs() * local_half_extents.x
                        + axis_y.z.abs() * local_half_extents.y
                        + axis_z.z.abs() * local_half_extents.z,
                );
                crate::physics::Collider::aabb(center, half_extents, material)
            }
            ObjectComponent::SphereCollider { center, radius } => {
                let center = matrix.transform_point3(Vec3::from_array(*center));
                let world_radius =
                    *radius * axis_x.length().max(axis_y.length()).max(axis_z.length());
                crate::physics::Collider::sphere(center, world_radius, material)
            }
            ObjectComponent::CapsuleCollider {
                center,
                radius,
                half_height,
            } => {
                let center = matrix.transform_point3(Vec3::from_array(*center));
                let vertical_axis = axis_y.normalize_or_zero();
                if vertical_axis.length_squared() <= f32::EPSILON
                    || vertical_axis.x.abs() > 1e-4
                    || vertical_axis.z.abs() > 1e-4
                {
                    return Err(format!(
                        "Capsule collider on '{entity_name}' must stay aligned to world vertical"
                    ));
                }
                let world_radius = *radius * axis_x.length().max(axis_z.length());
                let world_half_height = *half_height * axis_y.length();
                crate::physics::Collider::capsule(center, world_radius, world_half_height, material)
            }
            _ => continue,
        };
        if !collider.is_valid() {
            return Err(format!(
                "Collider on '{entity_name}' has an invalid world transform"
            ));
        }
        colliders.push(collider);
    }
    Ok(())
}

fn has_collider_component(components: &[ObjectComponent]) -> bool {
    components.iter().any(|component| {
        matches!(
            component,
            ObjectComponent::BoxCollider { .. }
                | ObjectComponent::SphereCollider { .. }
                | ObjectComponent::CapsuleCollider { .. }
        )
    })
}

fn step_scene_physics_body(
    transform: Transform,
    components: &[ObjectComponent],
    dt: f32,
    colliders: &[crate::physics::Collider],
) -> Result<PhysicsBodyStep, String> {
    if dt > 1.0 {
        return Err("PhysicsBody timestep must not exceed one second".to_owned());
    }
    let mut capsule = None;
    let mut body = None;
    for (index, component) in components.iter().enumerate() {
        match component {
            ObjectComponent::CapsuleCollider {
                center,
                radius,
                half_height,
            } => {
                if capsule.replace((*center, *radius, *half_height)).is_some() {
                    return Err("PhysicsBody requires exactly one CapsuleCollider".to_owned());
                }
            }
            ObjectComponent::PhysicsBody {
                velocity,
                gravity,
                grounded,
            } => {
                if body.is_some() {
                    return Err("An entity can have only one PhysicsBody".to_owned());
                }
                body = Some((index, *velocity, *gravity, *grounded));
            }
            _ => {}
        }
    }
    let (center, radius, capsule_half_height) =
        capsule.ok_or_else(|| "PhysicsBody requires exactly one CapsuleCollider".to_owned())?;
    let (body_index, velocity, gravity, grounded) =
        body.ok_or_else(|| "PhysicsBody component no longer exists".to_owned())?;
    let total_half_height = radius + capsule_half_height;
    let center = Vec3::from_array(center);
    if center.abs().max_element() > 1e-4 {
        return Err("PhysicsBody capsule must be centered on the entity origin".to_owned());
    }

    let previous_position = transform.position;
    let physics_step = crate::physics::step_character(
        crate::physics::CharacterPhysicsState {
            feet: previous_position - Vec3::Y * total_half_height,
            velocity: Vec3::from_array(velocity),
            grounded,
        },
        false,
        Vec3::from_array(velocity),
        dt,
        crate::physics::CharacterPhysicsConfig {
            jump_speed: 0.0,
            gravity,
            height: total_half_height * 2.0,
            half_width: radius,
            half_depth: radius,
            step_height: 0.3,
            head_skin: 1e-4,
        },
        colliders,
    );
    let mut next_transform = transform;
    next_transform.position = physics_step.feet + Vec3::Y * total_half_height;
    let next_velocity = physics_step.velocity.to_array();
    let next_grounded = physics_step.grounded;
    Ok(PhysicsBodyStep {
        transform: next_transform,
        body_component_index: body_index,
        velocity: next_velocity,
        gravity,
        grounded: next_grounded,
        changed: previous_position != next_transform.position
            || next_velocity != velocity
            || next_grounded != grounded,
    })
}

#[derive(Clone, Copy)]
struct PhysicsBodyStep {
    transform: Transform,
    body_component_index: usize,
    velocity: [f32; 3],
    gravity: f32,
    grounded: bool,
    changed: bool,
}

pub(crate) fn validate_physics_body_transform(transform: &Transform) -> Result<(), String> {
    let vertical_axis = transform.rotation * Vec3::Y;
    if !transform.scale.abs_diff_eq(Vec3::ONE, 1e-4)
        || vertical_axis.x.abs() > 1e-4
        || vertical_axis.z.abs() > 1e-4
    {
        return Err(
            "PhysicsBody requires unit scale and a world-vertical capsule orientation".to_owned(),
        );
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalLightKind {
    Point,
    Spot,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalLight {
    pub name: String,
    pub kind: LocalLightKind,
    pub enabled: bool,
    pub casts_shadows: bool,
    pub position: [f32; 3],
    pub direction: [f32; 3],
    pub color: [f32; 3],
    pub intensity: f32,
    pub range: f32,
    pub inner_cone_degrees: f32,
    pub outer_cone_degrees: f32,
    #[serde(skip)]
    parent: Option<ModelGroupId>,
}

impl LocalLight {
    pub fn parent(&self) -> Option<ModelGroupId> {
        self.parent
    }

    pub fn point(name: impl Into<String>, position: [f32; 3]) -> Self {
        Self {
            name: name.into(),
            kind: LocalLightKind::Point,
            enabled: true,
            casts_shadows: false,
            position,
            direction: [0.0, -1.0, 0.0],
            color: [1.0, 0.85, 0.65],
            intensity: 12.0,
            range: 8.0,
            inner_cone_degrees: 20.0,
            outer_cone_degrees: 30.0,
            parent: None,
        }
    }

    pub fn spot(name: impl Into<String>, position: [f32; 3], direction: [f32; 3]) -> Self {
        Self {
            kind: LocalLightKind::Spot,
            direction,
            ..Self::point(name, position)
        }
    }

    pub fn is_valid(&self) -> bool {
        let position = Vec3::from_array(self.position);
        let direction = Vec3::from_array(self.direction);
        self.name
            .chars()
            .any(|character| !character.is_whitespace())
            && position.is_finite()
            && direction.is_finite()
            && direction.length_squared() > f32::EPSILON
            && self
                .color
                .iter()
                .all(|component| component.is_finite() && (0.0..=1.0).contains(component))
            && (!self.casts_shadows
                || (self.kind == LocalLightKind::Spot && self.outer_cone_degrees > 0.0))
            && self.intensity.is_finite()
            && (0.0..=1000.0).contains(&self.intensity)
            && self.range.is_finite()
            && (0.1..=1000.0).contains(&self.range)
            && self.inner_cone_degrees.is_finite()
            && self.outer_cone_degrees.is_finite()
            && (0.0..=89.0).contains(&self.inner_cone_degrees)
            && (self.inner_cone_degrees..=89.0).contains(&self.outer_cone_degrees)
    }
}

#[derive(Clone, Debug)]
pub struct ModelGroup {
    pub name: String,
    pub transform: Transform,
    pub source_path: Option<PathBuf>,
    parent: Option<ModelGroupId>,
    gltf_node_index: Option<usize>,
    pub animation_clips: Vec<ModelAnimationClip>,
    pub animation: Option<ModelAnimationPlayback>,
    components: Vec<ObjectComponent>,
    pub(crate) objects: Vec<ObjectId>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModelAnimationClip {
    pub name: String,
    pub duration: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AnimationKeyboardControl {
    pub enabled: bool,
    pub idle_clip_index: usize,
    pub walk_clip_index: usize,
    pub run_clip_index: usize,
}

impl AnimationKeyboardControl {
    pub fn for_clips(clips: &[ModelAnimationClip]) -> Self {
        let find_named = |names: &[&str]| {
            clips.iter().position(|clip| {
                names
                    .iter()
                    .any(|name| clip.name.eq_ignore_ascii_case(name))
            })
        };
        let idle_clip_index = find_named(&["Survey", "Idle", "Stand", "Standing"]).unwrap_or(0);
        let walk_fallback = (0..clips.len())
            .find(|index| *index != idle_clip_index)
            .unwrap_or(idle_clip_index);
        let walk_clip_index = find_named(&["Walk", "Walking"]).unwrap_or(walk_fallback);
        let run_fallback = (0..clips.len())
            .find(|index| *index != idle_clip_index && *index != walk_clip_index)
            .unwrap_or(walk_clip_index);
        let run_clip_index = find_named(&["Run", "Running"]).unwrap_or(run_fallback);
        Self {
            enabled: false,
            idle_clip_index,
            walk_clip_index,
            run_clip_index,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModelAnimationTransition {
    pub from_clip_index: usize,
    pub from_time: f32,
    pub elapsed: f32,
    pub duration: f32,
}

impl ModelAnimationTransition {
    pub fn progress(self) -> f32 {
        if self.duration > 0.0 {
            (self.elapsed / self.duration).clamp(0.0, 1.0)
        } else {
            1.0
        }
    }
}

pub const DEFAULT_ANIMATION_CROSSFADE_SECONDS: f32 = 0.35;
pub const MAX_ANIMATION_CROSSFADE_SECONDS: f32 = 2.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModelAnimationPlayback {
    pub clip_index: usize,
    pub time: f32,
    pub speed: f32,
    pub looping: bool,
    pub playing: bool,
    pub crossfade_duration: f32,
    pub keyboard_control: AnimationKeyboardControl,
    pub transition: Option<ModelAnimationTransition>,
}

impl Default for ModelAnimationPlayback {
    fn default() -> Self {
        Self {
            clip_index: 0,
            time: 0.0,
            speed: 1.0,
            looping: true,
            playing: false,
            crossfade_duration: DEFAULT_ANIMATION_CROSSFADE_SECONDS,
            keyboard_control: AnimationKeyboardControl::default(),
            transition: None,
        }
    }
}

impl ModelAnimationPlayback {
    pub fn switch_to_clip(&mut self, clip_index: usize) -> bool {
        if self.clip_index == clip_index || self.transition.is_some() {
            return false;
        }
        let from_clip_index = self.clip_index;
        let from_time = self.time;
        self.clip_index = clip_index;
        self.time = 0.0;
        self.transition = (self.crossfade_duration > 0.0).then_some(ModelAnimationTransition {
            from_clip_index,
            from_time,
            elapsed: 0.0,
            duration: self.crossfade_duration,
        });
        true
    }
}

#[derive(Clone)]
pub struct World {
    local_lights: Vec<LocalLight>,
    objects: Vec<RenderObject>,
    object_ids: Vec<ObjectId>,
    object_indices: HashMap<ObjectId, usize>,
    occluder_objects: Vec<ObjectId>,
    next_object_id: usize,
    standalone_objects: Vec<ObjectId>,
    model_groups: Vec<ModelGroup>,
    model_group_ids: Vec<ModelGroupId>,
    model_group_indices: HashMap<ModelGroupId, usize>,
    next_model_group_id: usize,
    cached_local_group_matrices: RefCell<HashMap<ModelGroupId, glam::Mat4>>,
    cached_world_group_matrices: RefCell<HashMap<ModelGroupId, glam::Mat4>>,
    cached_local_object_matrices: RefCell<HashMap<ObjectId, glam::Mat4>>,
    cached_world_object_matrices: RefCell<HashMap<ObjectId, glam::Mat4>>,
    dirty_groups: RefCell<HashSet<ModelGroupId>>,
    dirty_objects: RefCell<HashSet<ObjectId>>,
    events: Vec<WorldEvent>,
    active_triggers: HashSet<(RaycastEntity, RaycastEntity)>,
    inactive_objects: HashSet<ObjectId>,
    inactive_model_groups: HashSet<ModelGroupId>,
    update_scratch: WorldUpdateScratch,
}

#[derive(Default)]
struct WorldUpdateScratch {
    group_transforms: HashMap<usize, Transform>,
    object_transforms: HashMap<usize, Transform>,
    next_dirty_groups: HashSet<ModelGroupId>,
    next_dirty_objects: HashSet<ObjectId>,
    group_body_steps: Vec<(usize, PhysicsBodyStep)>,
    object_body_steps: Vec<(usize, PhysicsBodyStep)>,
    candidate_local_group_matrices: HashMap<ModelGroupId, glam::Mat4>,
    candidate_group_matrices: HashMap<ModelGroupId, glam::Mat4>,
    candidate_local_object_matrices: HashMap<ObjectId, glam::Mat4>,
    candidate_object_matrices: HashMap<ObjectId, glam::Mat4>,
    group_stack: Vec<ModelGroupId>,
    visited_groups: HashSet<ModelGroupId>,
    tracked_others: HashSet<RaycastEntity>,
    trigger_candidates: Vec<TriggerCandidate>,
    trigger_colliders: Vec<Vec<crate::physics::Collider>>,
    trigger_collider_count: usize,
    next_active_triggers: HashSet<(RaycastEntity, RaycastEntity)>,
    trigger_events: Vec<WorldEvent>,
    trigger_light_changes: Vec<(usize, bool)>,
    trigger_object_changes: Vec<(RaycastEntity, bool)>,
}

impl Clone for WorldUpdateScratch {
    fn clone(&self) -> Self {
        Self::default()
    }
}

struct TriggerCandidate {
    entity: RaycastEntity,
    collider_index: usize,
    is_trigger: bool,
    is_active: bool,
}

impl WorldUpdateScratch {
    fn reset(&mut self) {
        self.group_transforms.clear();
        self.object_transforms.clear();
        self.next_dirty_groups.clear();
        self.next_dirty_objects.clear();
        self.group_body_steps.clear();
        self.object_body_steps.clear();
        self.candidate_local_group_matrices.clear();
        self.candidate_group_matrices.clear();
        self.candidate_local_object_matrices.clear();
        self.candidate_object_matrices.clear();
        self.group_stack.clear();
        self.visited_groups.clear();
        self.tracked_others.clear();
        self.trigger_candidates.clear();
        for colliders in &mut self.trigger_colliders {
            colliders.clear();
        }
        self.trigger_collider_count = 0;
        self.next_active_triggers.clear();
        self.trigger_events.clear();
        self.trigger_light_changes.clear();
        self.trigger_object_changes.clear();
    }

    fn trigger_collider_buffer(&mut self) -> usize {
        let index = self.trigger_collider_count;
        self.trigger_collider_count += 1;
        if index == self.trigger_colliders.len() {
            self.trigger_colliders.push(Vec::new());
        }
        index
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorldEvent {
    ObjectSpawned(ObjectId),
    ObjectRemoved(ObjectId),
    ObjectComponentsChanged(ObjectId),
    ModelGroupSpawned(ModelGroupId),
    ModelGroupRemoved(ModelGroupId),
    ModelGroupComponentsChanged(ModelGroupId),
    TriggerEntered {
        trigger: RaycastEntity,
        other: RaycastEntity,
    },
    TriggerStayed {
        trigger: RaycastEntity,
        other: RaycastEntity,
    },
    TriggerExited {
        trigger: RaycastEntity,
        other: RaycastEntity,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RaycastEntity {
    Object(ObjectId),
    ModelGroup(ModelGroupId),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorldRaycastHit {
    pub entity: RaycastEntity,
    pub distance: f32,
    pub point: glam::Vec3,
    pub normal: glam::Vec3,
}

impl Default for World {
    fn default() -> Self {
        Self::new()
    }
}

impl World {
    fn prepare_trigger_update(&self, scratch: &mut WorldUpdateScratch) -> Result<(), String> {
        scratch
            .tracked_others
            .extend(self.active_triggers.iter().map(|(_, other)| *other));
        for &group_id in self.model_group_ids() {
            let entity = RaycastEntity::ModelGroup(group_id);
            let is_active = self.is_model_group_active(group_id);
            if !is_active && !scratch.tracked_others.contains(&entity) {
                continue;
            }
            let Some(group) = self.model_group(group_id) else {
                continue;
            };
            let is_trigger = is_active
                && group
                    .components
                    .iter()
                    .any(|component| matches!(component, ObjectComponent::Trigger));
            if !is_trigger && !has_collider_component(&group.components) {
                self.staged_model_group_world_matrix(group_id, scratch);
                continue;
            }
            let collider_index = scratch.trigger_collider_buffer();
            let matrix = self.staged_model_group_world_matrix(group_id, scratch);
            append_colliders(
                &mut scratch.trigger_colliders[collider_index],
                matrix,
                &group.components,
                MATERIAL_DEFAULT,
                &group.name,
            )?;
            if is_trigger || !scratch.trigger_colliders[collider_index].is_empty() {
                scratch.trigger_candidates.push(TriggerCandidate {
                    entity,
                    collider_index,
                    is_trigger,
                    is_active,
                });
            }
        }

        for (index, object) in self.objects.iter().enumerate() {
            let object_id = self.object_ids[index];
            let entity = RaycastEntity::Object(object_id);
            let is_active = self.is_object_active(object_id);
            if !is_active && !scratch.tracked_others.contains(&entity) {
                continue;
            }
            let is_trigger = is_active
                && object
                    .components()
                    .iter()
                    .any(|component| matches!(component, ObjectComponent::Trigger));
            if !is_trigger && !has_collider_component(object.components()) {
                self.staged_group_model_matrix_for_id(object_id, scratch);
                continue;
            }
            let collider_index = scratch.trigger_collider_buffer();
            let matrix = self
                .staged_group_model_matrix_for_id(object_id, scratch)
                .unwrap_or_else(|| object.model_matrix());
            append_colliders(
                &mut scratch.trigger_colliders[collider_index],
                matrix,
                object.components(),
                object.material_id,
                &object.name,
            )?;
            if is_trigger || !scratch.trigger_colliders[collider_index].is_empty() {
                scratch.trigger_candidates.push(TriggerCandidate {
                    entity,
                    collider_index,
                    is_trigger,
                    is_active,
                });
            }
        }

        for trigger in &scratch.trigger_candidates {
            if !trigger.is_trigger {
                continue;
            }
            let trigger_colliders = &scratch.trigger_colliders[trigger.collider_index];
            for other in &scratch.trigger_candidates {
                if trigger.entity == other.entity {
                    continue;
                }
                let pair = (trigger.entity, other.entity);
                if !other.is_active && !self.active_triggers.contains(&pair) {
                    continue;
                }
                let other_colliders = &scratch.trigger_colliders[other.collider_index];
                let overlaps = trigger_colliders
                    .iter()
                    .any(|left| other_colliders.iter().any(|right| left.overlaps(right)));
                if !overlaps {
                    continue;
                }
                if self.active_triggers.contains(&pair) {
                    scratch.trigger_events.push(WorldEvent::TriggerStayed {
                        trigger: trigger.entity,
                        other: other.entity,
                    });
                } else {
                    scratch.trigger_events.push(WorldEvent::TriggerEntered {
                        trigger: trigger.entity,
                        other: other.entity,
                    });
                }
                scratch.next_active_triggers.insert(pair);
            }
        }

        for pair in self
            .active_triggers
            .difference(&scratch.next_active_triggers)
        {
            scratch.trigger_events.push(WorldEvent::TriggerExited {
                trigger: pair.0,
                other: pair.1,
            });
        }
        self.prepare_trigger_actions(scratch);
        Ok(())
    }

    fn commit_trigger_update(&mut self, scratch: &mut WorldUpdateScratch) {
        std::mem::swap(&mut self.active_triggers, &mut scratch.next_active_triggers);
        for &(index, enabled) in &scratch.trigger_light_changes {
            if let Some(light) = self.local_lights.get_mut(index) {
                light.enabled = enabled;
            }
        }
        for &(entity, active) in &scratch.trigger_object_changes {
            match entity {
                RaycastEntity::Object(id) => {
                    if active {
                        self.inactive_objects.remove(&id);
                    } else {
                        self.inactive_objects.insert(id);
                    }
                }
                RaycastEntity::ModelGroup(id) => {
                    if active {
                        self.inactive_model_groups.remove(&id);
                    } else {
                        self.inactive_model_groups.insert(id);
                    }
                }
            }
        }
        self.events.append(&mut scratch.trigger_events);
    }

    fn prepare_trigger_actions(&self, scratch: &mut WorldUpdateScratch) {
        for event in &scratch.trigger_events {
            let (trigger, entered) = match event {
                WorldEvent::TriggerEntered { trigger, .. } => (*trigger, true),
                WorldEvent::TriggerExited { trigger, .. } => (*trigger, false),
                _ => continue,
            };
            let Some(components) = (match trigger {
                RaycastEntity::Object(id) => self.get_object(id).map(RenderObject::components),
                RaycastEntity::ModelGroup(id) => self.model_group_components(id),
            }) else {
                continue;
            };
            for component in components {
                if let ObjectComponent::TriggerLightAction {
                    target_light_index,
                    target_light_name,
                    enabled_on_start: _,
                    enabled_on_enter,
                    enabled_on_exit,
                } = component
                {
                    let desired = if entered {
                        *enabled_on_enter
                    } else {
                        *enabled_on_exit
                    };
                    if let Some(index) =
                        self.resolve_local_light_index(*target_light_index, target_light_name)
                    {
                        scratch.trigger_light_changes.push((index, desired));
                    }
                }
            }
        }

        for event in &scratch.trigger_events {
            let (trigger, entered) = match event {
                WorldEvent::TriggerEntered { trigger, .. } => (*trigger, true),
                WorldEvent::TriggerExited { trigger, .. } => (*trigger, false),
                _ => continue,
            };
            let Some(components) = (match trigger {
                RaycastEntity::Object(id) => self.get_object(id).map(RenderObject::components),
                RaycastEntity::ModelGroup(id) => self.model_group_components(id),
            }) else {
                continue;
            };
            for component in components {
                if let ObjectComponent::TriggerObjectAction {
                    target_index,
                    target_name,
                    target_is_model_group,
                    active_on_enter,
                    active_on_exit,
                    ..
                } = component
                {
                    let active = if entered {
                        *active_on_enter
                    } else {
                        *active_on_exit
                    };
                    if *target_is_model_group {
                        if let Some(target) =
                            self.resolve_named_model_group(*target_index, target_name)
                            && trigger != RaycastEntity::ModelGroup(target)
                            && !self.trigger_is_within_model_group(trigger, target)
                        {
                            scratch
                                .trigger_object_changes
                                .push((RaycastEntity::ModelGroup(target), active));
                        }
                    } else if let Some(target) =
                        self.resolve_named_object(*target_index, target_name)
                        && trigger != RaycastEntity::Object(target)
                    {
                        scratch
                            .trigger_object_changes
                            .push((RaycastEntity::Object(target), active));
                    }
                }
            }
        }
    }

    pub(crate) fn initialize_trigger_actions(&mut self) {
        let mut initial_states = Vec::new();
        for id in self.object_ids.iter().copied() {
            if let Some(object) = self.get_object(id) {
                for component in object.components() {
                    if let ObjectComponent::TriggerLightAction {
                        target_light_index,
                        target_light_name,
                        enabled_on_start,
                        ..
                    } = component
                    {
                        initial_states.push((
                            *target_light_index,
                            target_light_name.clone(),
                            *enabled_on_start,
                        ));
                    }
                }
            }
        }
        for id in self.model_group_ids.iter().copied() {
            if let Some(components) = self.model_group_components(id) {
                for component in components {
                    if let ObjectComponent::TriggerLightAction {
                        target_light_index,
                        target_light_name,
                        enabled_on_start,
                        ..
                    } = component
                    {
                        initial_states.push((
                            *target_light_index,
                            target_light_name.clone(),
                            *enabled_on_start,
                        ));
                    }
                }
            }
        }
        for (target_index, target_name, enabled) in initial_states {
            self.set_local_light_enabled(target_index, &target_name, enabled);
        }

        let mut initial_object_states = Vec::new();
        for id in self.object_ids.iter().copied() {
            if let Some(object) = self.get_object(id) {
                for component in object.components() {
                    if let ObjectComponent::TriggerObjectAction {
                        target_index,
                        target_name,
                        target_is_model_group,
                        active_on_start,
                        ..
                    } = component
                    {
                        initial_object_states.push((
                            *target_index,
                            target_name.clone(),
                            *target_is_model_group,
                            *active_on_start,
                            Some(RaycastEntity::Object(id)),
                        ));
                    }
                }
            }
        }
        for id in self.model_group_ids.iter().copied() {
            if let Some(components) = self.model_group_components(id) {
                for component in components {
                    if let ObjectComponent::TriggerObjectAction {
                        target_index,
                        target_name,
                        target_is_model_group,
                        active_on_start,
                        ..
                    } = component
                    {
                        initial_object_states.push((
                            *target_index,
                            target_name.clone(),
                            *target_is_model_group,
                            *active_on_start,
                            Some(RaycastEntity::ModelGroup(id)),
                        ));
                    }
                }
            }
        }
        for (target_index, target_name, is_model_group, active, owner) in initial_object_states {
            if is_model_group {
                if let Some(target) = self.resolve_named_model_group(target_index, &target_name)
                    && owner != Some(RaycastEntity::ModelGroup(target))
                    && !owner.is_some_and(|owner| self.trigger_is_within_model_group(owner, target))
                {
                    if active {
                        self.inactive_model_groups.remove(&target);
                    } else {
                        self.inactive_model_groups.insert(target);
                    }
                }
            } else if let Some(target) = self.resolve_named_object(target_index, &target_name)
                && owner != Some(RaycastEntity::Object(target))
            {
                if active {
                    self.inactive_objects.remove(&target);
                } else {
                    self.inactive_objects.insert(target);
                }
            }
        }
    }

    fn set_local_light_enabled(&mut self, target_index: usize, target_name: &str, enabled: bool) {
        let resolved_index = self.resolve_local_light_index(target_index, target_name);
        if let Some(light) = resolved_index.and_then(|index| self.local_lights.get_mut(index)) {
            light.enabled = enabled;
        }
    }

    fn resolve_local_light_index(&self, target_index: usize, target_name: &str) -> Option<usize> {
        self.local_lights
            .get(target_index)
            .filter(|light| light.name == target_name)
            .map(|_| target_index)
            .or_else(|| {
                let mut matching = self
                    .local_lights
                    .iter()
                    .enumerate()
                    .filter(|(_, light)| light.name == target_name);
                let (index, _) = matching.next()?;
                matching.next().is_none().then_some(index)
            })
    }

    fn resolve_named_object(&self, target_index: usize, target_name: &str) -> Option<ObjectId> {
        self.object_id_at(target_index)
            .filter(|id| {
                self.get_object(*id)
                    .is_some_and(|object| object.name == target_name)
            })
            .or_else(|| {
                let mut matching = self
                    .objects
                    .iter()
                    .enumerate()
                    .filter(|(_, object)| object.name == target_name);
                let (index, _) = matching.next()?;
                matching.next().is_none().then(|| self.object_ids[index])
            })
    }

    fn resolve_named_model_group(
        &self,
        target_index: usize,
        target_name: &str,
    ) -> Option<ModelGroupId> {
        self.model_group_ids
            .get(target_index)
            .copied()
            .filter(|id| {
                self.model_group(*id)
                    .is_some_and(|group| group.source_path.is_some() && group.name == target_name)
            })
            .or_else(|| {
                let mut matching =
                    self.model_groups.iter().enumerate().filter(|(_, group)| {
                        group.source_path.is_some() && group.name == target_name
                    });
                let (index, _) = matching.next()?;
                matching
                    .next()
                    .is_none()
                    .then(|| self.model_group_ids[index])
            })
    }

    fn trigger_is_within_model_group(
        &self,
        trigger: RaycastEntity,
        model_group: ModelGroupId,
    ) -> bool {
        let trigger_group = match trigger {
            RaycastEntity::Object(id) => self
                .get_object(id)
                .and_then(|object| object.parent_node().or_else(|| object.model_group())),
            RaycastEntity::ModelGroup(id) => Some(id),
        };
        trigger_group
            .is_some_and(|trigger_group| self.group_is_descendant_of(trigger_group, model_group))
    }

    pub fn drain_events(&mut self) -> Vec<WorldEvent> {
        std::mem::take(&mut self.events)
    }

    pub fn query_objects(&self, required: &[crate::scene::ComponentKind]) -> Vec<ObjectId> {
        self.object_ids
            .iter()
            .copied()
            .filter(|id| {
                self.get_object(*id).is_some_and(|object| {
                    required.iter().all(|kind| {
                        object
                            .components()
                            .iter()
                            .any(|component| component.kind() == *kind)
                    })
                })
            })
            .collect()
    }

    pub fn query_model_groups(
        &self,
        required: &[crate::scene::ComponentKind],
    ) -> Vec<ModelGroupId> {
        self.model_group_ids
            .iter()
            .copied()
            .filter(|id| {
                self.model_group_components(*id).is_some_and(|components| {
                    required
                        .iter()
                        .all(|kind| components.iter().any(|component| component.kind() == *kind))
                })
            })
            .collect()
    }

    pub fn query_objects_mut(
        &mut self,
        required: &[crate::scene::ComponentKind],
        mut visit: impl FnMut(ObjectId, &mut RenderObject),
    ) {
        let ids = self.query_objects(required);
        for id in ids {
            let should_dirty = self.get_object(id).is_some();
            if should_dirty {
                if let Some(object) = self.get_object_mut(id) {
                    visit(id, object);
                }
                self.mark_object_dirty(id);
            }
        }
    }

    pub fn query_model_groups_mut(
        &mut self,
        required: &[crate::scene::ComponentKind],
        mut visit: impl FnMut(ModelGroupId, &mut ModelGroup),
    ) {
        let ids = self.query_model_groups(required);
        for id in ids {
            if let Some(group) = self.model_group_mut(id) {
                visit(id, group);
                self.mark_group_dirty(id);
            }
        }
    }

    pub fn new() -> Self {
        Self {
            local_lights: Vec::new(),
            objects: Vec::new(),
            object_ids: Vec::new(),
            object_indices: HashMap::new(),
            occluder_objects: Vec::new(),
            next_object_id: 0,
            standalone_objects: Vec::new(),
            model_groups: Vec::new(),
            model_group_ids: Vec::new(),
            model_group_indices: HashMap::new(),
            next_model_group_id: 0,
            cached_local_group_matrices: RefCell::new(HashMap::new()),
            cached_world_group_matrices: RefCell::new(HashMap::new()),
            cached_local_object_matrices: RefCell::new(HashMap::new()),
            cached_world_object_matrices: RefCell::new(HashMap::new()),
            dirty_groups: RefCell::new(HashSet::new()),
            dirty_objects: RefCell::new(HashSet::new()),
            events: Vec::new(),
            active_triggers: HashSet::new(),
            inactive_objects: HashSet::new(),
            inactive_model_groups: HashSet::new(),
            update_scratch: WorldUpdateScratch::default(),
        }
    }

    fn group_is_descendant_of(&self, group_id: ModelGroupId, root: ModelGroupId) -> bool {
        let mut current = Some(group_id);
        let mut visited = 0;
        while let Some(id) = current {
            if id == root {
                return true;
            }
            current = self.model_group_parent(id);
            visited += 1;
            if visited > self.model_groups.len() {
                return false;
            }
        }
        false
    }

    fn mark_group_dirty(&mut self, root: ModelGroupId) {
        let mut stack = vec![root];
        while let Some(group_id) = stack.pop() {
            self.dirty_groups.borrow_mut().insert(group_id);
            self.cached_world_group_matrices
                .borrow_mut()
                .remove(&group_id);
            let object_ids: Vec<_> = self
                .objects
                .iter()
                .enumerate()
                .filter_map(|(index, object)| {
                    let attached = object
                        .model_group()
                        .is_some_and(|owner| self.group_is_descendant_of(owner, group_id))
                        || object
                            .parent_node()
                            .is_some_and(|node| self.group_is_descendant_of(node, group_id));
                    attached.then(|| self.object_ids[index])
                })
                .collect();
            for object_id in object_ids {
                self.dirty_objects.borrow_mut().insert(object_id);
                self.cached_world_object_matrices
                    .borrow_mut()
                    .remove(&object_id);
            }
            for object_id in self
                .model_group(group_id)
                .map(|group| group.objects.clone())
                .unwrap_or_default()
            {
                self.dirty_objects.borrow_mut().insert(object_id);
                self.cached_world_object_matrices
                    .borrow_mut()
                    .remove(&object_id);
            }
            stack.extend(
                self.model_group_ids
                    .iter()
                    .copied()
                    .filter(|&candidate| self.model_group_parent(candidate) == Some(group_id)),
            );
        }
    }

    fn mark_object_dirty(&mut self, object_id: ObjectId) {
        self.dirty_objects.borrow_mut().insert(object_id);
        self.cached_world_object_matrices
            .borrow_mut()
            .remove(&object_id);
    }

    /// Чистый метод добавления объекта без привязки к анимациям
    pub fn add_object(&mut self, object: RenderObject) -> ObjectId {
        let id = self.push_object(object);
        self.standalone_objects.push(id);
        id
    }

    pub fn local_lights(&self) -> &[LocalLight] {
        &self.local_lights
    }

    pub fn local_light_mut(&mut self, index: usize) -> Option<&mut LocalLight> {
        self.local_lights.get_mut(index)
    }

    pub fn local_light_parent(&self, index: usize) -> Option<ModelGroupId> {
        self.local_lights.get(index).and_then(|light| light.parent)
    }

    pub fn local_light_world_position(&self, index: usize) -> Option<Vec3> {
        let light = self.local_lights.get(index)?;
        Some(self.light_world_position(light))
    }

    pub fn local_light_world_direction(&self, index: usize) -> Option<Vec3> {
        let light = self.local_lights.get(index)?;
        Some(self.light_world_direction(light))
    }

    fn light_parent_matrix(&self, light: &LocalLight) -> Mat4 {
        light
            .parent
            .map_or(Mat4::IDENTITY, |id| self.model_group_world_matrix(id))
    }

    fn light_world_position(&self, light: &LocalLight) -> Vec3 {
        self.light_parent_matrix(light)
            .transform_point3(Vec3::from_array(light.position))
    }

    fn light_world_direction(&self, light: &LocalLight) -> Vec3 {
        self.light_parent_matrix(light)
            .transform_vector3(Vec3::from_array(light.direction))
            .normalize_or_zero()
    }

    pub(crate) fn local_light_with_parent(
        &self,
        light: &LocalLight,
        parent: Option<ModelGroupId>,
    ) -> Result<LocalLight, String> {
        if light.parent == parent {
            return Ok(light.clone());
        }
        if parent.is_some_and(|id| self.model_group(id).is_none()) {
            return Err("Local light parent does not exist".to_owned());
        }

        let world_position = self.light_world_position(light);
        let world_direction = self.light_world_direction(light);
        let parent_matrix = parent.map_or(Mat4::IDENTITY, |id| self.model_group_world_matrix(id));
        let determinant = parent_matrix.determinant();
        if !determinant.is_finite() || determinant.abs() <= f32::EPSILON {
            return Err("Cannot attach a light to a parent with zero scale".to_owned());
        }

        let inverse_parent = parent_matrix.inverse();
        let local_position = inverse_parent.transform_point3(world_position);
        let local_direction = inverse_parent
            .transform_vector3(world_direction)
            .normalize_or_zero();
        if !local_position.is_finite()
            || !local_direction.is_finite()
            || local_direction.length_squared() <= f32::EPSILON
        {
            return Err("Could not preserve the local light's world transform".to_owned());
        }

        let mut updated = light.clone();
        updated.parent = parent;
        updated.position = local_position.to_array();
        updated.direction = local_direction.to_array();
        Ok(updated)
    }

    pub(crate) fn aim_light_at(&self, light: &mut LocalLight, target: Vec3) -> Result<(), String> {
        let position = self.light_world_position(light);
        let world_direction = (target - position).normalize_or_zero();
        if !world_direction.is_finite() || world_direction.length_squared() <= f32::EPSILON {
            return Err("The target is too close to the local light".to_owned());
        }
        let parent_matrix = self.light_parent_matrix(light);
        let determinant = parent_matrix.determinant();
        if !determinant.is_finite() || determinant.abs() <= f32::EPSILON {
            return Err("Cannot aim a light under a parent with zero scale".to_owned());
        }
        let local_direction = parent_matrix
            .inverse()
            .transform_vector3(world_direction)
            .normalize_or_zero();
        if !local_direction.is_finite() || local_direction.length_squared() <= f32::EPSILON {
            return Err("Could not aim the local light at the selected target".to_owned());
        }
        light.direction = local_direction.to_array();
        Ok(())
    }

    pub fn set_local_light_parent(
        &mut self,
        index: usize,
        parent: Option<ModelGroupId>,
    ) -> Result<(), String> {
        let light = self
            .local_lights
            .get(index)
            .ok_or_else(|| "Local light does not exist".to_owned())?;
        self.local_lights[index] = self.local_light_with_parent(light, parent)?;
        Ok(())
    }

    pub(crate) fn validate_local_light(&self, light: &LocalLight) -> Result<(), String> {
        if self.local_lights.len() >= MAX_LOCAL_LIGHTS {
            return Err(format!(
                "A scene can contain at most {MAX_LOCAL_LIGHTS} local lights"
            ));
        }
        if !light.is_valid() {
            return Err("Cannot add a local light with invalid settings".to_owned());
        }
        if light.casts_shadows
            && self
                .local_lights
                .iter()
                .filter(|light| light.casts_shadows)
                .count()
                >= MAX_LOCAL_SHADOW_SPOTLIGHTS
        {
            return Err(format!(
                "A scene can have at most {MAX_LOCAL_SHADOW_SPOTLIGHTS} local shadow-casting spotlights"
            ));
        }
        Ok(())
    }

    pub fn add_local_light(&mut self, light: LocalLight) -> Result<usize, String> {
        self.validate_local_light(&light)?;
        let index = self.local_lights.len();
        self.local_lights.push(light);
        Ok(index)
    }

    pub(crate) fn add_local_light_with_parent(
        &mut self,
        mut light: LocalLight,
        parent: Option<ModelGroupId>,
    ) -> Result<usize, String> {
        if parent.is_some_and(|id| self.model_group(id).is_none()) {
            return Err("Local light parent does not exist".to_owned());
        }
        light.parent = parent;
        self.add_local_light(light)
    }

    pub fn remove_local_light(&mut self, index: usize) -> Option<LocalLight> {
        (index < self.local_lights.len()).then(|| self.local_lights.remove(index))
    }

    pub fn duplicate_local_light(&mut self, index: usize) -> Option<usize> {
        let mut light = self.local_lights.get(index)?.clone();
        light.name = format!("{} Copy", light.name);
        light.position[0] += 0.5;
        light.casts_shadows = false;
        self.add_local_light(light).ok()
    }

    pub(crate) fn set_local_lights(&mut self, lights: Vec<LocalLight>) {
        self.local_lights = lights;
    }

    fn push_object(&mut self, object: RenderObject) -> ObjectId {
        let is_occluder = object.is_occluder();
        let id = ObjectId(self.next_object_id);
        self.next_object_id = self
            .next_object_id
            .checked_add(1)
            .expect("ObjectId space exhausted");
        self.object_indices.insert(id, self.objects.len());
        self.object_ids.push(id);
        self.objects.push(object);
        if is_occluder {
            self.occluder_objects.push(id);
        }
        self.mark_object_dirty(id);
        self.events.push(WorldEvent::ObjectSpawned(id));
        id
    }

    pub fn add_model_group(
        &mut self,
        name: impl Into<String>,
        source_path: PathBuf,
        transform: Transform,
    ) -> ModelGroupId {
        self.add_hierarchy_node(name.into(), Some(source_path), transform)
    }

    pub fn add_empty_node(
        &mut self,
        name: impl Into<String>,
        transform: Transform,
    ) -> ModelGroupId {
        self.add_hierarchy_node(name.into(), None, transform)
    }

    fn add_hierarchy_node(
        &mut self,
        name: String,
        source_path: Option<PathBuf>,
        transform: Transform,
    ) -> ModelGroupId {
        let id = ModelGroupId(self.next_model_group_id);
        self.next_model_group_id = self
            .next_model_group_id
            .checked_add(1)
            .expect("ModelGroupId space exhausted");
        self.model_group_indices.insert(id, self.model_groups.len());
        self.model_group_ids.push(id);
        self.model_groups.push(ModelGroup {
            name,
            transform,
            source_path,
            parent: None,
            gltf_node_index: None,
            animation_clips: Vec::new(),
            animation: None,
            components: Vec::new(),
            objects: Vec::new(),
        });
        self.mark_group_dirty(id);
        self.events.push(WorldEvent::ModelGroupSpawned(id));
        id
    }

    pub fn add_group_object(
        &mut self,
        group_id: ModelGroupId,
        mut object: RenderObject,
    ) -> Option<ObjectId> {
        let group_index = *self.model_group_indices.get(&group_id)?;
        let group = self.model_groups.get(group_index)?;
        group.source_path.as_ref()?;
        object.set_model_group(Some(group_id));
        let object_id = self.push_object(object);
        self.model_groups[group_index].objects.push(object_id);
        Some(object_id)
    }

    pub fn model_groups(&self) -> &[ModelGroup] {
        &self.model_groups
    }

    pub fn model_group_ids(&self) -> &[ModelGroupId] {
        &self.model_group_ids
    }

    pub fn model_group_index(&self, id: ModelGroupId) -> Option<usize> {
        self.model_group_indices.get(&id).copied()
    }

    pub fn model_group_parent(&self, id: ModelGroupId) -> Option<ModelGroupId> {
        self.model_group(id)?.parent
    }

    pub fn is_model_group_descendant_of(
        &self,
        group_id: ModelGroupId,
        ancestor_id: ModelGroupId,
    ) -> bool {
        self.group_is_descendant_of(group_id, ancestor_id)
    }

    pub fn gltf_node_index(&self, id: ModelGroupId) -> Option<usize> {
        self.model_group(id)?.gltf_node_index
    }

    pub fn set_gltf_node_index(
        &mut self,
        id: ModelGroupId,
        node_index: Option<usize>,
    ) -> Result<(), String> {
        let group = self
            .model_group_mut(id)
            .ok_or_else(|| "Model group does not exist".to_owned())?;
        if node_index.is_some() && group.source_path.is_some() {
            return Err("Imported glTF nodes cannot own model assets".to_owned());
        }
        group.gltf_node_index = node_index;
        Ok(())
    }

    pub fn can_set_model_group_parent(
        &self,
        child: ModelGroupId,
        parent: Option<ModelGroupId>,
    ) -> bool {
        if self.model_group(child).is_none() {
            return false;
        }
        let Some(mut ancestor) = parent else {
            return true;
        };
        let mut visited = 0;
        loop {
            if ancestor == child {
                return false;
            }
            let Some(group) = self.model_group(ancestor) else {
                return false;
            };
            let Some(next) = group.parent else {
                return true;
            };
            ancestor = next;
            visited += 1;
            if visited >= self.model_groups.len() {
                return false;
            }
        }
    }

    pub fn set_model_group_parent(
        &mut self,
        child: ModelGroupId,
        parent: Option<ModelGroupId>,
    ) -> Result<(), String> {
        if !self.can_set_model_group_parent(child, parent) {
            return Err("Model group parent is missing or would create a cycle".to_owned());
        }
        if parent.is_some()
            && self
                .model_group_components(child)
                .is_some_and(|components| {
                    components
                        .iter()
                        .any(|component| matches!(component, ObjectComponent::PhysicsBody { .. }))
                })
        {
            return Err("PhysicsBody must remain attached to a root scene node".to_owned());
        }
        let index = *self
            .model_group_indices
            .get(&child)
            .expect("validated model group must have an index");
        self.model_groups[index].parent = parent;
        self.mark_group_dirty(child);
        Ok(())
    }

    pub fn reparent_model_group_preserving_world(
        &mut self,
        child: ModelGroupId,
        parent: Option<ModelGroupId>,
    ) -> Result<(), String> {
        let transform = self.validate_reparent_model_group_preserving_world(child, parent)?;
        self.set_model_group_parent(child, parent)?;
        let group = self
            .model_group_mut(child)
            .expect("validated model group must remain available");
        group.transform = transform;
        Ok(())
    }

    pub(crate) fn validate_reparent_model_group_preserving_world(
        &self,
        child: ModelGroupId,
        parent: Option<ModelGroupId>,
    ) -> Result<Transform, String> {
        if !self.can_set_model_group_parent(child, parent) {
            return Err("Model group parent is missing or would create a cycle".to_owned());
        }
        let world_matrix = self.model_group_world_matrix(child);
        let parent_matrix =
            parent.map_or(glam::Mat4::IDENTITY, |id| self.model_group_world_matrix(id));
        let determinant = parent_matrix.determinant();
        if !determinant.is_finite() || determinant.abs() <= f32::EPSILON {
            return Err("Cannot preserve transform under a parent with zero scale".to_owned());
        }
        let local_matrix = parent_matrix.inverse() * world_matrix;
        let (scale, rotation, position) = local_matrix.to_scale_rotation_translation();
        if !scale.is_finite() || !rotation.is_finite() || !position.is_finite() {
            return Err("Could not preserve the model group's world transform".to_owned());
        }
        let transform = Transform::new(position, rotation.normalize(), scale);
        let recomposed = transform.to_matrix();
        let matrix_error = local_matrix
            .to_cols_array()
            .iter()
            .zip(recomposed.to_cols_array())
            .map(|(expected, actual)| (expected - actual).abs())
            .fold(0.0_f32, f32::max);
        let tolerance = local_matrix
            .to_cols_array()
            .iter()
            .map(|value| value.abs())
            .fold(1.0_f32, f32::max)
            * 1.0e-4;
        if matrix_error > tolerance {
            return Err(
                "Cannot preserve the transform because the new parent would require shear"
                    .to_owned(),
            );
        }
        Ok(transform)
    }

    pub fn gltf_node_groups(&self, model_group: ModelGroupId) -> Vec<(usize, ModelGroupId)> {
        self.model_group_ids
            .iter()
            .copied()
            .filter_map(|id| {
                let mut current = Some(id);
                let mut belongs_to_model = false;
                let mut visited = 0;
                while let Some(parent) = current {
                    if parent == model_group {
                        belongs_to_model = id != model_group;
                        break;
                    }
                    current = self.model_group_parent(parent);
                    visited += 1;
                    if visited > self.model_groups.len() {
                        break;
                    }
                }
                let node_index = self.gltf_node_index(id)?;
                belongs_to_model.then_some((node_index, id))
            })
            .collect()
    }

    pub fn object_id_at(&self, index: usize) -> Option<ObjectId> {
        self.object_ids.get(index).copied()
    }

    pub fn object_index(&self, id: ObjectId) -> Option<usize> {
        self.object_indices.get(&id).copied()
    }

    pub(crate) fn occluder_object_ids(&self) -> &[ObjectId] {
        &self.occluder_objects
    }

    pub fn standalone_objects(&self) -> &[ObjectId] {
        &self.standalone_objects
    }

    pub fn model_group_mut(&mut self, id: ModelGroupId) -> Option<&mut ModelGroup> {
        let index = *self.model_group_indices.get(&id)?;
        self.model_groups.get_mut(index)
    }

    pub fn model_group(&self, id: ModelGroupId) -> Option<&ModelGroup> {
        let index = *self.model_group_indices.get(&id)?;
        self.model_groups.get(index)
    }

    pub fn group_model_matrix(&self, object: &RenderObject) -> glam::Mat4 {
        let object_id = self
            .objects
            .iter()
            .enumerate()
            .find_map(|(index, candidate)| {
                std::ptr::eq(candidate, object).then(|| self.object_ids[index])
            });
        let Some(object_id) = object_id else {
            return object
                .parent_node()
                .or_else(|| object.model_group())
                .map_or_else(
                    || object.model_matrix(),
                    |id| self.model_group_world_matrix(id) * object.model_matrix(),
                );
        };
        self.group_model_matrix_for_id(object_id)
            .unwrap_or_else(|| object.model_matrix())
    }

    pub fn group_model_matrix_for_id(&self, object_id: ObjectId) -> Option<glam::Mat4> {
        let object = self.get_object(object_id)?;
        let local_matrix = object.model_matrix();
        let parent_node = object.parent_node().or_else(|| object.model_group());
        let Some(parent_node) = parent_node else {
            return Some(local_matrix);
        };
        let local_changed = self
            .cached_local_object_matrices
            .borrow()
            .get(&object_id)
            .is_none_or(|cached| *cached != local_matrix);
        let matrix = self.model_group_world_matrix(parent_node) * local_matrix;
        if !self.dirty_objects.borrow().contains(&object_id)
            && !local_changed
            && self
                .cached_world_object_matrices
                .borrow()
                .get(&object_id)
                .is_some_and(|cached| *cached == matrix)
        {
            return Some(matrix);
        }
        self.cached_local_object_matrices
            .borrow_mut()
            .insert(object_id, local_matrix);
        self.cached_world_object_matrices
            .borrow_mut()
            .insert(object_id, matrix);
        self.dirty_objects.borrow_mut().remove(&object_id);
        Some(matrix)
    }

    pub fn model_group_world_matrix(&self, id: ModelGroupId) -> glam::Mat4 {
        let Some(group) = self.model_group(id) else {
            return glam::Mat4::IDENTITY;
        };
        let local = group.transform.to_matrix();
        let local_changed = self
            .cached_local_group_matrices
            .borrow()
            .get(&id)
            .is_none_or(|cached| *cached != local);
        let parent_world = group.parent.map_or(glam::Mat4::IDENTITY, |parent| {
            self.model_group_world_matrix(parent)
        });
        let world = parent_world * local;
        if !self.dirty_groups.borrow().contains(&id)
            && !local_changed
            && self
                .cached_world_group_matrices
                .borrow()
                .get(&id)
                .is_some_and(|cached| *cached == world)
        {
            return world;
        }

        self.cached_local_group_matrices
            .borrow_mut()
            .insert(id, local);
        self.cached_world_group_matrices
            .borrow_mut()
            .insert(id, world);
        self.dirty_groups.borrow_mut().remove(&id);
        world
    }

    pub fn set_object_components(
        &mut self,
        id: ObjectId,
        components: Vec<ObjectComponent>,
    ) -> Result<(), String> {
        validate_components(&components)?;
        let object = self
            .get_object(id)
            .ok_or_else(|| "Scene object no longer exists".to_owned())?;
        let has_physics_body = components
            .iter()
            .any(|component| matches!(component, ObjectComponent::PhysicsBody { .. }));
        if has_physics_body {
            if object.model_group().is_some() || object.parent_node().is_some() {
                return Err("PhysicsBody must be attached to a root scene object".to_owned());
            }
            validate_physics_body_transform(&object.transform)?;
        }
        let object = self
            .get_object_mut(id)
            .ok_or_else(|| "Scene object no longer exists".to_owned())?;
        object.set_components(components);
        self.mark_object_dirty(id);
        self.events.push(WorldEvent::ObjectComponentsChanged(id));
        Ok(())
    }

    pub fn set_model_group_components(
        &mut self,
        id: ModelGroupId,
        components: Vec<ObjectComponent>,
    ) -> Result<(), String> {
        validate_components(&components)?;
        let has_physics_body = components
            .iter()
            .any(|component| matches!(component, ObjectComponent::PhysicsBody { .. }));
        if has_physics_body {
            if self.model_group_parent(id).is_some() {
                return Err("PhysicsBody must be attached to a root scene node".to_owned());
            }
            let group = self
                .model_group(id)
                .ok_or_else(|| "Model group no longer exists".to_owned())?;
            validate_physics_body_transform(&group.transform)?;
        }
        let group = self
            .model_group_mut(id)
            .ok_or_else(|| "Model group no longer exists".to_owned())?;
        group.components = components;
        self.mark_group_dirty(id);
        self.events
            .push(WorldEvent::ModelGroupComponentsChanged(id));
        Ok(())
    }

    pub fn model_group_components(&self, id: ModelGroupId) -> Option<&[ObjectComponent]> {
        self.model_group(id)
            .map(|group| group.components.as_slice())
    }

    pub fn get_object(&self, id: ObjectId) -> Option<&RenderObject> {
        let index = *self.object_indices.get(&id)?;
        self.objects.get(index)
    }

    pub fn get_object_mut(&mut self, id: ObjectId) -> Option<&mut RenderObject> {
        let index = *self.object_indices.get(&id)?;
        self.objects.get_mut(index)
    }

    pub fn is_object_active(&self, id: ObjectId) -> bool {
        let Some(object) = self.get_object(id) else {
            return false;
        };
        if self.inactive_objects.contains(&id) {
            return false;
        }
        object
            .parent_node()
            .or_else(|| object.model_group())
            .is_none_or(|group_id| self.is_model_group_active(group_id))
    }

    pub(crate) fn is_object_active_at(&self, index: usize) -> bool {
        let (Some(object), Some(&object_id)) =
            (self.objects.get(index), self.object_ids.get(index))
        else {
            return false;
        };
        !self.inactive_objects.contains(&object_id)
            && object
                .parent_node()
                .or_else(|| object.model_group())
                .is_none_or(|group_id| self.is_model_group_active(group_id))
    }

    pub fn set_object_active(&mut self, id: ObjectId, active: bool) -> Result<(), String> {
        if self.get_object(id).is_none() {
            return Err("Render object no longer exists".to_owned());
        }
        if active {
            self.inactive_objects.remove(&id);
        } else {
            self.inactive_objects.insert(id);
        }
        Ok(())
    }

    pub fn is_model_group_active(&self, id: ModelGroupId) -> bool {
        let mut current = Some(id);
        while let Some(group_id) = current {
            if self.model_group(group_id).is_none()
                || self.inactive_model_groups.contains(&group_id)
            {
                return false;
            }
            current = self.model_group_parent(group_id);
        }
        true
    }

    pub fn set_model_group_active(&mut self, id: ModelGroupId, active: bool) -> Result<(), String> {
        if self.model_group(id).is_none() {
            return Err("Model group no longer exists".to_owned());
        }
        if active {
            self.inactive_model_groups.remove(&id);
        } else {
            self.inactive_model_groups.insert(id);
        }
        Ok(())
    }

    pub fn is_local_light_active(&self, index: usize) -> bool {
        let Some(light) = self.local_lights.get(index) else {
            return false;
        };
        light.enabled
            && light
                .parent()
                .is_none_or(|group_id| self.is_model_group_active(group_id))
    }

    pub fn physics_colliders(&self) -> Result<Vec<crate::physics::Collider>, String> {
        self.collect_physics_colliders(None, None)
    }

    pub fn raycast(
        &self,
        origin: glam::Vec3,
        direction: glam::Vec3,
        max_distance: f32,
    ) -> Result<Option<WorldRaycastHit>, String> {
        if !origin.is_finite()
            || !direction.is_finite()
            || direction.length_squared() <= f32::EPSILON
            || !max_distance.is_finite()
            || max_distance < 0.0
        {
            return Ok(None);
        }

        let mut candidates: Vec<(crate::physics::Collider, RaycastEntity)> = Vec::new();

        for &group_id in self.model_group_ids() {
            if !self.is_model_group_active(group_id) {
                continue;
            }
            let Some(group) = self.model_group(group_id) else {
                continue;
            };
            let mut colliders = Vec::new();
            append_colliders(
                &mut colliders,
                self.model_group_world_matrix(group_id),
                &group.components,
                MATERIAL_DEFAULT,
                &group.name,
            )?;
            candidates.extend(
                colliders
                    .into_iter()
                    .map(|collider| (collider, RaycastEntity::ModelGroup(group_id))),
            );
        }

        for (index, object) in self.objects.iter().enumerate() {
            let object_id = self.object_ids[index];
            if !self.is_object_active(object_id) {
                continue;
            }
            let mut colliders = Vec::new();
            let matrix = self
                .group_model_matrix_for_id(object_id)
                .unwrap_or_else(|| object.model_matrix());
            append_colliders(
                &mut colliders,
                matrix,
                object.components(),
                object.material_id,
                &object.name,
            )?;
            candidates.extend(
                colliders
                    .into_iter()
                    .map(|collider| (collider, RaycastEntity::Object(object_id))),
            );
        }

        let mut nearest: Option<WorldRaycastHit> = None;
        for (collider, entity) in candidates {
            let Some(hit) = collider.raycast(origin, direction, max_distance) else {
                continue;
            };
            if nearest.is_none_or(|current| hit.distance < current.distance) {
                nearest = Some(WorldRaycastHit {
                    entity,
                    distance: hit.distance,
                    point: hit.point,
                    normal: hit.normal,
                });
            }
        }
        Ok(nearest)
    }

    fn mark_staged_group_dirty(&self, root: ModelGroupId, scratch: &mut WorldUpdateScratch) {
        scratch.group_stack.clear();
        scratch.visited_groups.clear();
        scratch.group_stack.push(root);
        while let Some(group_id) = scratch.group_stack.pop() {
            if !scratch.visited_groups.insert(group_id) {
                continue;
            }
            scratch.next_dirty_groups.insert(group_id);
            scratch.candidate_local_group_matrices.remove(&group_id);
            scratch.candidate_group_matrices.remove(&group_id);
            for (index, object) in self.objects.iter().enumerate() {
                let attached = object
                    .model_group()
                    .is_some_and(|owner| self.group_is_descendant_of(owner, group_id))
                    || object
                        .parent_node()
                        .is_some_and(|node| self.group_is_descendant_of(node, group_id));
                if attached {
                    scratch.next_dirty_objects.insert(self.object_ids[index]);
                    scratch
                        .candidate_local_object_matrices
                        .remove(&self.object_ids[index]);
                    scratch
                        .candidate_object_matrices
                        .remove(&self.object_ids[index]);
                }
            }
            scratch.group_stack.extend(
                self.model_group_ids
                    .iter()
                    .copied()
                    .filter(|&candidate| self.model_group_parent(candidate) == Some(group_id)),
            );
        }
    }

    fn mark_staged_object_dirty(&self, object_id: ObjectId, scratch: &mut WorldUpdateScratch) {
        scratch.next_dirty_objects.insert(object_id);
        scratch.candidate_local_object_matrices.remove(&object_id);
        scratch.candidate_object_matrices.remove(&object_id);
    }

    fn staged_model_group_world_matrix(
        &self,
        id: ModelGroupId,
        scratch: &mut WorldUpdateScratch,
    ) -> glam::Mat4 {
        if let Some(matrix) = scratch.candidate_group_matrices.get(&id) {
            return *matrix;
        }
        let Some(group) = self.model_group(id) else {
            return glam::Mat4::IDENTITY;
        };
        let group_index = self.model_group_indices.get(&id).copied();
        let transform = group_index
            .and_then(|index| scratch.group_transforms.get(&index).copied())
            .unwrap_or(group.transform);
        let parent = group.parent;
        let parent_world = parent.map_or(glam::Mat4::IDENTITY, |parent_id| {
            self.staged_model_group_world_matrix(parent_id, scratch)
        });
        let local_matrix = transform.to_matrix();
        let matrix = parent_world * local_matrix;
        scratch
            .candidate_local_group_matrices
            .insert(id, local_matrix);
        scratch.candidate_group_matrices.insert(id, matrix);
        matrix
    }

    fn staged_group_model_matrix_for_id(
        &self,
        object_id: ObjectId,
        scratch: &mut WorldUpdateScratch,
    ) -> Option<glam::Mat4> {
        let object = self.get_object(object_id)?;
        let object_index = *self.object_indices.get(&object_id)?;
        let transform = scratch
            .object_transforms
            .get(&object_index)
            .copied()
            .unwrap_or(object.transform);
        let local_matrix = transform.to_matrix();
        let parent_node = object.parent_node().or_else(|| object.model_group());
        let Some(parent_node) = parent_node else {
            return Some(local_matrix);
        };
        if let Some(matrix) = scratch.candidate_object_matrices.get(&object_id) {
            return Some(*matrix);
        }
        let matrix = self.staged_model_group_world_matrix(parent_node, scratch) * local_matrix;
        scratch
            .candidate_local_object_matrices
            .insert(object_id, local_matrix);
        scratch.candidate_object_matrices.insert(object_id, matrix);
        Some(matrix)
    }

    fn collect_staged_physics_colliders(
        &self,
        excluded_group: Option<ModelGroupId>,
        excluded_object: Option<ObjectId>,
        scratch: &mut WorldUpdateScratch,
    ) -> Result<Vec<crate::physics::Collider>, String> {
        let is_excluded = |group_id: ModelGroupId| {
            let mut current = Some(group_id);
            while let Some(current_id) = current {
                if Some(current_id) == excluded_group {
                    return true;
                }
                current = self.model_group_parent(current_id);
            }
            false
        };
        let mut colliders = Vec::new();
        for &group_id in self.model_group_ids() {
            if is_excluded(group_id) || !self.is_model_group_active(group_id) {
                continue;
            }
            let Some(group) = self.model_group(group_id) else {
                continue;
            };
            let matrix = self.staged_model_group_world_matrix(group_id, scratch);
            append_colliders(
                &mut colliders,
                matrix,
                &group.components,
                MATERIAL_DEFAULT,
                &group.name,
            )?;
        }
        for (index, object) in self.objects.iter().enumerate() {
            let object_id = self.object_ids[index];
            if Some(object_id) == excluded_object
                || !self.is_object_active(object_id)
                || object
                    .parent_node()
                    .or_else(|| object.model_group())
                    .is_some_and(is_excluded)
            {
                continue;
            }
            let matrix = self
                .staged_group_model_matrix_for_id(object_id, scratch)
                .unwrap_or_else(|| object.model_matrix());
            append_colliders(
                &mut colliders,
                matrix,
                object.components(),
                object.material_id,
                &object.name,
            )?;
        }
        Ok(colliders)
    }

    pub fn physics_colliders_excluding_group(
        &self,
        excluded_group: ModelGroupId,
    ) -> Result<Vec<crate::physics::Collider>, String> {
        self.collect_physics_colliders(Some(excluded_group), None)
    }

    pub fn physics_colliders_excluding_object(
        &self,
        excluded_object: ObjectId,
    ) -> Result<Vec<crate::physics::Collider>, String> {
        self.collect_physics_colliders(None, Some(excluded_object))
    }

    fn collect_physics_colliders(
        &self,
        excluded_group: Option<ModelGroupId>,
        excluded_object: Option<ObjectId>,
    ) -> Result<Vec<crate::physics::Collider>, String> {
        let is_excluded = |group_id: ModelGroupId| {
            let mut current = Some(group_id);
            while let Some(current_id) = current {
                if Some(current_id) == excluded_group {
                    return true;
                }
                current = self.model_group_parent(current_id);
            }
            false
        };
        let mut colliders = Vec::new();
        for &group_id in self.model_group_ids() {
            if is_excluded(group_id) || !self.is_model_group_active(group_id) {
                continue;
            }
            let Some(group) = self.model_group(group_id) else {
                continue;
            };
            append_colliders(
                &mut colliders,
                self.model_group_world_matrix(group_id),
                &group.components,
                MATERIAL_DEFAULT,
                &group.name,
            )?;
        }
        for (index, object) in self.objects.iter().enumerate() {
            let object_id = self.object_ids[index];
            if Some(object_id) == excluded_object
                || !self.is_object_active(object_id)
                || object
                    .parent_node()
                    .or_else(|| object.model_group())
                    .is_some_and(is_excluded)
            {
                continue;
            }
            let matrix = self
                .group_model_matrix_for_id(object_id)
                .unwrap_or_else(|| object.model_matrix());
            append_colliders(
                &mut colliders,
                matrix,
                object.components(),
                object.material_id,
                &object.name,
            )?;
        }
        Ok(colliders)
    }

    pub fn set_object_parent_node(
        &mut self,
        object_id: ObjectId,
        parent: Option<ModelGroupId>,
    ) -> Result<(), String> {
        let object = self
            .get_object(object_id)
            .ok_or_else(|| "Render object does not exist".to_owned())?;
        let owner = object
            .model_group()
            .ok_or_else(|| "Only model-owned objects can be attached to a node".to_owned())?;
        if object
            .components()
            .iter()
            .any(|component| matches!(component, ObjectComponent::PhysicsBody { .. }))
        {
            return Err("PhysicsBody must be attached to a root scene object".to_owned());
        }
        if let Some(parent_id) = parent {
            if self.model_group(parent_id).is_none() {
                return Err("Object parent node does not exist".to_owned());
            }
            let mut current = Some(parent_id);
            let mut is_owned = false;
            let mut visited = 0;
            while let Some(id) = current {
                if id == owner {
                    is_owned = true;
                    break;
                }
                current = self.model_group_parent(id);
                visited += 1;
                if visited > self.model_groups.len() {
                    break;
                }
            }
            if !is_owned {
                return Err("Object parent must belong to its model hierarchy".to_owned());
            }
        }
        self.get_object_mut(object_id)
            .expect("validated render object must remain available")
            .set_parent_node(parent);
        self.mark_object_dirty(object_id);
        Ok(())
    }

    pub fn remove_object(&mut self, id: ObjectId) -> Option<RenderObject> {
        let object = self.remove_object_storage(id)?;
        self.standalone_objects.retain(|&object_id| object_id != id);
        self.occluder_objects.retain(|&object_id| object_id != id);
        self.inactive_objects.remove(&id);

        if let Some(group_id) = object.model_group()
            && self.model_group(group_id).is_some_and(|group| {
                group.objects.is_empty()
                    && !self
                        .model_group_ids
                        .iter()
                        .any(|&candidate| self.model_group_parent(candidate) == Some(group_id))
            })
        {
            self.remove_model_group_storage(group_id);
        }

        Some(object)
    }

    fn remove_object_storage(&mut self, id: ObjectId) -> Option<RenderObject> {
        let index = self.object_indices.remove(&id)?;
        let removed = self.objects.swap_remove(index);
        self.object_ids.swap_remove(index);
        if let Some(&moved_id) = self.object_ids.get(index) {
            self.object_indices.insert(moved_id, index);
            self.mark_object_dirty(moved_id);
        }
        self.standalone_objects.retain(|&object_id| object_id != id);
        if let Some(group_id) = removed.model_group()
            && let Some(group) = self.model_group_mut(group_id)
        {
            group.objects.retain(|&object_id| object_id != id);
        }
        self.dirty_objects.borrow_mut().remove(&id);
        self.cached_world_object_matrices.borrow_mut().remove(&id);
        self.cached_local_object_matrices.borrow_mut().remove(&id);
        self.events.push(WorldEvent::ObjectRemoved(id));
        Some(removed)
    }

    pub fn remove_model_group(&mut self, id: ModelGroupId) -> Option<ModelGroup> {
        self.model_group(id)?;
        let mut descendants = Vec::new();
        let mut stack = vec![id];
        while let Some(parent) = stack.pop() {
            descendants.push(parent);
            stack.extend(
                self.model_group_ids
                    .iter()
                    .copied()
                    .filter(|&candidate| self.model_group_parent(candidate) == Some(parent)),
            );
        }
        let attached_objects: Vec<_> = self
            .objects
            .iter()
            .enumerate()
            .filter_map(|(index, object)| {
                object
                    .parent_node()
                    .filter(|parent| descendants.contains(parent))
                    .and_then(|_| self.object_ids.get(index).copied())
            })
            .collect();
        let attached_lights: Vec<_> = self
            .local_lights
            .iter()
            .enumerate()
            .filter_map(|(index, light)| {
                light
                    .parent
                    .filter(|parent| descendants.contains(parent))
                    .map(|_| index)
            })
            .collect();
        for index in attached_lights.into_iter().rev() {
            self.local_lights.remove(index);
        }
        for object_id in attached_objects {
            self.remove_object_storage(object_id);
        }
        let mut removed_root = None;
        for group_id in descendants.into_iter().rev() {
            let group = self.model_group(group_id)?.clone();
            for object_id in &group.objects {
                self.remove_object_storage(*object_id);
            }
            let removed = self.remove_model_group_storage(group_id)?;
            if group_id == id {
                removed_root = Some(removed);
            }
        }
        removed_root
    }

    fn remove_model_group_storage(&mut self, id: ModelGroupId) -> Option<ModelGroup> {
        let index = self.model_group_indices.remove(&id)?;
        let group = self.model_groups.swap_remove(index);
        self.model_group_ids.swap_remove(index);
        self.inactive_model_groups.remove(&id);
        if let Some(&moved_id) = self.model_group_ids.get(index) {
            self.model_group_indices.insert(moved_id, index);
            self.mark_group_dirty(moved_id);
        }
        self.dirty_groups.borrow_mut().remove(&id);
        self.cached_local_group_matrices.borrow_mut().remove(&id);
        self.cached_world_group_matrices.borrow_mut().remove(&id);
        self.events.push(WorldEvent::ModelGroupRemoved(id));
        Some(group)
    }

    pub fn duplicate_object(&mut self, id: ObjectId) -> Option<ObjectId> {
        let mut object = self.get_object(id)?.clone();
        object.transform.position += Vec3::X;
        object.name = if object.name.is_empty() {
            "Object Copy".to_owned()
        } else {
            format!("{} Copy", object.name)
        };
        match object.model_group() {
            Some(group_id) => self.add_group_object(group_id, object),
            None => Some(self.add_object(object)),
        }
    }

    pub fn duplicate_model_group(&mut self, id: ModelGroupId) -> Option<ModelGroupId> {
        fn descendants(world: &World, root: ModelGroupId) -> Vec<ModelGroupId> {
            let mut result = Vec::new();
            let mut stack = vec![root];
            while let Some(parent) = stack.pop() {
                result.push(parent);
                stack.extend(
                    world
                        .model_group_ids
                        .iter()
                        .copied()
                        .filter(|&candidate| world.model_group_parent(candidate) == Some(parent)),
                );
            }
            result
        }

        fn duplicate_subtree(
            world: &mut World,
            source_id: ModelGroupId,
            parent: Option<ModelGroupId>,
            root: bool,
            copies: &mut HashMap<ModelGroupId, ModelGroupId>,
        ) -> Option<ModelGroupId> {
            let source = world.model_group(source_id)?.clone();
            let children: Vec<_> = world
                .model_group_ids
                .iter()
                .copied()
                .filter(|&candidate| world.model_group_parent(candidate) == Some(source_id))
                .collect();
            let mut transform = source.transform;
            if root {
                transform.position += Vec3::X;
            }
            let copy_name = if root {
                format!("{} Copy", source.name)
            } else {
                source.name.clone()
            };
            let copy_id =
                world.add_hierarchy_node(copy_name, source.source_path.clone(), transform);
            world.set_model_group_parent(copy_id, parent).ok()?;
            if let Some(copy) = world.model_group_mut(copy_id) {
                copy.animation_clips = source.animation_clips;
                copy.animation = source.animation;
                copy.gltf_node_index = source.gltf_node_index;
            }
            copies.insert(source_id, copy_id);
            for child in children {
                duplicate_subtree(world, child, Some(copy_id), false, copies)?;
            }
            Some(copy_id)
        }

        let parent = self.model_group(id)?.parent;
        let source_subtree = descendants(self, id);
        let source_subtree_set: HashSet<_> = source_subtree.iter().copied().collect();
        let source_objects: Vec<_> = self
            .objects
            .iter()
            .filter(|object| {
                object
                    .model_group()
                    .is_some_and(|owner| source_subtree_set.contains(&owner))
                    || object
                        .parent_node()
                        .is_some_and(|node| source_subtree_set.contains(&node))
            })
            .cloned()
            .collect();
        let mut copies = HashMap::new();
        let copy_root = duplicate_subtree(self, id, parent, true, &mut copies)?;

        for (&source_id, &copy_id) in &copies {
            if self.gltf_node_index(source_id).is_none() {
                continue;
            }
            let mut ancestor = self.model_group_parent(source_id);
            let mut owner_is_copied = false;
            while let Some(ancestor_id) = ancestor {
                let Some(group) = self.model_group(ancestor_id) else {
                    break;
                };
                if group.source_path.is_some() {
                    owner_is_copied = source_subtree_set.contains(&ancestor_id);
                    break;
                }
                ancestor = group.parent;
            }
            if !owner_is_copied {
                self.set_gltf_node_index(copy_id, None).ok()?;
            }
        }

        for object in source_objects {
            let owner = object.model_group()?;
            let copy_owner = copies.get(&owner).copied().unwrap_or(owner);
            let parent_node = object
                .parent_node()
                .map(|node| copies.get(&node).copied().unwrap_or(node));
            let object_id = self.add_group_object(copy_owner, object)?;
            if let Some(parent_node) = parent_node {
                self.set_object_parent_node(object_id, Some(parent_node))
                    .ok()?;
            }
        }
        Some(copy_root)
    }

    pub(crate) fn id_sequences(&self) -> (usize, usize) {
        (self.next_object_id, self.next_model_group_id)
    }

    pub(crate) fn preserve_id_sequences(&mut self, sequences: (usize, usize)) {
        self.next_object_id = self.next_object_id.max(sequences.0);
        self.next_model_group_id = self.next_model_group_id.max(sequences.1);
    }

    pub fn update(&mut self, dt: f32) -> Result<(), String> {
        if !dt.is_finite() || dt <= 0.0 {
            return Ok(());
        }

        let mut scratch = std::mem::take(&mut self.update_scratch);
        scratch.reset();
        if let Err(error) = self.prepare_update(dt, &mut scratch) {
            self.update_scratch = scratch;
            return Err(error);
        }
        if let Err(error) = self.reserve_commit_capacity(&scratch) {
            self.update_scratch = scratch;
            return Err(error);
        }
        self.commit_update(&mut scratch);
        self.update_scratch = scratch;
        Ok(())
    }

    fn reserve_commit_capacity(&mut self, scratch: &WorldUpdateScratch) -> Result<(), String> {
        self.events
            .try_reserve(scratch.trigger_events.len())
            .map_err(|error| format!("Could not reserve world event capacity: {error}"))?;
        let object_insertions = scratch
            .trigger_object_changes
            .iter()
            .filter(|(entity, active)| matches!(entity, RaycastEntity::Object(_)) && !active)
            .count();
        self.inactive_objects
            .try_reserve(object_insertions)
            .map_err(|error| format!("Could not reserve inactive object capacity: {error}"))?;
        let group_insertions = scratch
            .trigger_object_changes
            .iter()
            .filter(|(entity, active)| matches!(entity, RaycastEntity::ModelGroup(_)) && !active)
            .count();
        self.inactive_model_groups
            .try_reserve(group_insertions)
            .map_err(|error| format!("Could not reserve inactive model group capacity: {error}"))?;
        Ok(())
    }

    fn prepare_update(&self, dt: f32, scratch: &mut WorldUpdateScratch) -> Result<(), String> {
        scratch
            .next_dirty_groups
            .extend(self.dirty_groups.borrow().iter().copied());
        scratch
            .next_dirty_objects
            .extend(self.dirty_objects.borrow().iter().copied());

        for (index, &group_id) in self.model_group_ids.iter().enumerate() {
            if !self.is_model_group_active(group_id) {
                continue;
            }
            let Some(group) = self.model_group(group_id) else {
                continue;
            };
            let has_physics_body = group
                .components
                .iter()
                .any(|component| matches!(component, ObjectComponent::PhysicsBody { .. }));
            if has_physics_body {
                if self.model_group_parent(group_id).is_some() {
                    return Err("PhysicsBody must be attached to a root scene node".to_owned());
                }
                validate_physics_body_transform(&group.transform)?;
            }

            let mut transform = group.transform;
            let changed = apply_components(&mut transform, &group.components, dt);
            if changed {
                scratch.group_transforms.insert(index, transform);
                self.mark_staged_group_dirty(group_id, scratch);
            }
            if has_physics_body {
                let colliders =
                    self.collect_staged_physics_colliders(Some(group_id), None, scratch)?;
                let step = step_scene_physics_body(transform, &group.components, dt, &colliders)?;
                if step.changed {
                    scratch.group_transforms.insert(index, step.transform);
                    self.mark_staged_group_dirty(group_id, scratch);
                }
                scratch.group_body_steps.push((index, step));
            }
        }
        for (index, &object_id) in self.object_ids.iter().enumerate() {
            if !self.is_object_active(object_id) {
                continue;
            }
            let Some(object) = self.get_object(object_id) else {
                continue;
            };
            let has_physics_body = object
                .components()
                .iter()
                .any(|component| matches!(component, ObjectComponent::PhysicsBody { .. }));
            if has_physics_body {
                if object.model_group().is_some() || object.parent_node().is_some() {
                    return Err("PhysicsBody must be attached to a root scene object".to_owned());
                }
                validate_physics_body_transform(&object.transform)?;
            }

            let mut transform = object.transform;
            let changed = apply_components(&mut transform, object.components(), dt);
            if changed {
                scratch.object_transforms.insert(index, transform);
                self.mark_staged_object_dirty(object_id, scratch);
            }
            if has_physics_body {
                let colliders =
                    self.collect_staged_physics_colliders(None, Some(object_id), scratch)?;
                let step = step_scene_physics_body(transform, object.components(), dt, &colliders)?;
                if step.changed {
                    scratch.object_transforms.insert(index, step.transform);
                    self.mark_staged_object_dirty(object_id, scratch);
                }
                scratch.object_body_steps.push((index, step));
            }
        }

        self.prepare_trigger_update(scratch)?;
        for id in scratch.candidate_group_matrices.keys() {
            scratch.next_dirty_groups.remove(id);
        }
        for id in scratch.candidate_object_matrices.keys() {
            scratch.next_dirty_objects.remove(id);
        }
        Ok(())
    }

    fn commit_update(&mut self, scratch: &mut WorldUpdateScratch) {
        for (&index, &transform) in &scratch.group_transforms {
            self.model_groups[index].transform = transform;
        }
        for (&index, &transform) in &scratch.object_transforms {
            self.objects[index].transform = transform;
        }
        for (group_index, step) in &scratch.group_body_steps {
            self.model_groups[*group_index].components[step.body_component_index] =
                ObjectComponent::PhysicsBody {
                    velocity: step.velocity,
                    gravity: step.gravity,
                    grounded: step.grounded,
                };
        }
        for (object_index, step) in &scratch.object_body_steps {
            let (_, components) = self.objects[*object_index].physics_body_parts_mut();
            components[step.body_component_index] = ObjectComponent::PhysicsBody {
                velocity: step.velocity,
                gravity: step.gravity,
                grounded: step.grounded,
            };
        }
        self.commit_staged_matrix_caches(scratch);
        self.commit_trigger_update(scratch);
    }

    fn commit_staged_matrix_caches(&self, scratch: &mut WorldUpdateScratch) {
        std::mem::swap(
            &mut *self.cached_local_group_matrices.borrow_mut(),
            &mut scratch.candidate_local_group_matrices,
        );
        std::mem::swap(
            &mut *self.cached_world_group_matrices.borrow_mut(),
            &mut scratch.candidate_group_matrices,
        );
        std::mem::swap(
            &mut *self.cached_local_object_matrices.borrow_mut(),
            &mut scratch.candidate_local_object_matrices,
        );
        std::mem::swap(
            &mut *self.cached_world_object_matrices.borrow_mut(),
            &mut scratch.candidate_object_matrices,
        );
        std::mem::swap(
            &mut *self.dirty_groups.borrow_mut(),
            &mut scratch.next_dirty_groups,
        );
        std::mem::swap(
            &mut *self.dirty_objects.borrow_mut(),
            &mut scratch.next_dirty_objects,
        );
    }

    pub fn objects(&self) -> &[RenderObject] {
        &self.objects
    }

    pub(crate) fn objects_mut(&mut self) -> &mut [RenderObject] {
        for &object_id in &self.object_ids.clone() {
            self.mark_object_dirty(object_id);
        }
        &mut self.objects
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ComponentKind;
    use crate::core::{MaterialId, MeshId};
    use glam::{Quat, Vec3};

    #[test]
    fn local_lights_validate_settings_and_respect_the_scene_limit() {
        let mut world = World::new();
        let point = LocalLight::point("Point", [1.0, 2.0, 3.0]);
        assert!(point.is_valid());
        assert_eq!(world.add_local_light(point.clone()), Ok(0));
        assert_eq!(world.remove_local_light(4), None);
        assert_eq!(world.remove_local_light(0), Some(point));

        assert!(
            world
                .add_local_light(LocalLight::spot(
                    "Invalid spot",
                    [0.0, 0.0, 0.0],
                    [0.0, 0.0, 0.0],
                ))
                .is_err()
        );
        for index in 0..MAX_LOCAL_LIGHTS {
            world
                .add_local_light(LocalLight::point(format!("Point {index}"), [0.0, 0.0, 0.0]))
                .unwrap();
        }
        assert_eq!(world.local_lights().len(), MAX_LOCAL_LIGHTS);
        assert!(
            world
                .add_local_light(LocalLight::point("Overflow", [0.0, 0.0, 0.0]))
                .is_err()
        );
    }

    #[test]
    fn object_activity_by_index_matches_id_based_activity() {
        let mut world = World::new();
        let standalone = world.add_object(RenderObject::new(
            Transform::default(),
            MeshId(0),
            MaterialId(0),
        ));
        let group = world.add_model_group("Group", std::path::PathBuf::new(), Transform::default());
        let grouped = world
            .add_group_object(
                group,
                RenderObject::new(Transform::default(), MeshId(0), MaterialId(0)),
            )
            .unwrap();

        assert!(world.is_object_active_at(0));
        assert!(world.is_object_active_at(1));
        assert!(!world.is_object_active_at(2));
        assert_eq!(
            world.is_object_active_at(0),
            world.is_object_active(standalone)
        );
        assert_eq!(
            world.is_object_active_at(1),
            world.is_object_active(grouped)
        );
        world.set_object_active(standalone, false).unwrap();
        world.set_model_group_active(group, false).unwrap();
        assert!(!world.is_object_active_at(0));
        assert!(!world.is_object_active_at(1));
        assert_eq!(
            world.is_object_active_at(0),
            world.is_object_active(standalone)
        );
        assert_eq!(
            world.is_object_active_at(1),
            world.is_object_active(grouped)
        );
    }

    #[test]
    fn local_shadow_casting_is_limited_to_four_spotlights() {
        let mut world = World::new();
        for index in 0..MAX_LOCAL_SHADOW_SPOTLIGHTS {
            let mut spot = LocalLight::spot(
                format!("Shadow spot {index}"),
                [index as f32, 3.0, 0.0],
                [0.0, -1.0, 0.0],
            );
            spot.casts_shadows = true;
            assert!(world.add_local_light(spot).is_ok());
        }
        let mut overflow = LocalLight::spot("Overflow spot", [0.0, 3.0, 0.0], [0.0, -1.0, 0.0]);
        overflow.casts_shadows = true;
        assert!(world.add_local_light(overflow).is_err());

        let mut point = LocalLight::point("Point", [0.0, 3.0, 0.0]);
        point.casts_shadows = true;
        assert!(!point.is_valid());
    }

    #[test]
    fn local_lights_follow_parents_and_keep_world_pose_when_reparented() {
        let mut world = World::new();
        let light_index = world
            .add_local_light(LocalLight::spot(
                "Follow light",
                [1.0, 2.0, 3.0],
                [0.0, -1.0, 0.0],
            ))
            .unwrap();
        let parent = world.add_empty_node(
            "Moving node",
            Transform::new(
                Vec3::new(4.0, 0.0, -2.0),
                Quat::from_rotation_y(0.7),
                Vec3::ONE,
            ),
        );
        let world_position = world.local_light_world_position(light_index).unwrap();
        let world_direction = world.local_light_world_direction(light_index).unwrap();

        world
            .set_local_light_parent(light_index, Some(parent))
            .unwrap();
        assert!(
            world
                .local_light_world_position(light_index)
                .unwrap()
                .abs_diff_eq(world_position, 1e-5)
        );
        assert!(
            world
                .local_light_world_direction(light_index)
                .unwrap()
                .abs_diff_eq(world_direction, 1e-5)
        );

        world.model_group_mut(parent).unwrap().transform.position += Vec3::X;
        assert!(
            world
                .local_light_world_position(light_index)
                .unwrap()
                .abs_diff_eq(world_position + Vec3::X, 1e-5)
        );
    }

    #[test]
    fn local_light_parent_and_aim_previews_do_not_mutate_world() {
        let mut world = World::new();
        let light_index = world
            .add_local_light(LocalLight::spot(
                "Preview light",
                [1.0, 2.0, 3.0],
                [0.0, -1.0, 0.0],
            ))
            .unwrap();
        let original = world.local_lights()[light_index].clone();
        let parent = world.add_empty_node(
            "Preview parent",
            Transform::new(
                Vec3::new(4.0, 0.0, -2.0),
                Quat::from_rotation_y(0.7),
                Vec3::ONE,
            ),
        );

        let mut preview = world
            .local_light_with_parent(&original, Some(parent))
            .unwrap();
        let parent_matrix = world.model_group_world_matrix(parent);
        let world_position = parent_matrix.transform_point3(Vec3::from_array(preview.position));
        assert!(world_position.abs_diff_eq(Vec3::new(1.0, 2.0, 3.0), 1e-5));
        world.aim_light_at(&mut preview, Vec3::ZERO).unwrap();
        let world_direction = parent_matrix
            .transform_vector3(Vec3::from_array(preview.direction))
            .normalize();
        assert!(world_direction.abs_diff_eq((-world_position).normalize(), 1e-5));
        assert_eq!(world.local_lights()[light_index], original);
    }

    #[test]
    fn removing_a_parent_also_removes_its_local_lights() {
        let mut world = World::new();
        let parent = world.add_empty_node("Parent", Transform::default());
        let light_index = world
            .add_local_light(LocalLight::point("Child light", [1.0, 2.0, 3.0]))
            .unwrap();
        world
            .set_local_light_parent(light_index, Some(parent))
            .unwrap();

        world.remove_model_group(parent);

        assert!(world.local_lights().is_empty());
    }

    #[test]
    fn keyboard_animation_control_is_opt_in_and_maps_named_clips() {
        let clips = [
            ModelAnimationClip {
                name: "Run".to_owned(),
                duration: 1.0,
            },
            ModelAnimationClip {
                name: "survey".to_owned(),
                duration: 1.0,
            },
            ModelAnimationClip {
                name: "Walk".to_owned(),
                duration: 1.0,
            },
        ];

        assert_eq!(
            AnimationKeyboardControl::for_clips(&clips),
            AnimationKeyboardControl {
                enabled: false,
                idle_clip_index: 1,
                walk_clip_index: 2,
                run_clip_index: 0,
            }
        );
    }

    #[test]
    fn selecting_clip_starts_a_configured_transition() {
        let mut playback = ModelAnimationPlayback {
            clip_index: 0,
            time: 0.4,
            crossfade_duration: 0.8,
            ..ModelAnimationPlayback::default()
        };

        assert!(playback.switch_to_clip(2));
        assert_eq!(playback.clip_index, 2);
        assert_eq!(playback.time, 0.0);
        assert_eq!(
            playback.transition,
            Some(ModelAnimationTransition {
                from_clip_index: 0,
                from_time: 0.4,
                elapsed: 0.0,
                duration: 0.8,
            })
        );
        assert!(!playback.switch_to_clip(1));
        assert_eq!(playback.clip_index, 2);

        let mut instant = ModelAnimationPlayback {
            crossfade_duration: 0.0,
            ..ModelAnimationPlayback::default()
        };
        assert!(instant.switch_to_clip(1));
        assert!(instant.transition.is_none());
    }

    #[test]
    fn ecs_queries_find_entities_by_component_kind() {
        let mut world = World::new();
        let spinning = world.add_object(
            RenderObject::new(Transform::default(), MeshId(0), MaterialId(0)).with_component(
                ObjectComponent::Spin {
                    axis: [0.0, 1.0, 0.0],
                    degrees_per_second: 60.0,
                },
            ),
        );
        let moving = world.add_object(
            RenderObject::new(Transform::default(), MeshId(0), MaterialId(0)).with_component(
                ObjectComponent::MoveTo {
                    target_position: [1.0, 0.0, 0.0],
                    speed: 2.0,
                },
            ),
        );

        assert_eq!(world.query_objects(&[ComponentKind::Spin]), vec![spinning]);
        assert_eq!(world.query_objects(&[ComponentKind::MoveTo]), vec![moving]);
        assert!(
            world
                .query_objects(&[ComponentKind::Spin, ComponentKind::MoveTo])
                .is_empty()
        );
    }

    #[test]
    fn trigger_events_emit_enter_stay_and_exit() {
        let mut world = World::new();
        let trigger = world.add_object(
            RenderObject::new(Transform::default(), MeshId(0), MaterialId(0))
                .with_component(ObjectComponent::Trigger)
                .with_component(ObjectComponent::BoxCollider {
                    center: [0.0; 3],
                    half_extents: [1.0, 1.0, 1.0],
                }),
        );
        let other = world.add_object(
            RenderObject::new(
                Transform::from_translation(Vec3::new(3.0, 0.0, 0.0)),
                MeshId(0),
                MaterialId(0),
            )
            .with_component(ObjectComponent::BoxCollider {
                center: [0.0; 3],
                half_extents: [0.5, 0.5, 0.5],
            }),
        );
        world.drain_events();

        world.get_object_mut(other).unwrap().transform.position = Vec3::ZERO;
        world.mark_object_dirty(other);
        world.update(1.0 / 60.0).unwrap();
        assert!(world.drain_events().contains(&WorldEvent::TriggerEntered {
            trigger: RaycastEntity::Object(trigger),
            other: RaycastEntity::Object(other),
        }));

        world.update(1.0 / 60.0).unwrap();
        assert!(world.drain_events().contains(&WorldEvent::TriggerStayed {
            trigger: RaycastEntity::Object(trigger),
            other: RaycastEntity::Object(other),
        }));

        world.get_object_mut(other).unwrap().transform.position = Vec3::new(5.0, 0.0, 0.0);
        world.mark_object_dirty(other);
        world.update(1.0 / 60.0).unwrap();
        assert!(world.drain_events().contains(&WorldEvent::TriggerExited {
            trigger: RaycastEntity::Object(trigger),
            other: RaycastEntity::Object(other),
        }));
    }

    #[test]
    fn aabb_trigger_detects_capsule_enter_stay_and_exit() {
        let mut world = World::new();
        let trigger = world.add_object(
            RenderObject::new(Transform::default(), MeshId(0), MaterialId(0))
                .with_component(ObjectComponent::Trigger)
                .with_component(ObjectComponent::BoxCollider {
                    center: [0.0; 3],
                    half_extents: [1.0, 1.0, 1.0],
                }),
        );
        let capsule = world.add_object(
            RenderObject::new(
                Transform::from_translation(Vec3::new(1.5, 0.0, 0.0)),
                MeshId(0),
                MaterialId(0),
            )
            .with_component(ObjectComponent::CapsuleCollider {
                center: [0.0; 3],
                radius: 0.5,
                half_height: 1.0,
            }),
        );
        world.drain_events();

        world.update(1.0 / 60.0).unwrap();
        assert!(world.drain_events().contains(&WorldEvent::TriggerEntered {
            trigger: RaycastEntity::Object(trigger),
            other: RaycastEntity::Object(capsule),
        }));

        world.update(1.0 / 60.0).unwrap();
        assert!(world.drain_events().contains(&WorldEvent::TriggerStayed {
            trigger: RaycastEntity::Object(trigger),
            other: RaycastEntity::Object(capsule),
        }));

        world.get_object_mut(capsule).unwrap().transform.position = Vec3::new(2.51, 0.0, 0.0);
        world.mark_object_dirty(capsule);
        world.update(1.0 / 60.0).unwrap();
        assert!(world.drain_events().contains(&WorldEvent::TriggerExited {
            trigger: RaycastEntity::Object(trigger),
            other: RaycastEntity::Object(capsule),
        }));
    }

    #[test]
    fn capsule_trigger_detects_aabb_enter() {
        let mut world = World::new();
        let trigger = world.add_object(
            RenderObject::new(Transform::default(), MeshId(0), MaterialId(0))
                .with_component(ObjectComponent::Trigger)
                .with_component(ObjectComponent::CapsuleCollider {
                    center: [0.0; 3],
                    radius: 0.5,
                    half_height: 1.0,
                }),
        );
        let aabb = world.add_object(
            RenderObject::new(
                Transform::from_translation(Vec3::new(1.0, 0.0, 0.0)),
                MeshId(0),
                MaterialId(0),
            )
            .with_component(ObjectComponent::BoxCollider {
                center: [0.0; 3],
                half_extents: [0.5, 1.0, 0.5],
            }),
        );
        world.drain_events();

        world.update(1.0 / 60.0).unwrap();
        assert!(world.drain_events().contains(&WorldEvent::TriggerEntered {
            trigger: RaycastEntity::Object(trigger),
            other: RaycastEntity::Object(aabb),
        }));
    }

    #[test]
    fn update_rolls_back_entities_and_active_state_when_staged_collider_fails() {
        let mut world = World::new();
        let target = world.add_object(
            RenderObject::new(Transform::default(), MeshId(0), MaterialId(0)).with_name("Target"),
        );
        world
            .add_local_light(LocalLight::point("Trigger light", [0.0; 3]))
            .unwrap();
        let group = world.add_empty_node("Rotating capsule", Transform::default());
        world
            .set_model_group_components(
                group,
                vec![
                    ObjectComponent::Spin {
                        axis: [1.0, 0.0, 0.0],
                        degrees_per_second: 90.0,
                    },
                    ObjectComponent::CapsuleCollider {
                        center: [0.0; 3],
                        radius: 0.25,
                        half_height: 0.5,
                    },
                    ObjectComponent::Trigger,
                    ObjectComponent::TriggerLightAction {
                        target_light_index: 0,
                        target_light_name: "Trigger light".to_owned(),
                        enabled_on_start: true,
                        enabled_on_enter: false,
                        enabled_on_exit: true,
                    },
                    ObjectComponent::TriggerObjectAction {
                        target_index: target.0,
                        target_name: "Target".to_owned(),
                        target_is_model_group: false,
                        active_on_start: true,
                        active_on_enter: false,
                        active_on_exit: true,
                    },
                ],
            )
            .unwrap();
        let moving_object = world.add_object(RenderObject::new(
            Transform::default(),
            MeshId(0),
            MaterialId(0),
        ));
        world
            .set_object_components(
                moving_object,
                vec![ObjectComponent::Move {
                    velocity: [2.0, 0.0, 0.0],
                }],
            )
            .unwrap();
        world.initialize_trigger_actions();
        world.drain_events();

        world.model_group_world_matrix(group);
        let group_transform = world.model_group(group).unwrap().transform;
        let object_transform = world.get_object(moving_object).unwrap().transform;
        let cached_local_groups = world.cached_local_group_matrices.borrow().clone();
        let cached_world_groups = world.cached_world_group_matrices.borrow().clone();
        let cached_local_objects = world.cached_local_object_matrices.borrow().clone();
        let cached_world_objects = world.cached_world_object_matrices.borrow().clone();
        let dirty_groups = world.dirty_groups.borrow().clone();
        let dirty_objects = world.dirty_objects.borrow().clone();
        world.active_triggers.insert((
            RaycastEntity::ModelGroup(group),
            RaycastEntity::Object(moving_object),
        ));
        let active_triggers = world.active_triggers.clone();
        let inactive_objects = world.inactive_objects.clone();
        let light_enabled = world.local_lights()[0].enabled;
        world.events.push(WorldEvent::ObjectSpawned(moving_object));
        let expected_events = world.events.clone();

        let error = world.update(0.25).unwrap_err();

        assert!(error.contains("must stay aligned to world vertical"));
        let actual_group_transform = world.model_group(group).unwrap().transform;
        assert_eq!(actual_group_transform.position, group_transform.position);
        assert_eq!(actual_group_transform.rotation, group_transform.rotation);
        assert_eq!(actual_group_transform.scale, group_transform.scale);
        let actual_object_transform = world.get_object(moving_object).unwrap().transform;
        assert_eq!(actual_object_transform.position, object_transform.position);
        assert_eq!(actual_object_transform.rotation, object_transform.rotation);
        assert_eq!(actual_object_transform.scale, object_transform.scale);
        assert_eq!(world.active_triggers, active_triggers);
        assert_eq!(world.inactive_objects, inactive_objects);
        assert_eq!(world.local_lights()[0].enabled, light_enabled);
        assert_eq!(world.events, expected_events);
        assert_eq!(
            *world.cached_local_group_matrices.borrow(),
            cached_local_groups
        );
        assert_eq!(
            *world.cached_world_group_matrices.borrow(),
            cached_world_groups
        );
        assert_eq!(
            *world.cached_local_object_matrices.borrow(),
            cached_local_objects
        );
        assert_eq!(
            *world.cached_world_object_matrices.borrow(),
            cached_world_objects
        );
        assert_eq!(*world.dirty_groups.borrow(), dirty_groups);
        assert_eq!(*world.dirty_objects.borrow(), dirty_objects);
    }

    #[test]
    fn update_rolls_back_earlier_objects_when_later_physics_body_fails() {
        let mut world = World::new();
        let moving = world.add_object(RenderObject::new(
            Transform::default(),
            MeshId(0),
            MaterialId(0),
        ));
        world
            .set_object_components(
                moving,
                vec![ObjectComponent::Move {
                    velocity: [1.0, 0.0, 0.0],
                }],
            )
            .unwrap();
        let body = world.add_object(RenderObject::new(
            Transform::from_translation(Vec3::Y),
            MeshId(0),
            MaterialId(0),
        ));
        world
            .set_object_components(
                body,
                vec![
                    ObjectComponent::CapsuleCollider {
                        center: [0.0; 3],
                        radius: 0.25,
                        half_height: 0.5,
                    },
                    ObjectComponent::PhysicsBody {
                        velocity: [0.0; 3],
                        gravity: 9.81,
                        grounded: false,
                    },
                ],
            )
            .unwrap();
        world.drain_events();
        let moving_transform = world.get_object(moving).unwrap().transform;
        let body_transform = world.get_object(body).unwrap().transform;
        let body_components = world.get_object(body).unwrap().components().to_vec();

        let error = world.update(1.1).unwrap_err();

        assert!(error.contains("timestep must not exceed one second"));
        let actual_moving_transform = world.get_object(moving).unwrap().transform;
        assert_eq!(actual_moving_transform.position, moving_transform.position);
        assert_eq!(actual_moving_transform.rotation, moving_transform.rotation);
        assert_eq!(actual_moving_transform.scale, moving_transform.scale);
        let actual_body_transform = world.get_object(body).unwrap().transform;
        assert_eq!(actual_body_transform.position, body_transform.position);
        assert_eq!(actual_body_transform.rotation, body_transform.rotation);
        assert_eq!(actual_body_transform.scale, body_transform.scale);
        assert_eq!(
            world.get_object(body).unwrap().components(),
            body_components
        );
    }

    #[test]
    fn update_rolls_back_group_and_later_objects_when_group_physics_fails() {
        let mut world = World::new();
        let group = world.add_empty_node("Physics group", Transform::from_translation(Vec3::Y));
        world
            .set_model_group_components(
                group,
                vec![
                    ObjectComponent::CapsuleCollider {
                        center: [0.0; 3],
                        radius: 0.25,
                        half_height: 0.5,
                    },
                    ObjectComponent::PhysicsBody {
                        velocity: [0.0; 3],
                        gravity: 9.81,
                        grounded: false,
                    },
                ],
            )
            .unwrap();
        let later_object = world.add_object(RenderObject::new(
            Transform::default(),
            MeshId(0),
            MaterialId(0),
        ));
        world
            .set_object_components(
                later_object,
                vec![ObjectComponent::Move {
                    velocity: [1.0, 0.0, 0.0],
                }],
            )
            .unwrap();
        let group_transform = world.model_group(group).unwrap().transform;
        let group_components = world.model_group_components(group).unwrap().to_vec();
        let object_transform = world.get_object(later_object).unwrap().transform;

        let error = world.update(1.1).unwrap_err();

        assert!(error.contains("timestep must not exceed one second"));
        let actual_group_transform = world.model_group(group).unwrap().transform;
        assert_eq!(actual_group_transform.position, group_transform.position);
        assert_eq!(actual_group_transform.rotation, group_transform.rotation);
        assert_eq!(actual_group_transform.scale, group_transform.scale);
        assert_eq!(
            world.model_group_components(group).unwrap(),
            group_components
        );
        let actual_object_transform = world.get_object(later_object).unwrap().transform;
        assert_eq!(actual_object_transform.position, object_transform.position);
        assert_eq!(actual_object_transform.rotation, object_transform.rotation);
        assert_eq!(actual_object_transform.scale, object_transform.scale);
    }

    #[test]
    fn successful_staged_update_preserves_transform_and_trigger_event_order() {
        let mut world = World::new();
        let first = world.add_object(
            RenderObject::new(Transform::default(), MeshId(0), MaterialId(0))
                .with_component(ObjectComponent::Trigger)
                .with_component(ObjectComponent::BoxCollider {
                    center: [0.0; 3],
                    half_extents: [1.0; 3],
                })
                .with_component(ObjectComponent::Move {
                    velocity: [1.0, 0.0, 0.0],
                }),
        );
        let second = world.add_object(
            RenderObject::new(Transform::default(), MeshId(0), MaterialId(0))
                .with_component(ObjectComponent::Trigger)
                .with_component(ObjectComponent::BoxCollider {
                    center: [0.0; 3],
                    half_extents: [0.5; 3],
                }),
        );
        world.drain_events();

        world.update(0.25).unwrap();

        assert_eq!(
            world.get_object(first).unwrap().transform.position,
            Vec3::new(0.25, 0.0, 0.0)
        );
        assert_eq!(
            world.drain_events(),
            vec![
                WorldEvent::TriggerEntered {
                    trigger: RaycastEntity::Object(first),
                    other: RaycastEntity::Object(second),
                },
                WorldEvent::TriggerEntered {
                    trigger: RaycastEntity::Object(second),
                    other: RaycastEntity::Object(first),
                },
            ]
        );
    }

    #[test]
    fn trigger_light_action_changes_light_on_enter_and_exit() {
        let mut world = World::new();
        let light = LocalLight::point("Trigger light", [0.0; 3]);
        world.add_local_light(light).unwrap();
        let trigger = world.add_object(
            RenderObject::new(Transform::default(), MeshId(0), MaterialId(0))
                .with_component(ObjectComponent::Trigger)
                .with_component(ObjectComponent::BoxCollider {
                    center: [0.0; 3],
                    half_extents: [1.0; 3],
                })
                .with_component(ObjectComponent::TriggerLightAction {
                    target_light_index: 0,
                    target_light_name: "Trigger light".to_owned(),
                    enabled_on_start: false,
                    enabled_on_enter: true,
                    enabled_on_exit: false,
                }),
        );
        let other = world.add_object(
            RenderObject::new(Transform::default(), MeshId(0), MaterialId(0)).with_component(
                ObjectComponent::BoxCollider {
                    center: [0.0; 3],
                    half_extents: [0.5; 3],
                },
            ),
        );
        world.drain_events();

        world.initialize_trigger_actions();
        assert!(!world.local_lights()[0].enabled);

        world.update(1.0 / 60.0).unwrap();
        assert!(world.local_lights()[0].enabled);

        world.update(1.0 / 60.0).unwrap();
        assert!(world.local_lights()[0].enabled);

        world.get_object_mut(other).unwrap().transform.position = Vec3::new(5.0, 0.0, 0.0);
        world.mark_object_dirty(other);
        world.update(1.0 / 60.0).unwrap();
        assert!(!world.local_lights()[0].enabled);
        assert!(world.drain_events().contains(&WorldEvent::TriggerExited {
            trigger: RaycastEntity::Object(trigger),
            other: RaycastEntity::Object(other),
        }));
    }

    #[test]
    fn trigger_light_action_ignores_ambiguous_stale_light_reference() {
        let mut world = World::new();
        let mut first = LocalLight::point("Duplicate", [0.0; 3]);
        first.enabled = false;
        let mut second = first.clone();
        second.position[0] = 1.0;
        world.add_local_light(first).unwrap();
        world.add_local_light(second).unwrap();
        let trigger = world.add_object(
            RenderObject::new(Transform::default(), MeshId(0), MaterialId(0)).with_component(
                ObjectComponent::TriggerLightAction {
                    target_light_index: 42,
                    target_light_name: "Duplicate".to_owned(),
                    enabled_on_start: false,
                    enabled_on_enter: true,
                    enabled_on_exit: false,
                },
            ),
        );

        let mut scratch = WorldUpdateScratch::default();
        scratch.trigger_events.push(WorldEvent::TriggerEntered {
            trigger: RaycastEntity::Object(trigger),
            other: RaycastEntity::Object(ObjectId(999)),
        });
        world.prepare_trigger_actions(&mut scratch);

        assert!(scratch.trigger_light_changes.is_empty());
        assert!(world.local_lights().iter().all(|light| !light.enabled));
    }

    #[test]
    fn trigger_object_action_disables_and_reenables_target() {
        let mut world = World::new();
        let target = world.add_object(
            RenderObject::new(
                Transform::from_translation(Vec3::new(8.0, 0.0, 0.0)),
                MeshId(0),
                MaterialId(0),
            )
            .with_name("Door")
            .with_component(ObjectComponent::BoxCollider {
                center: [0.0; 3],
                half_extents: [0.5; 3],
            })
            .with_component(ObjectComponent::MoveTo {
                target_position: [10.0, 0.0, 0.0],
                speed: 1.0,
            }),
        );
        let trigger = world.add_object(
            RenderObject::new(Transform::default(), MeshId(0), MaterialId(0))
                .with_name("Door trigger")
                .with_component(ObjectComponent::Trigger)
                .with_component(ObjectComponent::BoxCollider {
                    center: [0.0; 3],
                    half_extents: [1.0; 3],
                })
                .with_component(ObjectComponent::TriggerObjectAction {
                    target_index: 99,
                    target_name: "Door".to_owned(),
                    target_is_model_group: false,
                    active_on_start: true,
                    active_on_enter: false,
                    active_on_exit: true,
                }),
        );
        let mover = world.add_object(
            RenderObject::new(
                Transform::from_translation(Vec3::new(3.0, 0.0, 0.0)),
                MeshId(0),
                MaterialId(0),
            )
            .with_component(ObjectComponent::BoxCollider {
                center: [0.0; 3],
                half_extents: [0.5; 3],
            }),
        );
        world.drain_events();
        world.initialize_trigger_actions();

        assert!(world.is_object_active(target));
        assert_eq!(world.physics_colliders().unwrap().len(), 3);

        world.get_object_mut(mover).unwrap().transform.position = Vec3::ZERO;
        world.mark_object_dirty(mover);
        world.update(1.0 / 60.0).unwrap();
        assert!(!world.is_object_active(target));
        let inactive_target_position = world.get_object(target).unwrap().transform.position;
        world.update(1.0 / 60.0).unwrap();
        assert_eq!(
            world.get_object(target).unwrap().transform.position,
            inactive_target_position
        );
        assert_eq!(world.physics_colliders().unwrap().len(), 2);
        assert!(
            world
                .raycast(Vec3::new(6.0, 0.0, 0.0), Vec3::X, 4.0)
                .unwrap()
                .is_none()
        );

        world.get_object_mut(mover).unwrap().transform.position = Vec3::new(5.0, 0.0, 0.0);
        world.mark_object_dirty(mover);
        world.update(1.0 / 60.0).unwrap();
        assert!(world.is_object_active(target));
        assert_eq!(world.physics_colliders().unwrap().len(), 3);
        assert!(world.drain_events().contains(&WorldEvent::TriggerExited {
            trigger: RaycastEntity::Object(trigger),
            other: RaycastEntity::Object(mover),
        }));
    }

    #[test]
    fn trigger_object_action_waits_for_real_exit_after_disabling_overlapping_target() {
        let mut world = World::new();
        let door = world.add_object(
            RenderObject::new(Transform::default(), MeshId(0), MaterialId(0))
                .with_name("Door")
                .with_component(ObjectComponent::BoxCollider {
                    center: [0.0; 3],
                    half_extents: [0.5; 3],
                }),
        );
        let door_index = world.object_index(door).unwrap();
        let cube = world.add_object(
            RenderObject::new(
                Transform::from_translation(Vec3::new(3.0, 0.0, 0.0)),
                MeshId(0),
                MaterialId(0),
            )
            .with_name("Cube")
            .with_component(ObjectComponent::Trigger)
            .with_component(ObjectComponent::BoxCollider {
                center: [0.0; 3],
                half_extents: [0.5; 3],
            })
            .with_component(ObjectComponent::TriggerObjectAction {
                target_index: door_index,
                target_name: "Door".to_owned(),
                target_is_model_group: false,
                active_on_start: true,
                active_on_enter: false,
                active_on_exit: true,
            }),
        );
        world.drain_events();
        world.initialize_trigger_actions();

        world.get_object_mut(cube).unwrap().transform.position = Vec3::ZERO;
        world.mark_object_dirty(cube);
        world.update(1.0 / 60.0).unwrap();
        assert!(!world.is_object_active(door));
        assert!(world.drain_events().contains(&WorldEvent::TriggerEntered {
            trigger: RaycastEntity::Object(cube),
            other: RaycastEntity::Object(door),
        }));

        world.update(1.0 / 60.0).unwrap();
        assert!(!world.is_object_active(door));
        assert!(world.drain_events().contains(&WorldEvent::TriggerStayed {
            trigger: RaycastEntity::Object(cube),
            other: RaycastEntity::Object(door),
        }));

        world.get_object_mut(cube).unwrap().transform.position = Vec3::new(3.0, 0.0, 0.0);
        world.mark_object_dirty(cube);
        world.update(1.0 / 60.0).unwrap();
        assert!(world.is_object_active(door));
        assert!(world.drain_events().contains(&WorldEvent::TriggerExited {
            trigger: RaycastEntity::Object(cube),
            other: RaycastEntity::Object(door),
        }));
    }

    #[test]
    fn trigger_object_action_disables_and_reenables_imported_model_group() {
        let mut world = World::new();
        let door = world.add_model_group(
            "double_door",
            PathBuf::from("double_door.glb"),
            Transform::from_translation(Vec3::new(8.0, 0.0, 0.0)),
        );
        let door_node = world.add_empty_node("Door frame", Transform::default());
        world.set_model_group_parent(door_node, Some(door)).unwrap();
        let door_object = world
            .add_group_object(
                door,
                RenderObject::new(Transform::default(), MeshId(0), MaterialId(0))
                    .with_name("Door mesh")
                    .with_component(ObjectComponent::BoxCollider {
                        center: [0.0; 3],
                        half_extents: [0.5; 3],
                    }),
            )
            .unwrap();
        world
            .set_object_parent_node(door_object, Some(door_node))
            .unwrap();
        let door_light = world
            .add_local_light_with_parent(LocalLight::point("Door light", [0.0; 3]), Some(door))
            .unwrap();
        let door_group_index = world.model_group_index(door).unwrap();
        world.add_object(
            RenderObject::new(Transform::default(), MeshId(0), MaterialId(0))
                .with_component(ObjectComponent::Trigger)
                .with_component(ObjectComponent::BoxCollider {
                    center: [0.0; 3],
                    half_extents: [1.0; 3],
                })
                .with_component(ObjectComponent::TriggerObjectAction {
                    target_index: door_group_index,
                    target_name: "double_door".to_owned(),
                    target_is_model_group: true,
                    active_on_start: true,
                    active_on_enter: false,
                    active_on_exit: true,
                }),
        );
        let mover = world.add_object(
            RenderObject::new(
                Transform::from_translation(Vec3::new(3.0, 0.0, 0.0)),
                MeshId(0),
                MaterialId(0),
            )
            .with_component(ObjectComponent::BoxCollider {
                center: [0.0; 3],
                half_extents: [0.5; 3],
            }),
        );
        world.drain_events();
        world.initialize_trigger_actions();

        assert!(world.is_model_group_active(door));
        assert!(world.is_object_active(door_object));
        assert!(world.is_local_light_active(door_light));
        assert_eq!(world.physics_colliders().unwrap().len(), 3);

        world.get_object_mut(mover).unwrap().transform.position = Vec3::ZERO;
        world.mark_object_dirty(mover);
        world.update(1.0 / 60.0).unwrap();
        assert!(!world.is_model_group_active(door));
        assert!(!world.is_object_active(door_object));
        assert!(!world.is_local_light_active(door_light));
        assert_eq!(world.physics_colliders().unwrap().len(), 2);

        world.get_object_mut(mover).unwrap().transform.position = Vec3::new(5.0, 0.0, 0.0);
        world.mark_object_dirty(mover);
        world.update(1.0 / 60.0).unwrap();
        assert!(world.is_model_group_active(door));
        assert!(world.is_object_active(door_object));
        assert!(world.is_local_light_active(door_light));
        assert_eq!(world.physics_colliders().unwrap().len(), 3);
    }

    #[test]
    fn ecs_lifecycle_events_are_emitted_and_drained() {
        let mut world = World::new();
        let object = world.add_object(RenderObject::new(
            Transform::default(),
            MeshId(0),
            MaterialId(0),
        ));

        assert_eq!(
            world.drain_events(),
            vec![WorldEvent::ObjectSpawned(object)]
        );

        world
            .set_object_components(
                object,
                vec![ObjectComponent::Spin {
                    axis: [0.0, 1.0, 0.0],
                    degrees_per_second: 30.0,
                }],
            )
            .unwrap();
        assert_eq!(
            world.drain_events(),
            vec![WorldEvent::ObjectComponentsChanged(object)]
        );

        world.remove_object(object).unwrap();
        assert_eq!(
            world.drain_events(),
            vec![WorldEvent::ObjectRemoved(object)]
        );
    }

    #[test]
    fn model_group_ecs_queries_find_component_entities() {
        let mut world = World::new();
        let group = world.add_empty_node("Driven", Transform::default());
        world
            .set_model_group_components(
                group,
                vec![ObjectComponent::MoveTo {
                    target_position: [2.0, 0.0, 0.0],
                    speed: 1.0,
                }],
            )
            .unwrap();

        assert_eq!(
            world.query_model_groups(&[ComponentKind::MoveTo]),
            vec![group]
        );
        assert!(world.query_model_groups(&[ComponentKind::Spin]).is_empty());
    }

    #[test]
    fn ecs_mutable_query_updates_matching_objects_and_marks_them_dirty() {
        let mut world = World::new();
        let spinning = world.add_object(
            RenderObject::new(Transform::default(), MeshId(0), MaterialId(0)).with_component(
                ObjectComponent::Spin {
                    axis: [0.0, 1.0, 0.0],
                    degrees_per_second: 60.0,
                },
            ),
        );
        let idle = world.add_object(RenderObject::new(
            Transform::default(),
            MeshId(0),
            MaterialId(0),
        ));

        world.query_objects_mut(&[ComponentKind::Spin], |id, object| {
            assert_eq!(id, spinning);
            object.transform.position.x += 2.0;
        });

        assert_eq!(
            world.get_object(spinning).unwrap().transform.position.x,
            2.0
        );
        assert_eq!(world.get_object(idle).unwrap().transform.position.x, 0.0);
    }

    #[test]
    fn ecs_mutable_model_group_query_updates_matching_groups() {
        let mut world = World::new();
        let group_id = world.add_empty_node("Driven", Transform::default());
        world
            .set_model_group_components(
                group_id,
                vec![ObjectComponent::MoveTo {
                    target_position: [2.0, 0.0, 0.0],
                    speed: 1.0,
                }],
            )
            .unwrap();

        world.query_model_groups_mut(&[ComponentKind::MoveTo], |id, group| {
            assert_eq!(id, group_id);
            group.transform.position.y = 3.0;
        });

        assert_eq!(
            world.model_group(group_id).unwrap().transform.position.y,
            3.0
        );
    }

    #[test]
    fn world_raycast_returns_the_nearest_object_entity() {
        let mut world = World::new();
        let near = world.add_object(
            RenderObject::new(
                Transform::from_translation(Vec3::new(0.0, 0.0, 0.0)),
                MeshId(0),
                MaterialId(0),
            )
            .with_component(ObjectComponent::BoxCollider {
                center: [0.0; 3],
                half_extents: [0.5, 0.5, 0.5],
            }),
        );
        world.add_object(
            RenderObject::new(
                Transform::from_translation(Vec3::new(0.0, 0.0, 5.0)),
                MeshId(0),
                MaterialId(0),
            )
            .with_component(ObjectComponent::BoxCollider {
                center: [0.0; 3],
                half_extents: [0.5, 0.5, 0.5],
            }),
        );

        let hit = world
            .raycast(Vec3::new(0.0, 0.0, -3.0), Vec3::Z, 10.0)
            .unwrap()
            .unwrap();

        assert_eq!(hit.entity, RaycastEntity::Object(near));
        assert!((hit.distance - 2.5).abs() < 1e-5);
        assert_eq!(hit.normal, Vec3::NEG_Z);
    }

    #[test]
    fn world_raycast_from_inside_aabb_returns_exit_hit() {
        let mut world = World::new();
        let aabb = world.add_object(
            RenderObject::new(Transform::default(), MeshId(0), MaterialId(0)).with_component(
                ObjectComponent::BoxCollider {
                    center: [0.0; 3],
                    half_extents: [0.5, 0.5, 0.5],
                },
            ),
        );

        let hit = world.raycast(Vec3::ZERO, Vec3::X, 10.0).unwrap().unwrap();

        assert_eq!(hit.entity, RaycastEntity::Object(aabb));
        assert_eq!(hit.distance, 0.5);
        assert_eq!(hit.point, Vec3::new(0.5, 0.0, 0.0));
        assert_eq!(hit.normal, Vec3::X);
    }

    #[test]
    fn world_raycast_on_aabb_boundary_respects_inward_and_outward_direction() {
        let mut world = World::new();
        let aabb = world.add_object(
            RenderObject::new(Transform::default(), MeshId(0), MaterialId(0)).with_component(
                ObjectComponent::BoxCollider {
                    center: [0.0; 3],
                    half_extents: [0.5, 0.5, 0.5],
                },
            ),
        );

        let inward = world
            .raycast(Vec3::new(-0.5, 0.0, 0.0), Vec3::X, 10.0)
            .unwrap()
            .unwrap();
        assert_eq!(inward.entity, RaycastEntity::Object(aabb));
        assert_eq!(inward.distance, 0.0);
        assert_eq!(inward.normal, Vec3::NEG_X);

        let outward = world
            .raycast(Vec3::new(-0.5, 0.0, 0.0), Vec3::NEG_X, 10.0)
            .unwrap()
            .unwrap();
        assert_eq!(outward.entity, RaycastEntity::Object(aabb));
        assert_eq!(outward.distance, 0.0);
        assert_eq!(outward.normal, Vec3::NEG_X);
    }

    #[test]
    fn test_add_and_get_object() {
        let mut world = World::new();
        let custom_obj = RenderObject::new(
            Transform::from_translation(Vec3::new(5.0, 5.0, 5.0)),
            MeshId(0),
            MaterialId(0),
        );

        let id = world.add_object(custom_obj);
        assert_eq!(world.objects().len(), 1);

        let retrieved = world
            .get_object_mut(id)
            .expect("Объект должен существовать");
        assert_eq!(retrieved.transform.position, Vec3::new(5.0, 5.0, 5.0));
    }

    #[test]
    fn excluding_a_model_group_removes_its_hierarchy_colliders_only() {
        let mut world = World::new();
        let character = world.add_empty_node("Character", Transform::default());
        world
            .set_model_group_components(
                character,
                vec![ObjectComponent::CapsuleCollider {
                    center: [0.0, 0.85, 0.0],
                    radius: 0.35,
                    half_height: 0.5,
                }],
            )
            .unwrap();
        let character_node = world.add_empty_node("Character node", Transform::default());
        world
            .set_model_group_parent(character_node, Some(character))
            .unwrap();
        world
            .set_model_group_components(
                character_node,
                vec![ObjectComponent::BoxCollider {
                    center: [0.0; 3],
                    half_extents: [0.5; 3],
                }],
            )
            .unwrap();
        world.add_object(
            RenderObject::new(Transform::default(), MeshId(0), MaterialId(0)).with_component(
                ObjectComponent::BoxCollider {
                    center: [0.0; 3],
                    half_extents: [0.5; 3],
                },
            ),
        );

        assert_eq!(world.physics_colliders().unwrap().len(), 3);
        assert_eq!(
            world
                .physics_colliders_excluding_group(character)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn physics_colliders_follow_object_transform_and_validate_extents() {
        let mut world = World::new();
        let object = RenderObject::new(
            Transform::new(
                Vec3::new(2.0, 0.0, 0.0),
                Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
                Vec3::new(2.0, 1.0, 1.0),
            ),
            MeshId(0),
            MaterialId(0),
        )
        .with_component(ObjectComponent::BoxCollider {
            center: [1.0, 0.0, 0.0],
            half_extents: [0.5, 1.0, 2.0],
        })
        .with_component(ObjectComponent::SphereCollider {
            center: [0.0; 3],
            radius: 0.25,
        })
        .with_component(ObjectComponent::CapsuleCollider {
            center: [0.0; 3],
            radius: 0.25,
            half_height: 0.5,
        });
        world.add_object(object);

        let colliders = world.physics_colliders().unwrap();
        assert_eq!(colliders.len(), 3);
        assert!((colliders[0].center - Vec3::new(2.0, 0.0, -2.0)).length() < 1e-5);
        assert!((colliders[0].half_extents - Vec3::new(2.0, 1.0, 1.0)).length() < 1e-5);
        assert!(matches!(
            colliders[1].shape,
            crate::physics::ColliderShape::Sphere { radius } if (radius - 0.5).abs() < 1e-5
        ));
        assert!(matches!(
            colliders[2].shape,
            crate::physics::ColliderShape::Capsule {
                radius,
                half_height
            } if (radius - 0.5).abs() < 1e-5 && (half_height - 0.5).abs() < 1e-5
        ));
        assert!(
            ObjectComponent::BoxCollider {
                center: [0.0; 3],
                half_extents: [0.0, 1.0, 1.0],
            }
            .validate()
            .is_err()
        );
        assert!(
            ObjectComponent::SphereCollider {
                center: [0.0; 3],
                radius: 0.0,
            }
            .validate()
            .is_err()
        );
        assert!(
            ObjectComponent::CapsuleCollider {
                center: [0.0; 3],
                radius: 0.25,
                half_height: -0.1,
            }
            .validate()
            .is_err()
        );

        let mut tilted_world = World::new();
        tilted_world.add_object(
            RenderObject::new(
                Transform::new(Vec3::ZERO, Quat::from_rotation_x(0.1), Vec3::ONE),
                MeshId(0),
                MaterialId(0),
            )
            .with_component(ObjectComponent::CapsuleCollider {
                center: [0.0; 3],
                radius: 0.25,
                half_height: 0.5,
            }),
        );
        assert!(tilted_world.physics_colliders().is_err());
    }

    #[test]
    fn test_world_update_animation() {
        let mut world = World::new();
        let obj = RenderObject::new(Transform::default(), MeshId(0), MaterialId(0));
        let cube_id = world.add_object(obj);
        world
            .set_object_components(
                cube_id,
                vec![
                    ObjectComponent::Spin {
                        axis: [0.0, 1.0, 0.0],
                        degrees_per_second: 60.0,
                    },
                    ObjectComponent::Move {
                        velocity: [2.0, 0.0, 0.0],
                    },
                ],
            )
            .unwrap();
        let initial_rotation = world.get_object_mut(cube_id).unwrap().transform.rotation;
        world.update(0.5).unwrap();
        let updated_object = world.get_object(cube_id).unwrap();
        let updated_rotation = updated_object.transform.rotation;

        assert_ne!(initial_rotation, updated_rotation);
        assert_eq!(updated_object.transform.position, Vec3::X);
    }

    #[test]
    fn component_update_applies_to_hierarchy_nodes() {
        let mut world = World::new();
        let node_id = world.add_empty_node("Moving node", Transform::default());
        world
            .set_model_group_components(
                node_id,
                vec![ObjectComponent::Move {
                    velocity: [0.0, 0.0, 2.0],
                }],
            )
            .unwrap();

        world.update(0.5).unwrap();

        assert_eq!(
            world.model_group(node_id).unwrap().transform.position,
            Vec3::Z
        );
    }

    #[test]
    fn physics_body_falls_and_comes_to_rest_on_scene_geometry() {
        let mut world = World::new();
        world.add_object(
            RenderObject::new(
                Transform::from_translation(Vec3::new(0.0, -1.25, 0.0)),
                MeshId(0),
                MaterialId(0),
            )
            .with_component(ObjectComponent::BoxCollider {
                center: [0.0; 3],
                half_extents: [5.0, 0.25, 5.0],
            }),
        );
        let body = world.add_object(RenderObject::new(
            Transform::from_translation(Vec3::new(0.0, 2.0, 0.0)),
            MeshId(0),
            MaterialId(0),
        ));
        world
            .set_object_components(
                body,
                vec![
                    ObjectComponent::CapsuleCollider {
                        center: [0.0; 3],
                        radius: 0.35,
                        half_height: 0.15,
                    },
                    ObjectComponent::PhysicsBody {
                        velocity: [1.0, 0.0, 0.0],
                        gravity: 9.81,
                        grounded: false,
                    },
                ],
            )
            .unwrap();

        for _ in 0..120 {
            world.update(1.0 / 60.0).unwrap();
        }

        let object = world.get_object(body).unwrap();
        assert!((object.transform.position.y + 0.5).abs() < 1e-5);
        assert!((object.transform.position.x - 2.0).abs() < 1e-4);
        assert!(matches!(
            object.components().last(),
            Some(ObjectComponent::PhysicsBody {
                grounded: true,
                velocity: [_, 0.0, _],
                ..
            })
        ));
    }

    #[test]
    fn physics_body_component_updates_empty_hierarchy_nodes() {
        let mut world = World::new();
        world.add_object(
            RenderObject::new(
                Transform::from_translation(Vec3::new(0.0, -0.25, 0.0)),
                MeshId(0),
                MaterialId(0),
            )
            .with_component(ObjectComponent::BoxCollider {
                center: [0.0; 3],
                half_extents: [2.0, 0.25, 2.0],
            }),
        );
        let node_id = world.add_empty_node(
            "Falling node",
            Transform::from_translation(Vec3::new(0.0, 1.0, 0.0)),
        );
        world
            .set_model_group_components(
                node_id,
                vec![
                    ObjectComponent::CapsuleCollider {
                        center: [0.0; 3],
                        radius: 0.25,
                        half_height: 0.5,
                    },
                    ObjectComponent::PhysicsBody {
                        velocity: [0.0; 3],
                        gravity: 9.81,
                        grounded: false,
                    },
                ],
            )
            .unwrap();

        for _ in 0..120 {
            world.update(1.0 / 60.0).unwrap();
        }

        let node = world.model_group(node_id).unwrap();
        assert!((node.transform.position.y - 0.75).abs() < 1e-5);
        assert!(matches!(
            world.model_group_components(node_id).unwrap().last(),
            Some(ObjectComponent::PhysicsBody { grounded: true, .. })
        ));
    }

    #[test]
    fn move_to_component_stops_at_target_and_zero_speed_does_not_move() {
        let mut world = World::new();
        let object_id = world.add_object(RenderObject::new(
            Transform::default(),
            MeshId(0),
            MaterialId(0),
        ));
        world
            .set_object_components(
                object_id,
                vec![ObjectComponent::MoveTo {
                    target_position: [1.0, 0.0, 0.0],
                    speed: 2.0,
                }],
            )
            .unwrap();

        world.update(0.25).unwrap();
        assert_eq!(
            world.get_object(object_id).unwrap().transform.position,
            Vec3::new(0.5, 0.0, 0.0)
        );
        world.update(1.0).unwrap();
        assert_eq!(
            world.get_object(object_id).unwrap().transform.position,
            Vec3::X
        );
        world.update(1.0).unwrap();
        assert_eq!(
            world.get_object(object_id).unwrap().transform.position,
            Vec3::X
        );

        world
            .set_object_components(
                object_id,
                vec![ObjectComponent::MoveTo {
                    target_position: [5.0, 0.0, 0.0],
                    speed: 0.0,
                }],
            )
            .unwrap();
        world.update(1.0).unwrap();
        assert_eq!(
            world.get_object(object_id).unwrap().transform.position,
            Vec3::X
        );
    }

    #[test]
    fn move_to_component_at_current_position_is_idle() {
        let mut world = World::new();
        let object_id = world.add_object(RenderObject::new(
            Transform::from_translation(Vec3::new(2.0, 3.0, 4.0)),
            MeshId(0),
            MaterialId(0),
        ));
        world
            .set_object_components(
                object_id,
                vec![ObjectComponent::MoveTo {
                    target_position: [2.0, 3.0, 4.0],
                    speed: 1.0,
                }],
            )
            .unwrap();

        world.update(5.0).unwrap();

        assert_eq!(
            world.get_object(object_id).unwrap().transform.position,
            Vec3::new(2.0, 3.0, 4.0)
        );
    }

    #[test]
    fn component_setters_reject_invalid_values_without_mutating_components() {
        let mut world = World::new();
        let id = world.add_object(RenderObject::new(
            Transform::default(),
            MeshId(0),
            MaterialId(0),
        ));
        let result = world.set_object_components(
            id,
            vec![ObjectComponent::Spin {
                axis: [0.0; 3],
                degrees_per_second: 30.0,
            }],
        );
        assert!(result.is_err());
        assert!(world.get_object(id).unwrap().components().is_empty());

        let body_without_capsule = world.set_object_components(
            id,
            vec![ObjectComponent::PhysicsBody {
                velocity: [0.0; 3],
                gravity: 9.81,
                grounded: false,
            }],
        );
        assert!(body_without_capsule.is_err());
        assert!(world.get_object(id).unwrap().components().is_empty());
    }

    #[test]
    fn model_group_transform_is_applied_before_part_transform() {
        let mut world = World::new();
        let group = world.add_model_group(
            "Vehicle",
            PathBuf::from("vehicle.glb"),
            Transform::from_translation(Vec3::new(10.0, 0.0, 0.0)),
        );
        let object = RenderObject::new(
            Transform::from_translation(Vec3::new(0.0, 2.0, 0.0)),
            MeshId(0),
            MaterialId(0),
        );
        let id = world.add_group_object(group, object).unwrap();
        let object = world.get_object(id).unwrap();
        let world_position = world
            .group_model_matrix(object)
            .transform_point3(Vec3::ZERO);

        assert_eq!(world_position, Vec3::new(10.0, 2.0, 0.0));
    }

    #[test]
    fn removed_object_ids_do_not_alias_objects_added_later() {
        let mut world = World::new();
        let first = world.add_object(RenderObject::new(
            Transform::from_translation(Vec3::X),
            MeshId(0),
            MaterialId(0),
        ));
        let second = world.add_object(RenderObject::new(
            Transform::from_translation(Vec3::Y),
            MeshId(0),
            MaterialId(0),
        ));

        world.remove_object(first).unwrap();
        let third = world.add_object(RenderObject::new(
            Transform::from_translation(Vec3::Z),
            MeshId(0),
            MaterialId(0),
        ));

        assert!(world.get_object(first).is_none());
        assert_eq!(
            world.get_object(second).unwrap().transform.position,
            Vec3::Y
        );
        assert_eq!(world.get_object(third).unwrap().transform.position, Vec3::Z);
    }

    #[test]
    fn duplicate_standalone_object_is_offset_and_keeps_source_intact() {
        let mut world = World::new();
        let source = world.add_object(RenderObject::new(
            Transform::from_translation(Vec3::Y),
            MeshId(0),
            MaterialId(0),
        ));

        let copy = world.duplicate_object(source).unwrap();

        assert_ne!(copy, source);
        assert_eq!(
            world.get_object(source).unwrap().transform.position,
            Vec3::Y
        );
        assert_eq!(
            world.get_object(copy).unwrap().transform.position,
            Vec3::Y + Vec3::X
        );
    }

    #[test]
    fn removing_model_group_removes_its_parts_without_invalidating_other_ids() {
        let mut world = World::new();
        let first_group =
            world.add_model_group("First", PathBuf::from("first.glb"), Transform::default());
        let first_part = world
            .add_group_object(
                first_group,
                RenderObject::new(Transform::default(), MeshId(0), MaterialId(0)),
            )
            .unwrap();
        let second_group =
            world.add_model_group("Second", PathBuf::from("second.glb"), Transform::default());
        let second_part = world
            .add_group_object(
                second_group,
                RenderObject::new(Transform::default(), MeshId(0), MaterialId(0)),
            )
            .unwrap();

        world.remove_model_group(first_group).unwrap();

        assert!(world.get_object(first_part).is_none());
        assert!(world.model_group(first_group).is_none());
        assert!(world.get_object(second_part).is_some());
        assert!(world.model_group(second_group).is_some());
        assert_eq!(world.model_group_ids(), &[second_group]);
    }

    #[test]
    fn duplicate_group_creates_new_stable_ids_and_copies_children() {
        let mut world = World::new();
        let group = world.add_model_group(
            "Vehicle",
            PathBuf::from("vehicle.glb"),
            Transform::default(),
        );
        let part = world
            .add_group_object(
                group,
                RenderObject::new(Transform::default(), MeshId(1), MaterialId(2)).with_name("Body"),
            )
            .unwrap();

        let copy = world.duplicate_model_group(group).unwrap();
        let copy_part = world.model_group(copy).unwrap().objects[0];

        assert_ne!(copy, group);
        assert_ne!(copy_part, part);
        assert_eq!(world.get_object(copy_part).unwrap().name, "Body");
        assert_eq!(
            world.get_object(copy_part).unwrap().model_group(),
            Some(copy)
        );
        assert_eq!(world.model_group(copy).unwrap().transform.position, Vec3::X);
    }

    #[test]
    fn nested_model_group_transforms_are_composed() {
        let mut world = World::new();
        let parent = world.add_model_group(
            "Parent",
            PathBuf::from("parent.glb"),
            Transform::from_translation(Vec3::new(10.0, 0.0, 0.0)),
        );
        let child = world.add_model_group(
            "Child",
            PathBuf::from("child.glb"),
            Transform::from_translation(Vec3::new(0.0, 2.0, 0.0)),
        );
        world.set_model_group_parent(child, Some(parent)).unwrap();
        let object = RenderObject::new(
            Transform::from_translation(Vec3::Z),
            MeshId(0),
            MaterialId(0),
        );
        let object_id = world.add_group_object(child, object).unwrap();
        let position = world
            .group_model_matrix(world.get_object(object_id).unwrap())
            .transform_point3(Vec3::ZERO);

        assert_eq!(position, Vec3::new(10.0, 2.0, 1.0));
    }

    #[test]
    fn parent_transform_change_propagates_to_nested_groups() {
        let mut world = World::new();
        let parent = world.add_empty_node(
            "Parent",
            Transform::from_translation(Vec3::new(10.0, 0.0, 0.0)),
        );
        let child = world.add_empty_node(
            "Child",
            Transform::from_translation(Vec3::new(0.0, 3.0, 0.0)),
        );
        world.set_model_group_parent(child, Some(parent)).unwrap();

        let before = world.model_group_world_matrix(child);
        world.model_group_mut(parent).unwrap().transform.position = Vec3::new(20.0, 5.0, 0.0);
        let after = world.model_group_world_matrix(child);

        assert_eq!(
            before.transform_point3(Vec3::ZERO),
            Vec3::new(10.0, 3.0, 0.0)
        );
        assert_eq!(
            after.transform_point3(Vec3::ZERO),
            Vec3::new(20.0, 8.0, 0.0)
        );
    }

    #[test]
    fn world_matrix_cache_returns_current_matrix_without_mutation() {
        let mut world = World::new();
        let group = world.add_empty_node(
            "Node",
            Transform::from_translation(Vec3::new(1.0, 2.0, 3.0)),
        );

        let first = world.model_group_world_matrix(group);
        let second = world.model_group_world_matrix(group);
        world.model_group_mut(group).unwrap().transform.position = Vec3::new(4.0, 5.0, 6.0);
        let updated = world.model_group_world_matrix(group);

        assert_eq!(first, second);
        assert_eq!(
            updated.transform_point3(Vec3::ZERO),
            Vec3::new(4.0, 5.0, 6.0)
        );
    }

    #[test]
    fn removing_parent_removes_cached_descendant_world_matrices() {
        let mut world = World::new();
        let parent = world.add_empty_node("Parent", Transform::default());
        let child = world.add_empty_node("Child", Transform::from_translation(Vec3::X));
        world.set_model_group_parent(child, Some(parent)).unwrap();

        assert_eq!(
            world
                .model_group_world_matrix(child)
                .transform_point3(Vec3::ZERO),
            Vec3::X
        );
        world.remove_model_group(parent).unwrap();

        assert!(world.model_group(parent).is_none());
        assert!(world.model_group(child).is_none());
        assert_eq!(world.model_group_world_matrix(child), glam::Mat4::IDENTITY);
    }

    #[test]
    fn model_group_parenting_rejects_cycles() {
        let mut world = World::new();
        let parent =
            world.add_model_group("Parent", PathBuf::from("parent.glb"), Transform::default());
        let child =
            world.add_model_group("Child", PathBuf::from("child.glb"), Transform::default());
        world.set_model_group_parent(child, Some(parent)).unwrap();

        assert!(!world.can_set_model_group_parent(parent, Some(child)));
        assert!(world.set_model_group_parent(parent, Some(child)).is_err());
        assert!(world.set_model_group_parent(parent, Some(parent)).is_err());
    }

    #[test]
    fn reparenting_preserves_the_world_transform() {
        let mut world = World::new();
        let old_parent = world.add_empty_node(
            "Old parent",
            Transform::new(
                Vec3::new(8.0, 0.0, 0.0),
                Quat::from_rotation_y(0.4),
                Vec3::splat(1.5),
            ),
        );
        let new_parent = world.add_empty_node(
            "New parent",
            Transform::new(
                Vec3::new(-3.0, 2.0, 0.0),
                Quat::from_rotation_x(-0.2),
                Vec3::splat(0.75),
            ),
        );
        let child = world.add_empty_node(
            "Child",
            Transform::new(
                Vec3::new(1.0, 4.0, 0.0),
                Quat::from_rotation_z(0.3),
                Vec3::splat(0.8),
            ),
        );
        world
            .set_model_group_parent(child, Some(old_parent))
            .unwrap();
        let before = world.model_group_world_matrix(child);

        world
            .reparent_model_group_preserving_world(child, Some(new_parent))
            .unwrap();
        let after = world.model_group_world_matrix(child);

        for (before, after) in before.to_cols_array().iter().zip(after.to_cols_array()) {
            assert!((before - after).abs() < 1.0e-5);
        }
    }

    #[test]
    fn empty_nodes_have_no_asset_and_duplicate_with_their_subtree() {
        let mut world = World::new();
        let parent = world.add_empty_node("Root", Transform::from_translation(Vec3::X));
        let child = world.add_empty_node("Nested", Transform::from_translation(Vec3::Y));
        world.set_model_group_parent(child, Some(parent)).unwrap();

        let copy = world.duplicate_model_group(parent).unwrap();
        let copied_child = world
            .model_group_ids()
            .iter()
            .copied()
            .find(|&id| world.model_group_parent(id) == Some(copy))
            .unwrap();

        assert!(world.model_group(parent).unwrap().source_path.is_none());
        assert!(world.model_group(copy).unwrap().source_path.is_none());
        assert_eq!(world.model_group(copied_child).unwrap().name, "Nested");
    }

    #[test]
    fn reparenting_rejects_transforms_that_require_shear() {
        let mut world = World::new();
        let parent = world.add_empty_node(
            "Nonuniform parent",
            Transform::new(Vec3::ZERO, Quat::IDENTITY, Vec3::new(2.0, 1.0, 1.0)),
        );
        let child = world.add_empty_node(
            "Rotated child",
            Transform::new(Vec3::ZERO, Quat::from_rotation_z(0.5), Vec3::ONE),
        );
        let original = world.model_group(child).unwrap().transform;

        assert!(
            world
                .reparent_model_group_preserving_world(child, Some(parent))
                .is_err()
        );
        assert_eq!(world.model_group_parent(child), None);
        assert_eq!(
            world.model_group(child).unwrap().transform.rotation,
            original.rotation
        );
    }

    #[test]
    fn removing_model_group_removes_its_nested_groups() {
        let mut world = World::new();
        let parent =
            world.add_model_group("Parent", PathBuf::from("parent.glb"), Transform::default());
        let child =
            world.add_model_group("Child", PathBuf::from("child.glb"), Transform::default());
        world.set_model_group_parent(child, Some(parent)).unwrap();
        let object = world
            .add_group_object(
                child,
                RenderObject::new(Transform::default(), MeshId(0), MaterialId(0)),
            )
            .unwrap();

        world.remove_model_group(parent).unwrap();

        assert!(world.model_group(parent).is_none());
        assert!(world.model_group(child).is_none());
        assert!(world.get_object(object).is_none());
    }

    #[test]
    fn duplicating_model_group_copies_its_nested_groups() {
        let mut world = World::new();
        let parent = world.add_model_group(
            "Parent",
            PathBuf::from("parent.glb"),
            Transform::from_translation(Vec3::new(2.0, 0.0, 0.0)),
        );
        let child = world.add_model_group(
            "Child",
            PathBuf::from("child.glb"),
            Transform::from_translation(Vec3::new(0.0, 3.0, 0.0)),
        );
        world.set_model_group_parent(child, Some(parent)).unwrap();
        world
            .add_group_object(
                child,
                RenderObject::new(Transform::default(), MeshId(0), MaterialId(0)),
            )
            .unwrap();

        let copy = world.duplicate_model_group(parent).unwrap();
        let copied_child = world
            .model_group_ids()
            .iter()
            .copied()
            .find(|&id| world.model_group_parent(id) == Some(copy))
            .unwrap();

        assert_eq!(world.model_group(copy).unwrap().name, "Parent Copy");
        assert_eq!(world.model_group(copied_child).unwrap().name, "Child");
        assert_eq!(
            world
                .model_group_world_matrix(copied_child)
                .transform_point3(Vec3::ZERO),
            Vec3::new(3.0, 3.0, 0.0)
        );
        assert_eq!(world.model_group(copied_child).unwrap().objects.len(), 1);
    }
}
