use std::fs;
use std::path::{Path, PathBuf};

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
    path.strip_prefix(scene_directory)
        .unwrap_or(&path)
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("Scene asset path is not valid UTF-8: {}", path.display()))
}
