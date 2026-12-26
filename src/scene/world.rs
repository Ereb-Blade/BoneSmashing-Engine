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

pub(crate) use physics::validate_physics_body_transform;
use physics::{PhysicsBodyStep, step_scene_physics_body};

mod animation;
mod physics;
mod triggers;
mod update;

pub use animation::{
    AnimationKeyboardControl, DEFAULT_ANIMATION_CROSSFADE_SECONDS, MAX_ANIMATION_CROSSFADE_SECONDS,
    ModelAnimationClip, ModelAnimationPlayback, ModelAnimationTransition,
};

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
mod tests;
