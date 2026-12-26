use glam::{Mat4, Vec3};

use crate::core::{MATERIAL_DEFAULT, MaterialId};
use crate::math::Transform;
use crate::scene::entity::{
    ObjectComponent, RenderObject, apply_components, validate_component_set,
};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

pub(crate) use physics::validate_physics_body_transform;
use physics::{PhysicsBodyStep, step_scene_physics_body};

mod animation;
mod hierarchy;
mod lights;
mod physics;
mod triggers;
mod update;

pub use animation::{
    AnimationKeyboardControl, DEFAULT_ANIMATION_CROSSFADE_SECONDS, MAX_ANIMATION_CROSSFADE_SECONDS,
    ModelAnimationClip, ModelAnimationPlayback, ModelAnimationTransition,
};
pub use hierarchy::ModelGroup;
pub use lights::{LocalLight, LocalLightKind};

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
}

#[cfg(test)]
mod tests;
