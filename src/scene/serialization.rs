use std::fs;
use std::path::{Component, Path, PathBuf};

use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::camera::Camera;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneCamera {
    pub position: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub up: [f32; 3],
}

impl SceneCamera {
    pub fn from_camera(camera: &Camera) -> Self {
        Self {
            position: camera.eye.to_array(),
            yaw: camera.yaw,
            pitch: camera.pitch,
            up: camera.up.to_array(),
        }
    }

    pub fn apply_to(&self, camera: &mut Camera) {
        camera.eye = Vec3::from_array(self.position);
        camera.yaw = self.yaw;
        camera.pitch = self.pitch;
        camera.up = Vec3::from_array(self.up).normalize();
    }
}

pub(crate) fn resolve_asset_path(path: &str, scene_directory: &Path) -> Result<PathBuf, String> {
    let path = Path::new(path);
    let path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        scene_directory.join(path)
    };
    fs::canonicalize(&path).map_err(|error| format!("{}: {error}", path.display()))
}

pub(crate) fn store_scene_path(path: &Path, scene_directory: &Path) -> Result<String, String> {
    let path = fs::canonicalize(path)
        .map_err(|error| format!("Could not resolve scene asset {}: {error}", path.display()))?;
    let scene_directory = fs::canonicalize(scene_directory).map_err(|error| {
        format!(
            "Could not resolve scene directory {}: {error}",
            scene_directory.display()
        )
    })?;
    let absolute_path = || {
        path.to_str()
            .map(|path| path.replace('\\', "/"))
            .ok_or_else(|| format!("Scene asset path is not valid UTF-8: {}", path.display()))
    };
    let base_components: Vec<_> = scene_directory.components().collect();
    let target_components: Vec<_> = path.components().collect();
    let root_component_count = |components: &[Component<'_>]| {
        components
            .iter()
            .take_while(|component| matches!(component, Component::Prefix(_) | Component::RootDir))
            .count()
    };
    let base_root_count = root_component_count(&base_components);
    let target_root_count = root_component_count(&target_components);
    if base_components.get(..base_root_count) != target_components.get(..target_root_count) {
        return absolute_path();
    }

    let common_count = base_components
        .iter()
        .zip(&target_components)
        .take_while(|(base, target)| base == target)
        .count();
    let mut relative_path = PathBuf::new();
    for component in &base_components[common_count..] {
        if !matches!(component, Component::Normal(_)) {
            return absolute_path();
        }
        relative_path.push("..");
    }
    for component in &target_components[common_count..] {
        if !matches!(component, Component::Normal(_)) {
            return absolute_path();
        }
        relative_path.push(component.as_os_str());
    }
    if relative_path.as_os_str().is_empty() {
        relative_path.push(".");
    }
    relative_path
        .to_str()
        .map(|path| path.replace('\\', "/"))
        .ok_or_else(|| format!("Scene asset path is not valid UTF-8: {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stores_scene_assets_relative_to_the_scene_directory() {
        let directory = std::env::temp_dir().join(format!(
            "bone_smashing_scene_path_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let scene_directory = directory.join("assets").join("scenes");
        let model_path = directory
            .join("assets")
            .join("models")
            .join("character.glb");
        fs::create_dir_all(&scene_directory).unwrap();
        fs::create_dir_all(model_path.parent().unwrap()).unwrap();
        fs::write(&model_path, []).unwrap();

        let stored_path = store_scene_path(&model_path, &scene_directory).unwrap();

        assert_eq!(stored_path, "../models/character.glb");
        assert_eq!(
            resolve_asset_path(&stored_path, &scene_directory).unwrap(),
            fs::canonicalize(model_path).unwrap()
        );
        fs::remove_dir_all(directory).unwrap();
    }
}
