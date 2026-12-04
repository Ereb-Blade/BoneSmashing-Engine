use super::*;

#[derive(Default)]
pub(super) struct FrameRequests {
    pub(super) load_environment: bool,
    pub(super) pick_environment: bool,
    pub(super) start_profile_capture: bool,
    pub(super) pick_asset: bool,
    pub(super) pick_scene_to_save: bool,
    pub(super) pick_scene_to_load: bool,
    pub(super) add_cube: bool,
    pub(super) add_empty_node: bool,
    pub(super) duplicate_selection: bool,
    pub(super) delete_selection: bool,
    pub(super) undo_requested: bool,
    pub(super) redo_requested: bool,
    pub(super) save_requested: bool,
    pub(super) save_current: bool,
    pub(super) add_local_light: Option<LocalLightKind>,
}

#[derive(Default)]
pub(super) struct PendingSceneChanges {
    pub(super) transform_change: Option<(SceneSelection, Transform)>,
    pub(super) name_change: Option<(SceneSelection, String)>,
    pub(super) animation_change: Option<(ModelGroupId, ModelAnimationPlayback)>,
    pub(super) animation_time_change: Option<(ModelGroupId, f32)>,
    pub(super) parent_change: Option<(ModelGroupId, Option<ModelGroupId>)>,
    pub(super) morph_weights_change: Option<(SceneSelection, Vec<f32>)>,
    pub(super) pause_morph_animation: Option<ModelGroupId>,
    pub(super) gizmo_scene_edit: Option<SceneEdit>,
}

pub(super) fn camera_forward(camera: &Camera) -> Vec3 {
    Vec3::new(
        camera.yaw.cos() * camera.pitch.cos(),
        camera.pitch.sin(),
        camera.yaw.sin() * camera.pitch.cos(),
    )
    .normalize()
}
