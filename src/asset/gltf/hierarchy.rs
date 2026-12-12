use std::collections::{HashMap, HashSet};
use std::sync::atomic::AtomicBool;

use glam::{Mat4, Quat, Vec3};

use crate::asset::check_cancelled;
use crate::asset::gltf_types::{GltfAnimationInfo, GltfPrimitiveInstance};
use crate::core::{MaterialId, MeshId};

use super::GltfPrimitiveData;
use super::animation::{
    AnimationChannelData, AnimationClipData, AnimationInstanceData, AnimationPath, Interpolation,
    NodePose, SkinData,
};

pub(super) const MAX_GLTF_NODE_DEPTH: usize = 256;
pub(super) const MAX_GLTF_NODE_COUNT: usize = 100_000;

pub(super) fn validate_gltf_node_count(document: &gltf::Document) -> Result<(), String> {
    validate_gltf_node_count_value(document.nodes().len())
}

fn validate_gltf_node_count_value(node_count: usize) -> Result<(), String> {
    if node_count > MAX_GLTF_NODE_COUNT {
        return Err(format!(
            "glTF contains {node_count} nodes, exceeding the {MAX_GLTF_NODE_COUNT} node limit"
        ));
    }
    Ok(())
}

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
    cancellation: Option<&AtomicBool>,
) -> Result<(Vec<NodePose>, Vec<Option<usize>>), String> {
    let mut nodes = Vec::new();
    let mut parents = vec![None; document.nodes().len()];
    for node in document.nodes() {
        check_cancelled(cancellation).map_err(|error| error.to_string())?;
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
    cancellation: Option<&AtomicBool>,
) -> Result<Vec<SkinData>, String> {
    document
        .skins()
        .map(|skin| {
            check_cancelled(cancellation).map_err(|error| error.to_string())?;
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
    cancellation: Option<&AtomicBool>,
) -> Result<(Vec<AnimationClipData>, Vec<GltfAnimationInfo>), String> {
    use gltf::animation::util::ReadOutputs;

    let mut clips = Vec::new();
    let mut infos = Vec::new();
    for animation in document.animations() {
        check_cancelled(cancellation).map_err(|error| error.to_string())?;
        let mut channels = Vec::new();
        let mut duration = 0.0_f32;
        for channel in animation.channels() {
            check_cancelled(cancellation).map_err(|error| error.to_string())?;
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
    if nodes.len() != parents.len() {
        return Err("node and parent arrays have different lengths".to_owned());
    }
    validate_gltf_node_count_value(nodes.len())?;
    globals.resize(nodes.len(), Mat4::IDENTITY);
    computed.resize(nodes.len(), false);
    computed.fill(false);
    visiting.resize(nodes.len(), false);
    visiting.fill(false);
    let mut depths = vec![0_usize; nodes.len()];
    for index in 0..nodes.len() {
        if computed[index] {
            continue;
        }
        let mut path = Vec::new();
        let mut current = index;
        let mut depth = 0_usize;
        loop {
            if depth > MAX_GLTF_NODE_DEPTH {
                return Err(format!(
                    "node hierarchy exceeds the maximum depth of {MAX_GLTF_NODE_DEPTH}"
                ));
            }
            if computed[current] {
                if depth.saturating_add(depths[current]) > MAX_GLTF_NODE_DEPTH {
                    return Err(format!(
                        "node hierarchy exceeds the maximum depth of {MAX_GLTF_NODE_DEPTH}"
                    ));
                }
                break;
            }
            if visiting[current] {
                return Err("node hierarchy contains a cycle".to_owned());
            }
            visiting[current] = true;
            path.push(current);
            let Some(parent) = parents[current] else {
                break;
            };
            if parent >= nodes.len() {
                return Err(format!("node {current} references missing parent {parent}"));
            }
            current = parent;
            depth += 1;
        }

        for node_index in path.into_iter().rev() {
            let local = nodes[node_index].matrix();
            let global = if let Some(parent) = parents[node_index] {
                globals[parent] * local
            } else {
                local
            };
            if global
                .to_cols_array()
                .iter()
                .any(|value| !value.is_finite())
            {
                return Err(format!(
                    "node {node_index} has a non-finite world transform"
                ));
            }
            globals[node_index] = global;
            computed[node_index] = true;
            visiting[node_index] = false;
            depths[node_index] =
                parents[node_index].map_or(0, |parent| depths[parent].saturating_add(1));
        }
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
    let mut stack = vec![(node, 0_usize)];
    let mut visited = HashSet::new();
    while let Some((node, depth)) = stack.pop() {
        if depth > MAX_GLTF_NODE_DEPTH {
            return Err(format!(
                "node hierarchy exceeds the maximum depth of {MAX_GLTF_NODE_DEPTH}"
            ));
        }
        if !visited.insert(node.index()) {
            return Err("node hierarchy contains a cycle".to_owned());
        }
        if visited.len() > MAX_GLTF_NODE_COUNT {
            return Err(format!(
                "node hierarchy exceeds the maximum node count of {MAX_GLTF_NODE_COUNT}"
            ));
        }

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

        let mut children = node.children().collect::<Vec<_>>();
        children.reverse();
        stack.extend(
            children
                .into_iter()
                .map(|child| (child, depth.saturating_add(1))),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asset::mesh::{MeshData, MorphTargetData, SkinVertex, UvSetsVertex, Vertex};

    fn identity_node() -> NodePose {
        NodePose {
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
            matrix: Mat4::IDENTITY,
            animated: false,
        }
    }

    fn node_chain(count: usize) -> (Vec<NodePose>, Vec<Option<usize>>) {
        (
            vec![identity_node(); count],
            (0..count)
                .map(|index| index.checked_sub(1))
                .collect::<Vec<_>>(),
        )
    }

    fn json_node_chain(count: usize) -> String {
        let nodes = (0..count)
            .map(|index| {
                if index + 1 == count {
                    "{}".to_owned()
                } else {
                    format!(r#"{{"children":[{}]}}"#, index + 1)
                }
            })
            .collect::<Vec<_>>()
            .join(",");
        format!(
            r#"{{"asset":{{"version":"2.0"}},"nodes":[{nodes}],"scenes":[{{"nodes":[0]}}],"scene":0}}"#
        )
    }

    fn collect_root_from_json(json: &str) -> Result<(), String> {
        let gltf = gltf::Gltf::from_slice_without_validation(json.as_bytes())
            .map_err(|error| error.to_string())?;
        let scene = gltf.document.scenes().next().ok_or("missing scene")?;
        let root = scene.nodes().next().ok_or("missing root")?;
        collect_node_instances(root, &HashMap::new(), &[], &[], &mut Vec::new())
    }

    #[test]
    fn global_transform_depth_accepts_the_limit_and_rejects_one_more() {
        let (nodes, parents) = node_chain(MAX_GLTF_NODE_DEPTH + 1);
        let mut globals = Vec::new();
        let mut computed = Vec::new();
        let mut visiting = Vec::new();

        assert!(
            calculate_global_transforms_into(
                &nodes,
                &parents,
                &mut globals,
                &mut computed,
                &mut visiting,
            )
            .is_ok()
        );

        let (nodes, parents) = node_chain(MAX_GLTF_NODE_DEPTH + 2);
        assert!(
            calculate_global_transforms_into(
                &nodes,
                &parents,
                &mut globals,
                &mut computed,
                &mut visiting,
            )
            .is_err()
        );
    }

    fn complex_primitive() -> GltfPrimitiveData {
        GltfPrimitiveData {
            mesh: MeshData {
                vertices: Vec::<Vertex>::new(),
                uv_sets: Vec::<UvSetsVertex>::new(),
                indices: Vec::new(),
                skin_vertices: Vec::<SkinVertex>::new(),
                tangents: Vec::new(),
                morph_targets: Vec::<MorphTargetData>::new(),
            },
            material_index: 0,
        }
    }

    #[test]
    fn node_count_limit_rejects_one_node_over_the_limit() {
        assert!(validate_gltf_node_count_value(MAX_GLTF_NODE_COUNT).is_ok());
        assert!(validate_gltf_node_count_value(MAX_GLTF_NODE_COUNT + 1).is_err());
    }

    #[test]
    fn iterative_instance_collection_accepts_depth_limit_and_rejects_one_more() {
        let exact = json_node_chain(MAX_GLTF_NODE_DEPTH + 1);
        assert!(collect_root_from_json(&exact).is_ok());

        let over = json_node_chain(MAX_GLTF_NODE_DEPTH + 2);
        assert!(collect_root_from_json(&over).is_err());
    }

    #[test]
    fn global_transforms_support_multiple_roots_and_branches() {
        let nodes = vec![
            NodePose {
                matrix: Mat4::from_translation(Vec3::ZERO),
                ..identity_node()
            },
            NodePose {
                translation: Vec3::X,
                matrix: Mat4::from_translation(Vec3::X),
                ..identity_node()
            },
            NodePose {
                translation: Vec3::Y,
                matrix: Mat4::from_translation(Vec3::Y),
                ..identity_node()
            },
            NodePose {
                translation: Vec3::Z,
                matrix: Mat4::from_translation(Vec3::Z),
                ..identity_node()
            },
        ];
        let parents = vec![None, Some(0), Some(0), None];
        let globals = calculate_global_transforms(&nodes, &parents).unwrap();

        assert_eq!(globals[1].w_axis.truncate(), Vec3::X);
        assert_eq!(globals[2].w_axis.truncate(), Vec3::Y);
        assert_eq!(globals[3].w_axis.truncate(), Vec3::Z);
    }

    #[test]
    fn global_transforms_reject_cycles_without_recursion() {
        let nodes = vec![identity_node(), identity_node()];
        let parents = vec![Some(1), Some(0)];

        assert!(calculate_global_transforms(&nodes, &parents).is_err());
    }

    #[test]
    fn instance_collection_preserves_child_order_for_multiple_roots() {
        let json = r#"{
            "asset":{"version":"2.0"},
            "nodes":[
                {"mesh":0,"children":[1,2]},
                {"mesh":0,"children":[3]},
                {"mesh":0},
                {"mesh":0},
                {"mesh":0,"children":[5]},
                {"mesh":0}
            ],
            "meshes":[{"primitives":[{"attributes":{}}]}],
            "scenes":[{"nodes":[0,4]}],
            "scene":0
        }"#;
        let gltf = gltf::Gltf::from_slice_without_validation(json.as_bytes()).unwrap();
        let scene = gltf.document.scenes().next().unwrap();
        let primitive_indices = HashMap::from([((0, 0), 0)]);
        let primitives = vec![complex_primitive()];
        let mut instances = Vec::new();

        for root in scene.nodes() {
            collect_node_instances(root, &primitive_indices, &[], &primitives, &mut instances)
                .unwrap();
        }

        assert_eq!(
            instances
                .iter()
                .map(|instance| instance.node_index)
                .collect::<Vec<_>>(),
            [0, 1, 3, 2, 4, 5]
        );
    }

    #[test]
    fn instance_collection_rejects_a_cycle() {
        let json = r#"{
            "asset":{"version":"2.0"},
            "nodes":[{"children":[1]},{"children":[0]}],
            "scenes":[{"nodes":[0]}],
            "scene":0
        }"#;

        assert!(collect_root_from_json(json).is_err());
    }
}
