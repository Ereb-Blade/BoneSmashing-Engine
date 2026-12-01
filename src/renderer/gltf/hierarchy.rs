use std::collections::HashMap;

use glam::{Mat4, Quat, Vec3};

use crate::core::{MaterialId, MeshId};
use crate::renderer::gltf_types::{GltfAnimationInfo, GltfPrimitiveInstance};

use super::GltfPrimitiveData;
use super::animation::{
    AnimationChannelData, AnimationClipData, AnimationInstanceData, AnimationPath, Interpolation,
    NodePose, SkinData,
};

pub(super) fn instance_name(
    node: &gltf::Node<'_>,
    mesh: &gltf::Mesh<'_>,
    primitive_index: usize,
) -> String {
    let node_name = node.name().map(str::trim).filter(|name| !name.is_empty());
    let mesh_name = mesh.name().map(str::trim).filter(|name| !name.is_empty());
    let base_name = match (node_name, mesh_name) {
        (Some(node_name), Some(mesh_name)) if node_name != mesh_name => {
            format!("{node_name} / {mesh_name}")
        }
        (Some(name), _) | (_, Some(name)) => name.to_owned(),
        (None, None) => format!("Node {}", node.index() + 1),
    };
    if mesh.primitives().len() > 1 {
        format!("{base_name} - primitive {}", primitive_index + 1)
    } else {
        base_name
    }
}

pub(super) fn read_morph_target_names(extras: Option<&str>, target_count: usize) -> Vec<String> {
    let names = extras
        .and_then(|extras| serde_json::from_str::<serde_json::Value>(extras).ok())
        .and_then(|extras| extras.get("targetNames")?.as_array().cloned())
        .unwrap_or_default();
    (0..target_count)
        .map(|index| {
            names
                .get(index)
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("Target {}", index + 1))
        })
        .collect()
}

pub(super) fn read_nodes(
    document: &gltf::Document,
) -> Result<(Vec<NodePose>, Vec<Option<usize>>), String> {
    let mut nodes = Vec::new();
    let mut parents = vec![None; document.nodes().len()];
    for node in document.nodes() {
        let matrix = Mat4::from_cols_array_2d(&node.transform().matrix());
        if matrix
            .to_cols_array()
            .iter()
            .any(|value| !value.is_finite())
        {
            return Err(format!(
                "node '{}' has a non-finite transform",
                node.name().unwrap_or("unnamed")
            ));
        }
        let (translation, rotation, scale) = node.transform().decomposed();
        let rotation = Quat::from_array(rotation);
        if !translation.iter().all(|value| value.is_finite())
            || !scale.iter().all(|value| value.is_finite())
            || !rotation.is_finite()
            || rotation.length_squared() <= f32::EPSILON
        {
            return Err(format!(
                "node '{}' has an invalid rotation",
                node.name().unwrap_or("unnamed")
            ));
        }
        nodes.push(NodePose {
            translation: Vec3::from_array(translation),
            rotation: rotation.normalize(),
            scale: Vec3::from_array(scale),
            matrix,
            animated: false,
        });
        for child in node.children() {
            let parent = &mut parents[child.index()];
            if parent.replace(node.index()).is_some() {
                return Err(format!(
                    "node '{}' has more than one parent",
                    child.name().unwrap_or("unnamed")
                ));
            }
        }
    }
    Ok((nodes, parents))
}

