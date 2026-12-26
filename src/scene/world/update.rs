use super::*;

impl World {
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
}
