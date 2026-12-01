use glam::{Mat4, Quat, Vec3};

use crate::core::{MaterialId, MeshId};
use crate::renderer::gltf_types::{
    AnimationClipSample, GltfAnimationInfo, GltfNodeInfo, GltfPrimitiveInstance,
};
use crate::scene::Transform;

#[cfg(test)]
use super::hierarchy::calculate_global_transforms;
use super::hierarchy::calculate_global_transforms_into;

#[derive(Debug)]
pub struct LoadedGltfModel {
    pub instances: Vec<GltfPrimitiveInstance>,
    pub node_hierarchy: Vec<GltfNodeInfo>,
    pub animations: Vec<GltfAnimationInfo>,
    pub(super) animation_data: Option<GltfAnimationData>,
}

impl LoadedGltfModel {
    #[cfg(test)]
    pub fn sample_animation(
        &self,
        animation_index: usize,
        time: f32,
    ) -> Result<Vec<GltfPrimitiveInstance>, String> {
        let data = self
            .animation_data
            .as_ref()
            .ok_or_else(|| "model does not contain skeletal animation data".to_owned())?;
        data.sample(animation_index, time)
    }

    #[cfg(test)]
    pub fn sample_animation_into(
        &mut self,
        animation_index: usize,
        time: f32,
        output: &mut Vec<GltfPrimitiveInstance>,
    ) -> Result<(), String> {
        self.sample_animation_with_nodes_into(animation_index, time, output, &mut Vec::new())
    }

    pub fn sample_animation_with_nodes_into(
        &mut self,
        animation_index: usize,
        time: f32,
        output: &mut Vec<GltfPrimitiveInstance>,
        node_transforms: &mut Vec<(usize, Transform)>,
    ) -> Result<(), String> {
        let data = self
            .animation_data
            .as_mut()
            .ok_or_else(|| "model does not contain skeletal animation data".to_owned())?;
        data.sample_into(animation_index, time, output, node_transforms)
    }

