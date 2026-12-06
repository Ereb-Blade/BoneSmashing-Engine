use glam::{Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ObjectComponent {
    Spin {
        axis: [f32; 3],
        degrees_per_second: f32,
    },
    Move {
        velocity: [f32; 3],
    },
    MoveTo {
        target_position: [f32; 3],
        speed: f32,
    },
}

impl ObjectComponent {
    pub fn validate(self) -> Result<(), String> {
        match self {
            Self::Spin {
                axis,
                degrees_per_second,
            } => {
                let axis = glam::Vec3::from_array(axis);
                if !axis.is_finite()
                    || axis.length_squared() <= f32::EPSILON
                    || !degrees_per_second.is_finite()
                    || !(-3600.0..=3600.0).contains(&degrees_per_second)
                {
                    return Err("Spin component has invalid settings".to_owned());
                }
            }
            Self::Move { velocity } => {
                let velocity = glam::Vec3::from_array(velocity);
                if !velocity.is_finite() || velocity.abs().max_element() > 10_000.0 {
                    return Err("Move component has invalid settings".to_owned());
                }
            }
            Self::MoveTo {
                target_position,
                speed,
            } => {
                let target_position = Vec3::from_array(target_position);
                if !target_position.is_finite()
                    || target_position.abs().max_element() > 100_000.0
                    || !speed.is_finite()
                    || !(0.0..=10_000.0).contains(&speed)
                {
                    return Err("Move component has invalid settings".to_owned());
                }
            }
        }
        Ok(())
    }
}

pub(crate) fn apply_components(
    transform: &mut Transform,
    components: &[ObjectComponent],
    dt: f32,
) -> bool {
    let mut changed = false;
    for component in components {
        match *component {
            ObjectComponent::Spin {
                axis,
                degrees_per_second,
            } => {
                let axis = Vec3::from_array(axis);
                if axis.is_finite()
                    && axis.length_squared() > f32::EPSILON
                    && degrees_per_second.is_finite()
                {
                    let delta = Quat::from_axis_angle(
                        axis.normalize(),
                        degrees_per_second.to_radians() * dt,
                    );
                    transform.rotation = delta * transform.rotation;
                    changed = true;
                }
            }
            ObjectComponent::Move { velocity } => {
                let velocity = Vec3::from_array(velocity);
                if velocity.is_finite() {
                    transform.position += velocity * dt;
                    changed = true;
                }
            }
            ObjectComponent::MoveTo {
                target_position,
                speed,
            } => {
                let target = Vec3::from_array(target_position);
                if !target.is_finite() || !speed.is_finite() || speed <= 0.0 {
                    continue;
                }
                let offset = target - transform.position;
                let distance = offset.length();
                if distance <= f32::EPSILON {
                    continue;
                }
                let step = speed * dt;
                if !step.is_finite() || step <= 0.0 {
                    continue;
                }
                if step >= distance {
                    transform.position = target;
                } else {
                    transform.position += offset * (step / distance);
                }
                changed = true;
            }
        }
    }
    changed
}

use super::world::ModelGroupId;
use crate::core::{MaterialId, MeshId};
use crate::math::Transform;

#[derive(Clone, Debug)]
pub struct AssetSource {
    pub path: PathBuf,
    pub instance_index: usize,
}

#[derive(Clone, Debug)]
pub struct RenderObject {
    pub name: String,
    pub transform: Transform,
    pub mesh_id: MeshId,
    pub material_id: MaterialId,
    skin_matrices: Vec<Mat4>,
    morph_weights: Vec<f32>,
    morph_target_names: Vec<String>,
    asset_source: Option<AssetSource>,
    model_group: Option<ModelGroupId>,
    parent_node: Option<ModelGroupId>,
    components: Vec<ObjectComponent>,
}

impl RenderObject {
    pub fn new(transform: Transform, mesh_id: MeshId, material_id: MaterialId) -> Self {
        Self {
            name: String::new(),
            transform,
            mesh_id,
            material_id,
            skin_matrices: Vec::new(),
            morph_weights: Vec::new(),
            morph_target_names: Vec::new(),
            asset_source: None,
            model_group: None,
            parent_node: None,
            components: Vec::new(),
        }
    }

    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    pub fn with_asset_source(mut self, path: PathBuf, instance_index: usize) -> Self {
        self.asset_source = Some(AssetSource {
            path,
            instance_index,
        });
        self
    }

    pub fn asset_source(&self) -> Option<&AssetSource> {
        self.asset_source.as_ref()
    }

    pub fn model_group(&self) -> Option<ModelGroupId> {
        self.model_group
    }

    pub(crate) fn set_model_group(&mut self, model_group: Option<ModelGroupId>) {
        self.model_group = model_group;
    }

    pub fn parent_node(&self) -> Option<ModelGroupId> {
        self.parent_node
    }

    pub(crate) fn set_parent_node(&mut self, parent_node: Option<ModelGroupId>) {
        self.parent_node = parent_node;
    }

    pub fn components(&self) -> &[ObjectComponent] {
        &self.components
    }

    pub(crate) fn set_components(&mut self, components: Vec<ObjectComponent>) {
        self.components = components;
    }

    pub(crate) fn update_components(&mut self, dt: f32) -> bool {
        apply_components(&mut self.transform, &self.components, dt)
    }

    pub fn with_skin_matrices(mut self, skin_matrices: Vec<Mat4>) -> Self {
        self.skin_matrices = skin_matrices;
        self
    }

    pub fn with_morph_weights(mut self, morph_weights: Vec<f32>) -> Self {
        self.morph_weights = morph_weights;
        self
    }

    pub fn with_morph_target_names(mut self, names: Vec<String>) -> Self {
        self.morph_target_names = names;
        self
    }

    pub fn set_skin_matrices(&mut self, skin_matrices: &[Mat4]) {
        self.skin_matrices.clear();
        self.skin_matrices.extend_from_slice(skin_matrices);
    }

    pub fn skin_matrices(&self) -> &[Mat4] {
        &self.skin_matrices
    }

    pub fn set_morph_weights(&mut self, weights: &[f32]) {
        self.morph_weights.clear();
        self.morph_weights.extend_from_slice(weights);
    }

    pub fn morph_weights(&self) -> &[f32] {
        &self.morph_weights
    }

    pub fn morph_target_names(&self) -> &[String] {
        &self.morph_target_names
    }

    pub fn model_matrix(&self) -> Mat4 {
        self.transform.to_matrix()
    }
}
