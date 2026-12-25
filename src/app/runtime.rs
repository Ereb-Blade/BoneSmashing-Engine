use std::collections::HashMap;
use std::path::PathBuf;

use crate::asset::gltf::LoadedGltfModel;
use crate::asset::prepared::CpuPreparedAsset;
use crate::io_jobs::CpuPreparedScene;
use crate::renderer::assets::LoadedAsset;
use crate::renderer::state::Renderer;
use crate::scene::{
    AnimationKeyboardControl, ModelAnimationClip, ModelAnimationPlayback, RenderObject, SceneFile,
    World, build_world,
};

pub(crate) use crate::engine::{create_gltf_node_groups, ensure_gltf_node_groups};

pub(crate) fn prepare_loaded_scene(
    loaded: crate::scene::LoadedScene,
) -> Result<CpuPreparedScene, String> {
    let crate::scene::LoadedScene { file, assets } = loaded;
    let mut prepared_assets = std::collections::BTreeMap::new();
    for (path, parsed) in assets {
        prepared_assets.insert(path, CpuPreparedAsset::prepare(parsed, None)?);
    }
    Ok(CpuPreparedScene {
        file,
        assets: prepared_assets,
    })
}

pub(crate) fn restore_scene(
    renderer: &mut Renderer,
    loaded: CpuPreparedScene,
) -> Result<(World, SceneFile, HashMap<PathBuf, LoadedGltfModel>), String> {
    let original_mesh_count = renderer.meshes.len();
    let original_material_count = renderer.materials.len();
    let CpuPreparedScene { file, assets } = loaded;
    let result = (|| {
        let mut uploaded = std::collections::BTreeMap::new();
        if assets.values().any(|asset| asset.has_morph_targets()) {
            for (path, prepared) in assets {
                uploaded.insert(path.clone(), renderer.load_prepared_asset(prepared, &path)?);
            }
        } else {
            let mut batches = Vec::with_capacity(assets.len());
            {
                let mut stager = renderer.gpu_asset_stager();
                for (path, prepared) in assets {
                    let (loaded, batch) = stager.stage(prepared, &path)?;
                    batches.push((path, loaded, batch));
                }
            }
            for (path, loaded, batch) in batches {
                renderer.commit_staged_gpu_batch(batch)?;
                uploaded.insert(path, loaded);
            }
        }
        restore_scene_from_uploaded(renderer, file, uploaded)
    })();
    if result.is_err() {
        renderer.discard_assets_after(original_mesh_count, original_material_count);
    }
    result
}

pub(crate) fn restore_scene_from_uploaded(
    renderer: &mut Renderer,
    file: SceneFile,
    uploaded: std::collections::BTreeMap<PathBuf, LoadedAsset>,
) -> Result<(World, SceneFile, HashMap<PathBuf, LoadedGltfModel>), String> {
    let (mut world, file, animation_models) = build_restored_world(file, uploaded)?;
    finalize_restored_scene(renderer, &mut world, &file)?;
    Ok((world, file, animation_models))
}

pub(crate) fn build_restored_world(
    file: SceneFile,
    uploaded: std::collections::BTreeMap<PathBuf, LoadedAsset>,
) -> Result<(World, SceneFile, HashMap<PathBuf, LoadedGltfModel>), String> {
    let mut asset_instances = std::collections::HashMap::with_capacity(uploaded.len());
    let mut animation_models = HashMap::new();
    for (path, loaded) in uploaded {
        let instances = match loaded {
            LoadedAsset::Gltf(model) => {
                let instances = model
                    .instances
                    .iter()
                    .enumerate()
                    .map(|(index, instance)| {
                        RenderObject::new(
                            crate::math::Transform::default(),
                            instance.mesh_id,
                            instance.material_id,
                        )
                        .with_name(instance.name.clone())
                        .with_skin_matrices(instance.skin_matrices.clone())
                        .with_morph_weights(instance.morph_weights.clone())
                        .with_morph_target_names(instance.morph_target_names.clone())
                        .with_asset_source(path.clone(), index)
                    })
                    .collect();
                animation_models.insert(path.clone(), *model);
                instances
            }
            LoadedAsset::Obj(model) => model
                .instances
                .into_iter()
                .enumerate()
                .map(|(index, instance)| {
                    RenderObject::new(
                        crate::math::Transform::default(),
                        instance.mesh_id,
                        instance.material_id,
                    )
                    .with_name(instance.name)
                    .with_asset_source(path.clone(), index)
                })
                .collect(),
        };
        asset_instances.insert(path, instances);
    }
    let mut world = build_world(
        &file,
        crate::core::MESH_SPHERE.0 + 1,
        crate::core::MATERIAL_GLASS.0 + 1,
        asset_instances,
    )?;
    restore_gltf_hierarchy_and_animation(&mut world, &file, &animation_models)?;
    Ok((world, file, animation_models))
}

