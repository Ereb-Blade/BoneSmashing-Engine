use glam::Mat4;

use crate::core::{MaterialId, MeshId};
use crate::scene::Transform;

#[derive(Clone, Debug)]
pub struct GltfNodeInfo {
    pub name: String,
    pub parent_index: Option<usize>,
    pub transform: Transform,
}

#[derive(Debug)]
pub struct GltfPrimitiveInstance {
    pub name: String,
    pub mesh_id: MeshId,
    pub material_id: MaterialId,
    pub node_index: usize,
    pub node_transform: Mat4,
    pub skin_matrices: Vec<Mat4>,
    pub morph_weights: Vec<f32>,
    pub morph_target_names: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct GltfAnimationInfo {
    pub name: String,
    pub duration: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnimationClipSample {
    pub clip_index: usize,
    pub time: f32,
}