pub(super) fn read_skins(
    document: &gltf::Document,
    buffers: &[gltf::buffer::Data],
) -> Result<Vec<SkinData>, String> {
    document
        .skins()
        .map(|skin| {
            let joints = skin.joints().map(|joint| joint.index()).collect::<Vec<_>>();
            if joints.is_empty() {
                return Err(format!(
                    "skin '{}' does not contain any joints",
                    skin.name().unwrap_or("unnamed")
                ));
            }
            let reader = skin.reader(|buffer| {
                buffers
                    .get(buffer.index())
                    .map(|buffer_data| buffer_data.0.as_slice())
            });
            let inverse_bind_matrices = reader
                .read_inverse_bind_matrices()
                .map(|matrices| {
                    matrices
                        .map(|matrix| Mat4::from_cols_array_2d(&matrix))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_else(|| vec![Mat4::IDENTITY; joints.len()]);
            if inverse_bind_matrices.len() != joints.len()
                || inverse_bind_matrices.iter().any(|matrix| {
                    matrix
                        .to_cols_array()
                        .iter()
                        .any(|value| !value.is_finite())
                })
            {
                return Err(format!(
                    "skin '{}' has invalid inverse bind matrices",
                    skin.name().unwrap_or("unnamed")
                ));
            }
            Ok(SkinData {
                joints,
                inverse_bind_matrices,
            })
        })
        .collect()
}

pub(super) fn read_animations(
    document: &gltf::Document,
    buffers: &[gltf::buffer::Data],
) -> Result<(Vec<AnimationClipData>, Vec<GltfAnimationInfo>), String> {
    use gltf::animation::util::ReadOutputs;

    let mut clips = Vec::new();
    let mut infos = Vec::new();
    for animation in document.animations() {
        let mut channels = Vec::new();
        let mut duration = 0.0_f32;
        for channel in animation.channels() {
            let reader = channel.reader(|buffer| {
                buffers
                    .get(buffer.index())
                    .map(|buffer_data| buffer_data.0.as_slice())
            });
            let times = reader
                .read_inputs()
                .ok_or_else(|| "animation channel is missing input keyframes".to_owned())?
                .collect::<Vec<_>>();
            if times.is_empty()
                || times.iter().any(|time| !time.is_finite() || *time < 0.0)
                || times.windows(2).any(|pair| pair[0] >= pair[1])
            {
                return Err(format!(
                    "animation '{}' has invalid keyframe times",
                    animation.name().unwrap_or("unnamed")
                ));
            }
            duration = duration.max(*times.last().unwrap());
            let path = match channel.target().property() {
                gltf::animation::Property::Translation => AnimationPath::Translation,
                gltf::animation::Property::Rotation => AnimationPath::Rotation,
                gltf::animation::Property::Scale => AnimationPath::Scale,
                gltf::animation::Property::MorphTargetWeights => AnimationPath::MorphTargetWeights,
            };
            if channel.target().node().index() >= document.nodes().len() {
                return Err(format!(
                    "animation '{}' targets a missing node",
                    animation.name().unwrap_or("unnamed")
                ));
            }
            let sampler = channel.sampler();
            let interpolation = match sampler.interpolation() {
                gltf::animation::Interpolation::Step => Interpolation::Step,
                gltf::animation::Interpolation::Linear => Interpolation::Linear,
                gltf::animation::Interpolation::CubicSpline => Interpolation::CubicSpline,
            };
            let outputs = reader
                .read_outputs()
                .ok_or_else(|| "animation channel is missing output values".to_owned())?;
            let mut morph_values = None;
            let values = match (path, outputs) {
                (AnimationPath::Translation, ReadOutputs::Translations(values)) => values
                    .map(|value| [value[0], value[1], value[2], 0.0])
                    .collect::<Vec<_>>(),
                (AnimationPath::Scale, ReadOutputs::Scales(values)) => values
                    .map(|value| [value[0], value[1], value[2], 0.0])
                    .collect::<Vec<_>>(),
                (AnimationPath::Rotation, ReadOutputs::Rotations(values)) => {
                    values.into_f32().collect::<Vec<_>>()
                }
                (AnimationPath::MorphTargetWeights, ReadOutputs::MorphTargetWeights(values)) => {
                    let values = values.into_f32().collect::<Vec<_>>();
                    morph_values = Some(values);
                    Vec::new()
                }
                _ => {
                    return Err(format!(
                        "animation '{}' has output data incompatible with its target",
                        animation.name().unwrap_or("unnamed")
                    ));
                }
            };
            let expected_values = if matches!(interpolation, Interpolation::CubicSpline) {
                times.len().checked_mul(3)
            } else {
                Some(times.len())
            };
            if matches!(path, AnimationPath::MorphTargetWeights) {
                if morph_values.as_ref().is_none_or(|values| {
                    values.is_empty() || values.iter().any(|value| !value.is_finite())
                }) {
                    return Err(format!(
                        "animation '{}' has invalid morph target weight output",
                        animation.name().unwrap_or("unnamed")
                    ));
                }
            } else if expected_values != Some(values.len())
                || values.iter().flatten().any(|value| !value.is_finite())
                || matches!(path, AnimationPath::Rotation)
                    && (0..times.len()).any(|index| {
                        let value = values[if matches!(interpolation, Interpolation::CubicSpline) {
                            index * 3 + 1
                        } else {
                            index
                        }];
                        Quat::from_array(value).length_squared() <= f32::EPSILON
                    })
            {
                return Err(format!(
                    "animation '{}' has invalid channel output values",
                    animation.name().unwrap_or("unnamed")
                ));
            }
            channels.push(AnimationChannelData {
                node_index: channel.target().node().index(),
                path,
                interpolation,
                times,
                values,
                morph_values,
            });
        }
        infos.push(GltfAnimationInfo {
            name: animation.name().unwrap_or("unnamed").to_owned(),
            duration,
        });
        clips.push(AnimationClipData { channels });
    }
    Ok((clips, infos))
}

pub(super) fn calculate_global_transforms(
    nodes: &[NodePose],
    parents: &[Option<usize>],
) -> Result<Vec<Mat4>, String> {
    let mut globals = Vec::new();
    let mut computed = Vec::new();
    let mut visiting = Vec::new();
    calculate_global_transforms_into(nodes, parents, &mut globals, &mut computed, &mut visiting)?;
    Ok(globals)
}

pub(super) fn calculate_global_transforms_into(
    nodes: &[NodePose],
    parents: &[Option<usize>],
    globals: &mut Vec<Mat4>,
    computed: &mut Vec<bool>,
    visiting: &mut Vec<bool>,
) -> Result<(), String> {
    fn calculate(
        index: usize,
        nodes: &[NodePose],
        parents: &[Option<usize>],
        globals: &mut [Mat4],
        computed: &mut [bool],
        visiting: &mut [bool],
    ) -> Result<Mat4, String> {
        if computed[index] {
            return Ok(globals[index]);
        }
        if visiting[index] {
            return Err("node hierarchy contains a cycle".to_owned());
        }
        visiting[index] = true;
        let local = nodes[index].matrix();
        let global = if let Some(parent) = parents[index] {
            if parent >= nodes.len() {
                return Err(format!("node {index} references missing parent {parent}"));
            }
            calculate(parent, nodes, parents, globals, computed, visiting)? * local
        } else {
            local
        };
        visiting[index] = false;
        if global
            .to_cols_array()
            .iter()
            .any(|value| !value.is_finite())
        {
            return Err(format!("node {index} has a non-finite world transform"));
        }
        globals[index] = global;
        computed[index] = true;
        Ok(global)
    }

    if nodes.len() != parents.len() {
        return Err("node and parent arrays have different lengths".to_owned());
    }
    globals.resize(nodes.len(), Mat4::IDENTITY);
    computed.resize(nodes.len(), false);
    computed.fill(false);
    visiting.resize(nodes.len(), false);
    visiting.fill(false);
    for index in 0..nodes.len() {
        calculate(index, nodes, parents, globals, computed, visiting)?;
    }
    Ok(())
}

pub(super) fn build_instances(
    instances: &[AnimationInstanceData],
    globals: &[Mat4],
    skins: &[SkinData],
    mesh_ids: &[MeshId],
    material_ids: &[MaterialId],
) -> Result<Vec<GltfPrimitiveInstance>, String> {
    instances
        .iter()
        .map(|instance| {
            let node_transform = *globals
                .get(instance.node_index)
                .ok_or_else(|| "model instance references a missing node".to_owned())?;
            let skin_matrices = if let Some(skin_index) = instance.skin_index {
                let skin = skins
                    .get(skin_index)
                    .ok_or_else(|| "model instance references a missing skin".to_owned())?;
                let inverse_mesh = node_transform.inverse();
                if !inverse_mesh.is_finite() {
                    return Err("skinned mesh node has a non-invertible transform".to_owned());
                }
                skin.joints
                    .iter()
                    .zip(&skin.inverse_bind_matrices)
                    .map(|(&joint, inverse_bind)| {
                        let joint_transform = globals
                            .get(joint)
                            .ok_or_else(|| "skin references a missing joint node".to_owned())?;
                        let matrix = inverse_mesh * *joint_transform * *inverse_bind;
                        if matrix
                            .to_cols_array()
                            .iter()
                            .any(|value| !value.is_finite())
                        {
                            return Err("skin contains a non-finite joint matrix".to_owned());
                        }
                        Ok(matrix)
                    })
                    .collect::<Result<Vec<_>, String>>()?
            } else {
                Vec::new()
            };
            let mesh_id = *mesh_ids
                .get(instance.primitive_index)
                .ok_or_else(|| "model instance references a missing primitive".to_owned())?;
            let material_id = *material_ids
                .get(instance.primitive_index)
                .ok_or_else(|| "model primitive references a missing material".to_owned())?;
            Ok(GltfPrimitiveInstance {
                name: instance.name.clone(),
                mesh_id,
                material_id,
                node_index: instance.node_index,
                node_transform,
                skin_matrices,
                morph_weights: instance.morph_weights.clone(),
                morph_target_names: instance.morph_target_names.clone(),
            })
        })
        .collect()
}

pub(super) fn collect_node_instances(
    node: gltf::Node<'_>,
    primitive_indices: &HashMap<(usize, usize), usize>,
    skins: &[SkinData],
    primitives: &[GltfPrimitiveData],
    instances: &mut Vec<AnimationInstanceData>,
) -> Result<(), String> {
    let node_index = node.index();
    let skin_index = node.skin().map(|skin| skin.index());
    if let Some(skin_index) = skin_index {
        let skin = skins.get(skin_index).ok_or_else(|| {
            format!(
                "node '{}' references a missing skin",
                node.name().unwrap_or("unnamed")
            )
        })?;
        if skin.joints.is_empty() {
            return Err(format!("skin {skin_index} does not contain any joints"));
        }
    }
    if let Some(mesh) = node.mesh() {
        for (primitive_index, _) in mesh.primitives().enumerate() {
            let primitive_data_index = primitive_indices
                .get(&(mesh.index(), primitive_index))
                .copied()
                .ok_or_else(|| format!("mesh '{}' primitive was not imported", mesh.index()))?;
            if let Some(skin_index) = skin_index {
                let skin_vertex_data = &primitives[primitive_data_index].mesh.skin_vertices;
                if skin_vertex_data.iter().any(|vertex| {
                    vertex.weights.iter().any(|&weight| weight > 0.0)
                        && vertex
                            .joints
                            .iter()
                            .zip(vertex.weights)
                            .any(|(&joint, weight)| {
                                weight > 0.0 && joint as usize >= skins[skin_index].joints.len()
                            })
                }) || skin_vertex_data
                    .iter()
                    .all(|vertex| vertex.weights.iter().all(|&weight| weight == 0.0))
                {
                    return Err(format!(
                        "node '{}' has skinning data incompatible with skin {skin_index}",
                        node.name().unwrap_or("unnamed")
                    ));
                }
            }
            instances.push(AnimationInstanceData {
                name: instance_name(&node, &mesh, primitive_index),
                primitive_index: primitive_data_index,
                node_index,
                skin_index,
                morph_weights: node
                    .weights()
                    .or_else(|| mesh.weights())
                    .map(|weights| weights.to_vec())
                    .unwrap_or_else(|| {
                        vec![0.0; primitives[primitive_data_index].mesh.morph_targets.len()]
                    }),
                morph_target_names: primitives[primitive_data_index]
                    .mesh
                    .morph_targets
                    .iter()
                    .map(|target| target.name.clone())
                    .collect(),
            });
        }
    }

    for child in node.children() {
        collect_node_instances(child, primitive_indices, skins, primitives, instances)?;
    }
    Ok(())
}
