use super::physics::{append_colliders, has_collider_component};
use super::*;

impl World {
    pub(super) fn prepare_trigger_update(
        &self,
        scratch: &mut WorldUpdateScratch,
    ) -> Result<(), String> {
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

    pub(super) fn commit_trigger_update(&mut self, scratch: &mut WorldUpdateScratch) {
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

    pub(super) fn prepare_trigger_actions(&self, scratch: &mut WorldUpdateScratch) {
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
}
