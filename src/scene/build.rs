use std::collections::HashMap;
use std::path::PathBuf;

use crate::core::{MaterialId, MeshId};
use crate::scene::io::SceneFile;
use crate::scene::{ModelGroupId, RenderObject, SceneObjectSource, World};

pub fn build_world(
    file: &SceneFile,
    built_in_mesh_count: usize,
    built_in_material_count: usize,
    assets: HashMap<PathBuf, Vec<RenderObject>>,
) -> Result<World, String> {
    file.validate()?;
    let mut world = World::new();
    for group in &file.groups {
        let id = if let Some(path) = &group.path {
            let group_path = PathBuf::from(path);
            if !assets.contains_key(&group_path) {
                return Err(format!(
                    "Model group '{}' references a model that was not loaded",
                    group.name
                ));
            }
            world.add_model_group(group.name.clone(), group_path, group.transform())
        } else {
            world.add_empty_node(group.name.clone(), group.transform())
        };
        if let Some(node_index) = group.gltf_node_index {
            world
                .set_gltf_node_index(id, Some(node_index))
                .map_err(|error| format!("Invalid glTF node metadata: {error}"))?;
        }
    }
    let group_ids = world.model_group_ids().to_vec();
    for (index, group) in file.groups.iter().enumerate() {
        if let Some(parent_index) = group.parent_group {
            let parent_id = *group_ids
                .get(parent_index)
                .ok_or_else(|| format!("Model group {index} references an unknown parent"))?;
            world
                .set_model_group_parent(group_ids[index], Some(parent_id))
                .map_err(|error| format!("Invalid parent for model group {index}: {error}"))?;
        }
    }
    for (index, light) in file.lights.iter().enumerate() {
        let parent = light.parent_group.map(|group_index| group_ids[group_index]);
        world
            .add_local_light_with_parent(light.to_local_light(), parent)
            .map_err(|error| format!("Invalid settings for local light {index}: {error}"))?;
    }
    for (index, object) in file.objects.iter().enumerate() {
        let render_object = match &object.source {
            SceneObjectSource::BuiltIn {
                mesh_id,
                material_id,
            } => {
                if *mesh_id >= built_in_mesh_count || *material_id >= built_in_material_count {
                    return Err(format!(
                        "Scene object {index} references an unknown built-in mesh or material"
                    ));
                }
                RenderObject::new(
                    object.transform(),
                    MeshId(*mesh_id),
                    MaterialId(*material_id),
                )
                .with_name(object.name.clone())
            }
            SceneObjectSource::Asset {
                path,
                instance_index,
            } => {
                let path = PathBuf::from(path);
                let instances = assets.get(&path).ok_or_else(|| {
                    format!("Scene object {index} references a model that was not loaded")
                })?;
                let mut render_object = instances
                    .get(*instance_index)
                    .ok_or_else(|| {
                        format!(
                            "Scene object {index} references invalid model instance {instance_index}"
                        )
                    })?
                    .clone();
                render_object.transform = object.transform();
                if !object.name.is_empty() {
                    render_object.name.clone_from(&object.name);
                }
                if !object.morph_weights.is_empty() {
                    if object.morph_weights.len() == render_object.morph_weights().len() {
                        render_object.set_morph_weights(&object.morph_weights);
                    } else {
                        return Err(format!(
                            "Scene object {index} morph weight count does not match its model primitive"
                        ));
                    }
                }
                render_object
            }
        };
        let object_id = if let Some(group_id) = object.model_group {
            world
                .add_group_object(ModelGroupId(group_id), render_object)
                .ok_or_else(|| format!("Scene object {index} references an unknown model group"))?
        } else {
            world.add_object(render_object)
        };
        if let Some(parent_index) = object.parent_node {
            let parent_id = *group_ids
                .get(parent_index)
                .ok_or_else(|| format!("Scene object {index} references an unknown parent node"))?;
            world
                .set_object_parent_node(object_id, Some(parent_id))
                .map_err(|error| format!("Invalid parent for scene object {index}: {error}"))?;
        }
    }
    Ok(world)
}