pub(crate) fn finalize_restored_scene(
    renderer: &mut Renderer,
    world: &mut World,
    file: &SceneFile,
) -> Result<(), String> {
    renderer.retain_scene_assets(
        world.objects_mut(),
        crate::core::MESH_SPHERE.0 + 1,
        crate::core::MATERIAL_GLASS.0 + 1,
    )?;
    for (saved_object, object) in file.objects.iter().zip(world.objects()) {
        if let Some(material_override) = saved_object.material_override {
            let mut params = renderer
                .material_params(object.material_id.0)
                .ok_or_else(|| {
                    format!(
                        "Scene object '{}' references a missing material",
                        saved_object.name
                    )
                })?;
            params.roughness = material_override.roughness;
            params.metallic = material_override.metallic;
            renderer.set_material_params(object.material_id.0, params);
        }
    }
    Ok(())
}

fn restore_gltf_hierarchy_and_animation(
    world: &mut World,
    file: &SceneFile,
    animation_models: &HashMap<PathBuf, LoadedGltfModel>,
) -> Result<(), String> {
    let model_group_ids = world.model_group_ids().to_vec();
    for model_group_id in &model_group_ids {
        let Some(path) = world
            .model_group(*model_group_id)
            .and_then(|group| group.source_path.clone())
        else {
            continue;
        };
        let Some(model) = animation_models.get(&path) else {
            continue;
        };
        let node_ids = ensure_gltf_node_groups(world, *model_group_id, &model.node_hierarchy)?;
        let object_ids = world
            .model_group(*model_group_id)
            .expect("model group must exist")
            .objects
            .clone();
        for object_id in object_ids {
            let Some(asset) = world
                .get_object(object_id)
                .and_then(|object| object.asset_source())
            else {
                continue;
            };
            if asset.path != path
                || world
                    .get_object(object_id)
                    .is_some_and(|object| object.parent_node().is_some())
            {
                continue;
            }
            let instance = model.instances.get(asset.instance_index).ok_or_else(|| {
                format!(
                    "Scene object references invalid model instance {}",
                    asset.instance_index
                )
            })?;
            let parent_node = *node_ids.get(instance.node_index).ok_or_else(|| {
                format!(
                    "Model instance references missing glTF node {}",
                    instance.node_index
                )
            })?;
            world
                .set_object_parent_node(object_id, Some(parent_node))
                .map_err(|error| format!("Could not restore glTF object hierarchy: {error}"))?;
        }
    }

    let saved_group_ids: Vec<_> = world
        .model_group_ids()
        .iter()
        .take(file.groups.len())
        .copied()
        .collect();
    for (index, group_id) in saved_group_ids.into_iter().enumerate() {
        let group_path = world
            .model_group(group_id)
            .ok_or_else(|| format!("Scene model group {index} was not created"))?
            .source_path
            .clone();
        let saved_animation = file.groups[index].animation;
        let Some(group_path) = group_path else {
            continue;
        };
        let Some(model) = animation_models.get(&group_path) else {
            if saved_animation.is_some() {
                return Err(format!(
                    "Scene model group '{}' has animation settings but its model has no animation data",
                    file.groups[index].name
                ));
            }
            continue;
        };
        let clips: Vec<_> = model
            .animations
            .iter()
            .map(|animation| ModelAnimationClip {
                name: animation.name.clone(),
                duration: animation.duration,
            })
            .collect();
        if clips.is_empty() {
            if saved_animation.is_some() {
                return Err(format!(
                    "Scene model group '{}' has animation settings but its model has no animation data",
                    file.groups[index].name
                ));
            }
            continue;
        }
        if let Some(saved_animation) = saved_animation
            && saved_animation.clip_index >= clips.len()
        {
            return Err(format!(
                "Scene model group '{}' references a missing animation clip",
                file.groups[index].name
            ));
        }
        let mut playback = ModelAnimationPlayback {
            keyboard_control: crate::scene::AnimationKeyboardControl::for_clips(&clips),
            ..ModelAnimationPlayback::default()
        };
        if let Some(saved_animation) = saved_animation {
            playback.clip_index = saved_animation.clip_index;
            playback.speed = saved_animation.speed;
            playback.looping = saved_animation.looping;
            playback.playing = saved_animation.playing;
            playback.crossfade_duration = saved_animation.crossfade_duration;
            if let Some(keyboard_control) = saved_animation.keyboard_control {
                if [
                    keyboard_control.idle_clip_index,
                    keyboard_control.walk_clip_index,
                    keyboard_control.run_clip_index,
                ]
                .iter()
                .any(|clip_index| *clip_index >= clips.len())
                {
                    return Err(format!(
                        "Scene model group '{}' keyboard controller references a missing animation clip",
                        file.groups[index].name
                    ));
                }
                playback.keyboard_control = keyboard_control;
            }
        }
        let group = world
            .model_group_mut(group_id)
            .ok_or_else(|| format!("Scene model group {index} was not created"))?;
        group.animation_clips = clips;
        group.animation = Some(playback);
    }
    Ok(())
}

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
