use std::sync::atomic::AtomicU64;

pub(crate) use load::load_scene_cancellable;
pub use load::{LoadedScene, load_scene};
pub use schema::{
    SceneAnimationSettings, SceneEnvironment, SceneFile, SceneGroup, SceneLight,
    SceneMaterialOverride, SceneObject, SceneObjectSource, SceneRendererSettings,
};

static SCENE_TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

const SCENE_FORMAT_VERSION: u32 = 13;
const MAX_SCENE_FILE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_SCENE_OBJECTS: usize = 100_000;
const MAX_SCENE_ASSETS: usize = 256;
const MAX_SCENE_GROUPS: usize = 1_000;

mod load;
mod save;
mod schema;

#[cfg(test)]
mod tests;
