use super::save::collect_canonical_model_paths;
use super::*;

use crate::asset::{
    ParsedAsset, check_cancelled, parse_asset_cancellable, read_bounded_cancellable,
};
use crate::scene::serialization::resolve_asset_path;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

pub struct LoadedScene {
    pub file: SceneFile,
    pub assets: BTreeMap<PathBuf, ParsedAsset>,
}

pub fn load_scene(path: &Path) -> Result<LoadedScene, String> {
    load_scene_cancellable(path, None)
}

pub(crate) fn load_scene_cancellable(
    path: &Path,
    cancellation: Option<&AtomicBool>,
) -> Result<LoadedScene, String> {
    check_cancelled(cancellation).map_err(|error| error.to_string())?;
    let path = fs::canonicalize(path)
        .map_err(|error| format!("Could not open scene {}: {error}", path.display()))?;
    check_cancelled(cancellation).map_err(|error| error.to_string())?;
    let bytes = read_bounded_cancellable(&path, MAX_SCENE_FILE_BYTES, cancellation)
        .map_err(|error| format!("Could not read scene {}: {error}", path.display()))?;
    check_cancelled(cancellation).map_err(|error| error.to_string())?;
    let mut file: SceneFile = serde_json::from_slice(&bytes)
        .map_err(|error| format!("Could not parse scene {}: {error}", path.display()))?;
    check_cancelled(cancellation).map_err(|error| error.to_string())?;
    let legacy_scene = file.version == 1;
    if matches!(file.version, 1..=12) {
        file.version = SCENE_FORMAT_VERSION;
    }
    file.validate()?;
    check_cancelled(cancellation).map_err(|error| error.to_string())?;

    let scene_directory = path
        .parent()
        .ok_or_else(|| format!("Scene path has no parent directory: {}", path.display()))?;
    let referenced_assets = collect_canonical_model_paths(&file, scene_directory, cancellation)?;
    if let Some(environment_path) = file
        .environment
        .as_mut()
        .and_then(|environment| environment.path.as_mut())
    {
        let resolved_path = resolve_asset_path(environment_path, scene_directory)
            .map_err(|error| format!("Scene references an unavailable HDR environment: {error}"))?;
        if !resolved_path.is_file() {
            return Err(format!(
                "Scene HDR environment is not a file: {}",
                resolved_path.display()
            ));
        }
        *environment_path = resolved_path
            .to_str()
            .ok_or_else(|| {
                format!(
                    "HDR environment path is not valid UTF-8: {}",
                    resolved_path.display()
                )
            })?
            .to_owned();
    }
    let mut assets = BTreeMap::new();
    for (index, group) in file.groups.iter_mut().enumerate() {
        check_cancelled(cancellation).map_err(|error| error.to_string())?;
        if let Some(path) = group.path.as_mut() {
            let resolved_path = resolve_asset_path(path, scene_directory).map_err(|error| {
                format!("Model group {index} references an unavailable model: {error}")
            })?;
            *path = resolved_path
                .to_str()
                .ok_or_else(|| {
                    format!("Model path is not valid UTF-8: {}", resolved_path.display())
                })?
                .to_owned();
        }
    }
    for (index, object) in file.objects.iter_mut().enumerate() {
        check_cancelled(cancellation).map_err(|error| error.to_string())?;
        let SceneObjectSource::Asset { path, .. } = &mut object.source else {
            continue;
        };
        let resolved_path = resolve_asset_path(path, scene_directory).map_err(|error| {
            format!("Scene object {index} references an unavailable model: {error}")
        })?;
        *path = resolved_path
            .to_str()
            .ok_or_else(|| format!("Model path is not valid UTF-8: {}", resolved_path.display()))?
            .to_owned();
    }
    if legacy_scene {
        upgrade_legacy_model_groups(&mut file);
        file.validate()?;
    }
    for resolved_path in referenced_assets {
        check_cancelled(cancellation).map_err(|error| error.to_string())?;
        let parsed = parse_asset_cancellable(&resolved_path, cancellation)
            .map_err(|error| format!("Could not load scene model: {error}"))?;
        check_cancelled(cancellation).map_err(|error| error.to_string())?;
        assets.insert(resolved_path, parsed);
    }
    for (index, object) in file.objects.iter().enumerate() {
        let SceneObjectSource::Asset {
            path,
            instance_index,
        } = &object.source
        else {
            continue;
        };
        let resolved_path = PathBuf::from(path);
        let parsed = assets.get(&resolved_path).ok_or_else(|| {
            format!("Scene object {index} references a model that was not loaded")
        })?;
        let count = match parsed {
            ParsedAsset::Gltf(model) => model.instance_count(),
            ParsedAsset::Obj(model) => model.primitive_count(),
        };
        if *instance_index >= count {
            return Err(format!(
                "Scene object {index} references invalid model instance {instance_index}"
            ));
        }
        if let Some(group_id) = object.model_group
            && file.groups[group_id].path.as_deref() != Some(path.as_str())
        {
            return Err(format!(
                "Scene object {index} model does not match its parent group"
            ));
        }
    }

    Ok(LoadedScene { file, assets })
}

fn upgrade_legacy_model_groups(file: &mut SceneFile) {
    let mut paths = Vec::<(String, Vec<usize>)>::new();
    let mut path_indices = HashMap::<String, usize>::new();
    for (object_index, object) in file.objects.iter().enumerate() {
        let SceneObjectSource::Asset { path, .. } = &object.source else {
            continue;
        };
        if object.model_group.is_some() {
            continue;
        }
        let path_index = *path_indices.entry(path.clone()).or_insert_with(|| {
            let index = paths.len();
            paths.push((path.clone(), Vec::new()));
            index
        });
        paths[path_index].1.push(object_index);
    }

    for (path, object_indices) in paths {
        let mut buckets = Vec::<Vec<usize>>::new();
        let mut occurrences = HashMap::<usize, usize>::new();
        for object_index in object_indices {
            let SceneObjectSource::Asset { instance_index, .. } =
                &file.objects[object_index].source
            else {
                continue;
            };
            let occurrence = occurrences.entry(*instance_index).or_default();
            if buckets.len() <= *occurrence {
                buckets.resize_with(*occurrence + 1, Vec::new);
            }
            buckets[*occurrence].push(object_index);
            *occurrence += 1;
        }

        for (occurrence, bucket) in buckets.into_iter().enumerate() {
            let first_object = &file.objects[bucket[0]];
            let root_position = first_object.position;
            let base_name = Path::new(&path)
                .file_stem()
                .and_then(|name| name.to_str())
                .filter(|name| !name.is_empty())
                .unwrap_or("Model");
            let name = if occurrence == 0 {
                base_name.to_owned()
            } else {
                format!("{base_name} ({})", occurrence + 1)
            };
            let group_id = file.groups.len();
            file.groups.push(SceneGroup {
                name,
                path: Some(path.clone()),
                parent_group: None,
                gltf_node_index: None,
                position: root_position,
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0, 1.0, 1.0],
                animation: None,
                components: Vec::new(),
            });
            for object_index in bucket {
                let object = &mut file.objects[object_index];
                object.model_group = Some(group_id);
                object.position = [
                    object.position[0] - root_position[0],
                    object.position[1] - root_position[1],
                    object.position[2] - root_position[2],
                ];
            }
        }
    }
}
