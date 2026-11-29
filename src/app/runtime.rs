use crate::renderer::gltf::GltfNodeInfo;
use crate::scene::{AnimationKeyboardControl, ModelGroupId, World};

pub(crate) fn animation_controller_target_clip(
    settings: AnimationKeyboardControl,
    walk_pressed: bool,
    run_pressed: bool,
    controller_active: bool,
) -> Option<usize> {
    if run_pressed {
        Some(settings.run_clip_index)
    } else if walk_pressed {
        Some(settings.walk_clip_index)
    } else if controller_active {
        Some(settings.idle_clip_index)
    } else {
        None
    }
}

pub(crate) fn create_gltf_node_groups(
    world: &mut World,
    model_group: ModelGroupId,
    nodes: &[GltfNodeInfo],
) -> Result<Vec<ModelGroupId>, String> {
    ensure_gltf_node_groups(world, model_group, nodes)
}

pub(crate) fn ensure_gltf_node_groups(
    world: &mut World,
    model_group: ModelGroupId,
    nodes: &[GltfNodeInfo],
) -> Result<Vec<ModelGroupId>, String> {
    let mut node_ids = vec![None; nodes.len()];
    let mut existing_nodes = vec![false; nodes.len()];
    for (node_index, node_id) in world.gltf_node_groups(model_group) {
        let Some(slot) = node_ids.get_mut(node_index) else {
            return Err(format!(
                "Scene model group references missing glTF node {node_index}"
            ));
        };
        if slot.replace(node_id).is_some() {
            return Err(format!(
                "Scene model group contains duplicate glTF node index {node_index}"
            ));
        }
        existing_nodes[node_index] = true;
    }

    for (index, node) in nodes.iter().enumerate() {
        if node_ids[index].is_none() {
            let id = world.add_empty_node(node.name.clone(), node.transform);
            world
                .set_gltf_node_index(id, Some(index))
                .map_err(|error| format!("Could not tag glTF node {index}: {error}"))?;
            node_ids[index] = Some(id);
        }
    }
    for (index, node) in nodes.iter().enumerate() {
        if existing_nodes[index] {
            continue;
        }
        let parent = match node.parent_index {
            Some(parent_index) => {
                node_ids
                    .get(parent_index)
                    .copied()
                    .flatten()
                    .ok_or_else(|| {
                        format!("glTF node {index} references missing parent {parent_index}")
                    })?
            }
            None => model_group,
        };
        let id = node_ids[index].expect("all glTF nodes were created");
        world
            .set_model_group_parent(id, Some(parent))
            .map_err(|error| format!("Could not build glTF node hierarchy: {error}"))?;
    }
    node_ids
        .into_iter()
        .map(|id| id.ok_or_else(|| "Could not create glTF node".to_owned()))
        .collect()
}