    pub fn sample_blended_animations_with_nodes_into(
        &mut self,
        from: AnimationClipSample,
        to: AnimationClipSample,
        blend_weight: f32,
        output: &mut Vec<GltfPrimitiveInstance>,
        node_transforms: &mut Vec<(usize, Transform)>,
    ) -> Result<(), String> {
        let data = self
            .animation_data
            .as_mut()
            .ok_or_else(|| "model does not contain skeletal animation data".to_owned())?;
        data.sample_blended_into(from, to, blend_weight, output, node_transforms)
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct NodePose {
    pub(super) translation: Vec3,
    pub(super) rotation: Quat,
    pub(super) scale: Vec3,
    pub(super) matrix: Mat4,
    pub(super) animated: bool,
}

impl NodePose {
    pub(super) fn matrix(self) -> Mat4 {
        if self.animated {
            Mat4::from_scale_rotation_translation(self.scale, self.rotation, self.translation)
        } else {
            self.matrix
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) enum AnimationPath {
    Translation,
    Rotation,
    Scale,
    MorphTargetWeights,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Interpolation {
    Step,
    Linear,
    CubicSpline,
}

#[derive(Debug)]
pub(super) struct AnimationChannelData {
    pub(super) node_index: usize,
    pub(super) path: AnimationPath,
    pub(super) interpolation: Interpolation,
    pub(super) times: Vec<f32>,
    pub(super) values: Vec<[f32; 4]>,
    pub(super) morph_values: Option<Vec<f32>>,
}

#[derive(Debug)]
pub(super) struct AnimationClipData {
    pub(super) channels: Vec<AnimationChannelData>,
}

#[derive(Debug)]
pub(super) struct SkinData {
    pub(super) joints: Vec<usize>,
    pub(super) inverse_bind_matrices: Vec<Mat4>,
}

#[derive(Debug)]
pub(super) struct AnimationInstanceData {
    pub(super) name: String,
    pub(super) primitive_index: usize,
    pub(super) node_index: usize,
    pub(super) skin_index: Option<usize>,
    pub(super) morph_weights: Vec<f32>,
    pub(super) morph_target_names: Vec<String>,
}

#[derive(Debug)]
pub(super) struct GltfAnimationData {
    pub(super) base_nodes: Vec<NodePose>,
    pub(super) base_morph_weights: Vec<Vec<f32>>,
    pub(super) parents: Vec<Option<usize>>,
    pub(super) skins: Vec<SkinData>,
    pub(super) instances: Vec<AnimationInstanceData>,
    pub(super) clips: Vec<AnimationClipData>,
    pub(super) animation_infos: Vec<GltfAnimationInfo>,
    pub(super) mesh_ids: Vec<MeshId>,
    pub(super) material_ids: Vec<MaterialId>,
    pub(super) sample_nodes: Vec<NodePose>,
    pub(super) sample_morph_weights: Vec<Vec<f32>>,
    pub(super) blend_nodes: Vec<NodePose>,
    pub(super) blend_morph_weights: Vec<Vec<f32>>,
    pub(super) sample_globals: Vec<Mat4>,
    pub(super) sample_computed: Vec<bool>,
    pub(super) sample_visiting: Vec<bool>,
}

#[derive(Clone, Copy)]
struct AnimationPoseSource<'a> {
    base_nodes: &'a [NodePose],
    base_morph_weights: &'a [Vec<f32>],
    clips: &'a [AnimationClipData],
    animation_infos: &'a [GltfAnimationInfo],
}

impl AnimationPoseSource<'_> {
    pub(super) fn sample(
        self,
        animation: AnimationClipSample,
        nodes: &mut Vec<NodePose>,
        morph_weights: &mut Vec<Vec<f32>>,
    ) -> Result<(), String> {
        if !animation.time.is_finite() {
            return Err("animation time must be finite".to_owned());
        }
        let clip = self
            .clips
            .get(animation.clip_index)
            .ok_or_else(|| format!("animation index {} is out of range", animation.clip_index))?;
        let duration = self
            .animation_infos
            .get(animation.clip_index)
            .ok_or_else(|| format!("animation index {} is out of range", animation.clip_index))?
            .duration;
        nodes.clear();
        nodes.extend_from_slice(self.base_nodes);
        morph_weights.resize_with(self.base_morph_weights.len(), Vec::new);
        morph_weights.truncate(self.base_morph_weights.len());
        for (sampled, base) in morph_weights.iter_mut().zip(self.base_morph_weights) {
            sampled.clear();
            sampled.extend_from_slice(base);
        }
        apply_animation_channels(clip, duration, animation.time, nodes, morph_weights)
    }
}

impl GltfAnimationData {
    #[cfg(test)]
    fn sample(
        &self,
        animation_index: usize,
        time: f32,
    ) -> Result<Vec<GltfPrimitiveInstance>, String> {
        if !time.is_finite() {
            return Err("animation time must be finite".to_owned());
        }
        let clip = self
            .clips
            .get(animation_index)
            .ok_or_else(|| format!("animation index {animation_index} is out of range"))?;
        let mut nodes = self.base_nodes.clone();
        let mut morph_weights = self.base_morph_weights.clone();
        let duration = self.animation_infos[animation_index].duration;
        apply_animation_channels(clip, duration, time, &mut nodes, &mut morph_weights)?;

        let globals = calculate_global_transforms(&nodes, &self.parents)?;
        self.instances
            .iter()
            .map(|instance| {
                let node_transform = globals[instance.node_index];
                let skin_matrices = if let Some(skin_index) = instance.skin_index {
                    let skin = &self.skins[skin_index];
                    let inverse_mesh = node_transform.inverse();
                    if !inverse_mesh.is_finite() {
                        return Err("skinned mesh node has a non-invertible transform".to_owned());
                    }
                    skin.joints
                        .iter()
                        .zip(&skin.inverse_bind_matrices)
                        .map(|(&joint, inverse_bind)| inverse_mesh * globals[joint] * *inverse_bind)
                        .collect()
                } else {
                    Vec::new()
                };
                Ok(GltfPrimitiveInstance {
                    name: instance.name.clone(),
                    mesh_id: self.mesh_ids[instance.primitive_index],
                    material_id: self.material_ids[instance.primitive_index],
                    node_index: instance.node_index,
                    node_transform,
                    skin_matrices,
                    morph_weights: morph_weights
                        .get(instance.node_index)
                        .cloned()
                        .unwrap_or_else(|| instance.morph_weights.clone()),
                    morph_target_names: instance.morph_target_names.clone(),
                })
            })
            .collect()
    }

    fn sample_into(
        &mut self,
        animation_index: usize,
        time: f32,
        output: &mut Vec<GltfPrimitiveInstance>,
        node_transforms: &mut Vec<(usize, Transform)>,
    ) -> Result<(), String> {
        AnimationPoseSource {
            base_nodes: &self.base_nodes,
            base_morph_weights: &self.base_morph_weights,
            clips: &self.clips,
            animation_infos: &self.animation_infos,
        }
        .sample(
            AnimationClipSample {
                clip_index: animation_index,
                time,
            },
            &mut self.sample_nodes,
            &mut self.sample_morph_weights,
        )?;
        self.write_sampled_pose(output, node_transforms)
    }

    fn sample_blended_into(
        &mut self,
        from: AnimationClipSample,
        to: AnimationClipSample,
        blend_weight: f32,
        output: &mut Vec<GltfPrimitiveInstance>,
        node_transforms: &mut Vec<(usize, Transform)>,
    ) -> Result<(), String> {
        if !blend_weight.is_finite() {
            return Err("animation blend weight must be finite".to_owned());
        }
        let pose_source = AnimationPoseSource {
            base_nodes: &self.base_nodes,
            base_morph_weights: &self.base_morph_weights,
            clips: &self.clips,
            animation_infos: &self.animation_infos,
        };
        pose_source.sample(from, &mut self.sample_nodes, &mut self.sample_morph_weights)?;
        pose_source.sample(to, &mut self.blend_nodes, &mut self.blend_morph_weights)?;
        let blend_weight = blend_weight.clamp(0.0, 1.0);
        if blend_weight == 0.0 {
            return self.write_sampled_pose(output, node_transforms);
        }
        if blend_weight == 1.0 {
            self.sample_nodes.clone_from(&self.blend_nodes);
            self.sample_morph_weights
                .clone_from(&self.blend_morph_weights);
            return self.write_sampled_pose(output, node_transforms);
        }
        for (from, to) in self.sample_nodes.iter_mut().zip(&self.blend_nodes) {
            if from.animated || to.animated {
                let from_pose = *from;
                *from = NodePose {
                    translation: from_pose.translation.lerp(to.translation, blend_weight),
                    rotation: from_pose
                        .rotation
                        .slerp(to.rotation, blend_weight)
                        .normalize(),
                    scale: from_pose.scale.lerp(to.scale, blend_weight),
                    matrix: Mat4::IDENTITY,
                    animated: true,
                };
            }
        }
        for (from_node, to_node) in self
            .sample_morph_weights
            .iter_mut()
            .zip(&self.blend_morph_weights)
        {
            for (from, &to) in from_node.iter_mut().zip(to_node) {
                *from += (to - *from) * blend_weight;
            }
        }
        self.write_sampled_pose(output, node_transforms)
    }

    fn write_sampled_pose(
        &mut self,
        output: &mut Vec<GltfPrimitiveInstance>,
        node_transforms: &mut Vec<(usize, Transform)>,
    ) -> Result<(), String> {
        if self
            .sample_morph_weights
            .iter()
            .flatten()
            .any(|weight| !weight.is_finite())
        {
            return Err("animation produced invalid morph target weights".to_owned());
        }
        node_transforms.clear();
        node_transforms.extend(
            self.sample_nodes
                .iter()
                .enumerate()
                .filter(|(_, node)| node.animated)
                .map(|(index, node)| {
                    (
                        index,
                        Transform::new(node.translation, node.rotation, node.scale),
                    )
                }),
        );

        calculate_global_transforms_into(
            &self.sample_nodes,
            &self.parents,
            &mut self.sample_globals,
            &mut self.sample_computed,
            &mut self.sample_visiting,
        )?;

        output.truncate(self.instances.len());
        for index in 0..self.instances.len() {
            let instance = &self.instances[index];
            let node_transform = self.sample_globals[instance.node_index];
            if index == output.len() {
                output.push(GltfPrimitiveInstance {
                    name: instance.name.clone(),
                    mesh_id: self.mesh_ids[instance.primitive_index],
                    material_id: self.material_ids[instance.primitive_index],
                    node_index: instance.node_index,
                    node_transform,
                    skin_matrices: Vec::new(),
                    morph_weights: Vec::new(),
                    morph_target_names: instance.morph_target_names.clone(),
                });
            }
            let sampled = &mut output[index];
            sampled.mesh_id = self.mesh_ids[instance.primitive_index];
            sampled.material_id = self.material_ids[instance.primitive_index];
            sampled.node_transform = node_transform;
            sampled.skin_matrices.clear();
            if let Some(skin_index) = instance.skin_index {
                let skin = &self.skins[skin_index];
                let inverse_mesh = node_transform.inverse();
                if !inverse_mesh.is_finite() {
                    return Err("skinned mesh node has a non-invertible transform".to_owned());
                }
                sampled.skin_matrices.reserve(skin.joints.len());
                for (&joint, inverse_bind) in skin.joints.iter().zip(&skin.inverse_bind_matrices) {
                    sampled
                        .skin_matrices
                        .push(inverse_mesh * self.sample_globals[joint] * *inverse_bind);
                }
            }
            sampled.morph_weights.clear();
            sampled.morph_weights.extend_from_slice(
                self.sample_morph_weights
                    .get(instance.node_index)
                    .unwrap_or(&instance.morph_weights),
            );
        }
        Ok(())
    }
}

pub(super) fn sample_morph_channel(
    channel: &AnimationChannelData,
    time: f32,
    target_count: usize,
) -> Vec<f32> {
    let Some(values) = channel.morph_values.as_ref() else {
        return vec![0.0; target_count];
    };
    let last = channel.times.len().saturating_sub(1);
    if target_count == 0 {
        return Vec::new();
    }
    let frame_value = |frame: usize| -> Option<&[f32]> {
        let offset = if matches!(channel.interpolation, Interpolation::CubicSpline) {
            frame
                .checked_mul(target_count)?
                .checked_mul(3)?
                .checked_add(target_count)?
        } else {
            frame.checked_mul(target_count)?
        };
        let block_end = offset.checked_add(target_count)?;
        values.get(offset..block_end)
    };
    if time <= channel.times[0] {
        return frame_value(0).unwrap_or(&[]).to_vec();
    }
    if time >= channel.times[last] {
        return frame_value(last).unwrap_or(&[]).to_vec();
    }
    let upper = channel.times.partition_point(|&key_time| key_time <= time);
    let lower = upper.saturating_sub(1);
    if matches!(channel.interpolation, Interpolation::Step) {
        return frame_value(lower).unwrap_or(&[]).to_vec();
    }

    let start = frame_value(lower).unwrap_or(&[]);
    let end = frame_value(upper).unwrap_or(&[]);
    let start_time = channel.times[lower];
    let end_time = channel.times[upper];
    let duration = end_time - start_time;
    let factor = ((time - start_time) / duration).clamp(0.0, 1.0);
    if matches!(channel.interpolation, Interpolation::CubicSpline) {
        let mut result = vec![0.0; target_count];
        for (index, result_value) in result.iter_mut().enumerate() {
            let out_offset = lower * target_count * 3 + target_count * 2 + index;
            let in_offset = upper * target_count * 3 + index;
            let out_tangent = values.get(out_offset).copied().unwrap_or(0.0);
            let in_tangent = values.get(in_offset).copied().unwrap_or(0.0);
            let start_value = start.get(index).copied().unwrap_or(0.0);
            let end_value = end.get(index).copied().unwrap_or(0.0);
            let t2 = factor * factor;
            let t3 = t2 * factor;
            let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
            let h10 = t3 - 2.0 * t2 + factor;
            let h01 = -2.0 * t3 + 3.0 * t2;
            let h11 = t3 - t2;
            *result_value = h00 * start_value
                + h10 * duration * out_tangent
                + h01 * end_value
                + h11 * duration * in_tangent;
        }
        return result;
    }
    (0..target_count)
        .map(|index| {
            let from = start.get(index).copied().unwrap_or(0.0);
            let to = end.get(index).copied().unwrap_or(0.0);
            from * (1.0 - factor) + to * factor
        })
        .collect()
}

pub(super) fn apply_animation_channels(
    clip: &AnimationClipData,
    duration: f32,
    time: f32,
    nodes: &mut [NodePose],
    morph_weights: &mut [Vec<f32>],
) -> Result<(), String> {
    let time = time.clamp(0.0, duration);
    for channel in &clip.channels {
        if matches!(channel.path, AnimationPath::MorphTargetWeights) {
            let weights = morph_weights
                .get_mut(channel.node_index)
                .ok_or_else(|| "animation targets a missing morph node".to_owned())?;
            let sampled = sample_morph_channel(channel, time, weights.len());
            if sampled.len() != weights.len() {
                return Err(format!(
                    "animation targets {} morph weights but node contains {}",
                    sampled.len(),
                    weights.len()
                ));
            }
            if sampled.iter().any(|weight| !weight.is_finite()) {
                return Err("animation produced invalid morph target weights".to_owned());
            }
            weights.copy_from_slice(&sampled);
            continue;
        }
        let mut value = sample_channel(channel, time);
        if matches!(channel.path, AnimationPath::Rotation) {
            let rotation = Quat::from_array(value);
            if !rotation.is_finite() || rotation.length_squared() <= f32::EPSILON {
                return Err("animation produced an invalid joint rotation".to_owned());
            }
            value = rotation.normalize().to_array();
        }
        let node = nodes
            .get_mut(channel.node_index)
            .ok_or_else(|| "animation targets a missing node".to_owned())?;
        match channel.path {
            AnimationPath::Translation => {
                node.translation = Vec3::new(value[0], value[1], value[2]);
                node.animated = true;
            }
            AnimationPath::Scale => {
                node.scale = Vec3::new(value[0], value[1], value[2]);
                node.animated = true;
            }
            AnimationPath::Rotation => {
                node.rotation = Quat::from_xyzw(value[0], value[1], value[2], value[3]).normalize();
                node.animated = true;
            }
            AnimationPath::MorphTargetWeights => {
                unreachable!("morph channels are handled before sampling")
            }
        }
    }
    Ok(())
}

pub(super) fn sample_channel(channel: &AnimationChannelData, time: f32) -> [f32; 4] {
    let last = channel.times.len() - 1;
    if time <= channel.times[0] {
        return channel_value(channel, 0);
    }
    if time >= channel.times[last] {
        return channel_value(channel, last);
    }
    let upper = channel.times.partition_point(|&key_time| key_time <= time);
    let lower = upper - 1;
    if matches!(channel.interpolation, Interpolation::Step) {
        return channel_value(channel, lower);
    }

    let start_time = channel.times[lower];
    let end_time = channel.times[upper];
    let duration = end_time - start_time;
    let factor = (time - start_time) / duration;
    let start = channel_value(channel, lower);
    let end = channel_value(channel, upper);
    if matches!(channel.interpolation, Interpolation::CubicSpline) {
        let out_tangent = channel.values[lower * 3 + 2];
        let in_tangent = channel.values[upper * 3];
        let t2 = factor * factor;
        let t3 = t2 * factor;
        let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
        let h10 = t3 - 2.0 * t2 + factor;
        let h01 = -2.0 * t3 + 3.0 * t2;
        let h11 = t3 - t2;
        let mut value = [0.0; 4];
        for index in 0..4 {
            value[index] = h00 * start[index]
                + h10 * duration * out_tangent[index]
                + h01 * end[index]
                + h11 * duration * in_tangent[index];
        }
        if matches!(channel.path, AnimationPath::Rotation) {
            let rotation = Quat::from_xyzw(value[0], value[1], value[2], value[3]).normalize();
            return rotation.to_array();
        }
        return value;
    }
    if matches!(channel.path, AnimationPath::Rotation) {
        Quat::from_array(start)
            .normalize()
            .slerp(Quat::from_array(end).normalize(), factor)
            .normalize()
            .to_array()
    } else {
        std::array::from_fn(|index| start[index] + (end[index] - start[index]) * factor)
    }
}

fn channel_value(channel: &AnimationChannelData, index: usize) -> [f32; 4] {
    channel.values[if matches!(channel.interpolation, Interpolation::CubicSpline) {
        index * 3 + 1
    } else {
        index
    }]
}
