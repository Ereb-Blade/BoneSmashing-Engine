use super::*;

pub(super) fn append_colliders(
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

pub(super) fn has_collider_component(components: &[ObjectComponent]) -> bool {
    components.iter().any(|component| {
        matches!(
            component,
            ObjectComponent::BoxCollider { .. }
                | ObjectComponent::SphereCollider { .. }
                | ObjectComponent::CapsuleCollider { .. }
        )
    })
}

pub(super) fn step_scene_physics_body(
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
pub(super) struct PhysicsBodyStep {
    pub(super) transform: Transform,
    pub(super) body_component_index: usize,
    pub(super) velocity: [f32; 3],
    pub(super) gravity: f32,
    pub(super) grounded: bool,
    pub(super) changed: bool,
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

impl World {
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

    pub(super) fn collect_staged_physics_colliders(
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
}
