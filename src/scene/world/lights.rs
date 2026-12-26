use serde::{Deserialize, Serialize};

use super::*;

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

impl World {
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

    pub fn is_local_light_active(&self, index: usize) -> bool {
        let Some(light) = self.local_lights.get(index) else {
            return false;
        };
        light.enabled
            && light
                .parent()
                .is_none_or(|group_id| self.is_model_group_active(group_id))
    }
}
