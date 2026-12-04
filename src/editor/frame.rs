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

pub(super) struct HistoryFrame<'a> {
    pub(super) world: &'a World,
    pub(super) selected_scene_item: Option<SceneSelection>,
    pub(super) render_state: &'a RenderSnapshot,
    pub(super) scene_edits: &'a [SceneEdit],
    pub(super) render_state_modified: bool,
    pub(super) local_lights_changed: bool,
    pub(super) local_light_collection_change_requested: bool,
    pub(super) local_lights_override: Option<&'a [LocalLight]>,
}

pub(super) struct UndoRedoFrame<'a> {
    pub(super) world: &'a World,
    pub(super) scene_edits: &'a [SceneEdit],
    pub(super) gizmo_scene_edit: Option<&'a SceneEdit>,
    pub(super) local_lights_override: Option<&'a [LocalLight]>,
    pub(super) animation_time_change: Option<(ModelGroupId, f32)>,
}

pub(super) struct SceneCommandFrame<'a> {
    pub(super) camera: &'a Camera,
    pub(super) requests: &'a FrameRequests,
    pub(super) scene_edits: Vec<SceneEdit>,
    pub(super) gizmo_scene_edit: Option<SceneEdit>,
    pub(super) animation_time_change: Option<(ModelGroupId, f32)>,
    pub(super) transform_edit: Option<(SceneSelection, Transform)>,
    pub(super) history_state_restored: bool,
    pub(super) local_lights_changed: bool,
    pub(super) local_lights_after: Vec<LocalLight>,
    pub(super) selected_scene_item: Option<SceneSelection>,
}

pub(super) fn camera_forward(camera: &Camera) -> Vec3 {
    Vec3::new(
        camera.yaw.cos() * camera.pitch.cos(),
        camera.pitch.sin(),
        camera.yaw.sin() * camera.pitch.cos(),
    )
    .normalize()
}

impl DebugUi {
    pub(super) fn emit_scene_commands(
        &mut self,
        frame: SceneCommandFrame<'_>,
        scene_commands: &mut Vec<SceneCommand>,
    ) {
        if !frame.scene_edits.is_empty() && !frame.history_state_restored {
            if let Some((selection, transform)) = frame.transform_edit {
                scene_commands.push(SceneCommand::SetTransform(selection, transform));
            } else {
                scene_commands.push(SceneCommand::Edit(frame.scene_edits));
            }
        }
        if let Some(edit) = frame.gizmo_scene_edit
            && !frame.history_state_restored
        {
            match edit {
                SceneEdit::SetTransform(selection, transform) => {
                    scene_commands.push(SceneCommand::SetTransform(selection, transform));
                }
                edit @ SceneEdit::SetMultipleTransforms(_) => {
                    scene_commands.push(SceneCommand::Edit(vec![edit]));
                }
                _ => {}
            }
        }
        if let Some((group_id, time)) = frame.animation_time_change
            && !frame.history_state_restored
        {
            scene_commands.push(SceneCommand::SetAnimationTime(group_id, time));
        }
        if frame.local_lights_changed && !frame.history_state_restored {
            scene_commands.push(SceneCommand::SetLocalLights(frame.local_lights_after));
        }
        if frame.requests.add_cube {
            let forward = camera_forward(frame.camera);
            scene_commands.push(SceneCommand::AddObject(
                RenderObject::new(
                    Transform::from_translation(frame.camera.eye + forward * 4.0),
                    MESH_CUBE,
                    MATERIAL_DEFAULT,
                )
                .with_name("Cube"),
            ));
        }
        if frame.requests.add_empty_node {
            let forward = camera_forward(frame.camera);
            scene_commands.push(SceneCommand::AddEmptyNode {
                name: "Empty node".to_owned(),
                transform: Transform::from_translation(frame.camera.eye + forward * 4.0),
            });
        }
        if frame.requests.duplicate_selection
            && let Some(selection) = frame.selected_scene_item
        {
            scene_commands.push(SceneCommand::DuplicateSceneItem(selection));
        }
        if frame.requests.delete_selection {
            if self.multi_selection.is_empty() {
                if let Some(selection) = frame.selected_scene_item {
                    scene_commands.push(SceneCommand::DeleteSceneItem(selection));
                }
            } else {
                scene_commands.push(SceneCommand::DeleteSceneItems(
                    self.multi_selection
                        .iter()
                        .copied()
                        .map(SceneSelection::Part)
                        .collect(),
                ));
            }
        }
        self.selected_scene_item = frame.selected_scene_item;
    }

    pub(super) fn record_history(
        &mut self,
        frame: HistoryFrame<'_>,
    ) -> Option<(SceneSelection, Transform)> {
        if frame.render_state_modified {
            self.history
                .record(frame.world, frame.selected_scene_item, frame.render_state);
        } else if frame.scene_edits.is_empty() && frame.local_lights_changed {
            if frame.local_light_collection_change_requested {
                self.history
                    .record(frame.world, frame.selected_scene_item, frame.render_state);
            } else if let Some(SceneSelection::Light(index)) = frame.selected_scene_item {
                let pointer_down = self.context.input(|input| input.pointer.any_down());
                self.history.record_local_light(
                    frame.world,
                    frame.selected_scene_item,
                    index,
                    pointer_down,
                    frame.render_state,
                );
            } else {
                self.history
                    .record(frame.world, frame.selected_scene_item, frame.render_state);
            }
        }
        let transform_edit = match frame.scene_edits {
            [SceneEdit::SetTransform(selection, transform)] => Some((*selection, *transform)),
            _ => None,
        };
        if let Some((selection, _)) = transform_edit {
            let pointer_down = self.context.input(|input| input.pointer.any_down());
            self.history.record_transform_with_local_lights(
                frame.world,
                frame.selected_scene_item,
                selection,
                pointer_down,
                frame.render_state,
                frame.local_lights_override,
            );
        }
        transform_edit
    }

    pub(super) fn apply_undo_redo(
        &mut self,
        requests: &FrameRequests,
        frame: UndoRedoFrame<'_>,
        render_state: &mut RenderSnapshot,
        selected_scene_item: &mut Option<SceneSelection>,
        scene_commands: &mut Vec<SceneCommand>,
    ) -> (bool, bool) {
        let mut scene_modified = false;
        let mut history_state_restored = false;
        if requests.undo_requested {
            let mut undo_render_state = render_state.clone();
            let mut undo_world = match world_with_pending_edits(
                frame.world,
                frame.scene_edits,
                frame.gizmo_scene_edit,
                frame.local_lights_override,
                frame.animation_time_change,
            ) {
                Ok(world) => world,
                Err(error) => {
                    self.scene_status = Some(Err(error));
                    frame.world.clone()
                }
            };
            let undone = self.history.undo_with_local_lights(
                &mut undo_world,
                selected_scene_item,
                &mut undo_render_state,
                None,
            );
            scene_modified |= undone;
            if undone {
                history_state_restored = true;
                *render_state = undo_render_state;
                scene_commands.push(SceneCommand::RestoreWorld(Box::new(undo_world)));
            }
            self.gizmo_drag = None;
        } else if requests.redo_requested {
            let mut redo_render_state = render_state.clone();
            let mut redo_world = match world_with_pending_edits(
                frame.world,
                frame.scene_edits,
                frame.gizmo_scene_edit,
                frame.local_lights_override,
                frame.animation_time_change,
            ) {
                Ok(world) => world,
                Err(error) => {
                    self.scene_status = Some(Err(error));
                    frame.world.clone()
                }
            };
            let redone = self.history.redo_with_local_lights(
                &mut redo_world,
                selected_scene_item,
                &mut redo_render_state,
                None,
            );
            scene_modified |= redone;
            if redone {
                history_state_restored = true;
                *render_state = redo_render_state;
                scene_commands.push(SceneCommand::RestoreWorld(Box::new(redo_world)));
            }
            self.gizmo_drag = None;
        }
        (scene_modified, history_state_restored)
    }

    pub(super) fn poll_background_results(
        &mut self,
        engine: &mut Engine,
        requests: &mut FrameRequests,
    ) {
        match engine.poll_io_job() {
            IoJobPoll::Completed(result) => match *result {
                IoJobResult::AssetImport { path, result } => {
                    self.asset_request = Some((path, result));
                    self.asset_status = Some(Ok("Preparing model for GPU upload...".to_owned()));
                }
                IoJobResult::SceneLoad { path, result } => {
                    self.scene_load_request = Some((path, result));
                }
            },
            IoJobPoll::Failed { kind, error } => {
                if kind == IoJobKind::AssetImport {
                    self.asset_status = Some(Err(error));
                } else {
                    self.scene_status = Some(Err(error));
                }
            }
            IoJobPoll::Pending => {}
        }
        if let Some(dialog) = &self.environment_dialog {
            match dialog.try_recv() {
                Ok(Some(path)) => {
                    self.environment_path = path.display().to_string();
                    requests.load_environment = true;
                    self.environment_dialog = None;
                }
                Ok(None) => self.environment_dialog = None,
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.status = Some(Err("HDR file dialog failed unexpectedly".to_owned()));
                    self.environment_dialog = None;
                }
            }
        }
        if let Some(dialog) = &self.asset_dialog {
            match dialog.try_recv() {
                Ok(Some(path)) => {
                    self.asset_path = path.display().to_string();
                    match engine.start_asset_import(&path) {
                        Ok(()) => {
                            self.asset_status = Some(Ok("Reading model data...".to_owned()));
                        }
                        Err(error) => {
                            self.asset_status =
                                Some(Err(format!("Could not start model import: {error}")));
                        }
                    }
                    self.asset_dialog = None;
                }
                Ok(None) => self.asset_dialog = None,
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.asset_status =
                        Some(Err("Model file dialog failed unexpectedly".to_owned()));
                    self.asset_dialog = None;
                }
            }
        }
        if let Some(dialog) = &self.scene_save_dialog {
            match dialog.try_recv() {
                Ok(Some(path)) => {
                    self.scene_save_request = Some(path);
                    self.scene_save_dialog = None;
                }
                Ok(None) => self.scene_save_dialog = None,
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.scene_status =
                        Some(Err("Scene save dialog failed unexpectedly".to_owned()));
                    self.scene_save_dialog = None;
                }
            }
        }
        if let Some(dialog) = &self.scene_load_dialog {
            match dialog.try_recv() {
                Ok(Some(path)) => {
                    match engine.start_scene_load(&path) {
                        Ok(()) => {
                            self.scene_status =
                                Some(Ok("Reading scene and model files...".to_owned()));
                        }
                        Err(error) => {
                            self.scene_status =
                                Some(Err(format!("Could not start scene loading: {error}")));
                        }
                    }
                    self.scene_load_dialog = None;
                }
                Ok(None) => self.scene_load_dialog = None,
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.scene_status =
                        Some(Err("Scene open dialog failed unexpectedly".to_owned()));
                    self.scene_load_dialog = None;
                }
            }
        }
    }
}

impl DebugUi {
    pub(super) fn run_file_dialogs(
        &mut self,
        window: &Window,
        requests: &FrameRequests,
        editor_commands: &mut Vec<EditorCommand>,
    ) {
        if requests.pick_asset {
            match Self::open_file_dialog(window, "3D models", &["glb", "gltf", "obj"], "model") {
                Ok(receiver) => {
                    self.asset_dialog = Some(receiver);
                    self.asset_status = None;
                }
                Err(error) => {
                    self.asset_status =
                        Some(Err(format!("Could not open model file dialog: {error}")));
                }
            }
        }
        if requests.pick_environment {
            match Self::open_file_dialog(window, "HDR environment", &["hdr", "exr"], "environment")
            {
                Ok(receiver) => {
                    self.environment_dialog = Some(receiver);
                    self.status = None;
                }
                Err(error) => {
                    self.status = Some(Err(format!(
                        "Could not open HDR environment file dialog: {error}"
                    )));
                }
            }
        }
        if requests.pick_scene_to_load {
            match Self::open_file_dialog(
                window,
                "BoneSmashing scenes",
                &["bse-scene", "json"],
                "scene-open",
            ) {
                Ok(receiver) => {
                    self.scene_load_dialog = Some(receiver);
                    self.scene_status = None;
                }
                Err(error) => {
                    self.scene_status =
                        Some(Err(format!("Could not open scene file dialog: {error}")));
                }
            }
        }
        if requests.pick_scene_to_save {
            match Self::save_file_dialog(window) {
                Ok(receiver) => {
                    self.scene_save_dialog = Some(receiver);
                    self.scene_status = None;
                }
                Err(error) => {
                    self.scene_status =
                        Some(Err(format!("Could not open scene save dialog: {error}")));
                }
            }
        }
        if requests.load_environment && !self.environment_path.trim().is_empty() {
            editor_commands.push(EditorCommand::LoadEnvironment(Some(
                Path::new(self.environment_path.trim()).to_path_buf(),
            )));
        }
    }

    pub(super) fn finish_frame(
        &mut self,
        window: &Window,
        shapes: Vec<egui::epaint::ClippedShape>,
        textures_delta: egui::TexturesDelta,
        pixels_per_point: f32,
        mut editor_commands: Vec<EditorCommand>,
        scene_commands: Vec<SceneCommand>,
    ) -> Vec<EditorCommand> {
        editor_commands.extend(scene_commands.into_iter().map(EditorCommand::Scene));

        let size = window.inner_size();
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [size.width.max(1), size.height.max(1)],
            pixels_per_point,
        };
        let paint_jobs = self.context.tessellate(shapes, pixels_per_point);
        self.prepared = Some(PreparedFrame {
            paint_jobs,
            textures_delta,
            screen,
        });
        editor_commands
    }
}

impl DebugUi {
    pub(super) fn apply_local_light_requests(
        &mut self,
        camera: &Camera,
        world: &World,
        add_local_light: Option<LocalLightKind>,
        local_lights_after: &mut Vec<LocalLight>,
        selected_scene_item: &mut Option<SceneSelection>,
    ) -> bool {
        let local_light_collection_change_requested = add_local_light.is_some();
        if let Some(kind) = add_local_light {
            let forward = camera_forward(camera);
            let position = (camera.eye + forward * 3.0).to_array();
            let name = match kind {
                LocalLightKind::Point => format!("Point Light {}", world.local_lights().len() + 1),
                LocalLightKind::Spot => format!("Spot Light {}", world.local_lights().len() + 1),
            };
            let light = match kind {
                LocalLightKind::Point => LocalLight::point(name, position),
                LocalLightKind::Spot => LocalLight::spot(name, position, forward.to_array()),
            };
            match world.validate_local_light(&light) {
                Ok(()) => {
                    let index = local_lights_after.len();
                    local_lights_after.push(light);
                    *selected_scene_item = Some(SceneSelection::Light(index));
                }
                Err(error) => self.scene_status = Some(Err(error)),
            }
        }
        local_light_collection_change_requested
    }

    pub(super) fn sync_multi_selection(&mut self, selected_scene_item: Option<SceneSelection>) {
        self.selected_scene_item = selected_scene_item;
        match selected_scene_item {
            Some(selection) => {
                if let Some(id) = object_id(selection) {
                    if !self.multi_selection.contains(&id) {
                        self.multi_selection.clear();
                        self.multi_selection.push(id);
                    }
                } else {
                    self.multi_selection.clear();
                }
            }
            None => self.multi_selection.clear(),
        }
    }
}

pub(super) fn collect_scene_edits(
    world: &World,
    pending: &mut PendingSceneChanges,
) -> Vec<SceneEdit> {
    let mut scene_edits = Vec::new();
    if let Some((group_id, parent)) = pending.parent_change.take()
        && world.model_group_parent(group_id) != parent
    {
        scene_edits.push(SceneEdit::ReparentModelGroup(group_id, parent));
    }
    if let Some((selection, name)) = pending.name_change.take()
        && selected_name(world, selection).is_some_and(|current| current != name.as_str())
    {
        scene_edits.push(SceneEdit::SetName(selection, name));
    }
    if let Some((selection, transform)) = pending.transform_change.take()
        && selected_transform(world, selection).is_some_and(|current| {
            current.position != transform.position
                || current.rotation != transform.rotation
                || current.scale != transform.scale
        })
    {
        scene_edits.push(SceneEdit::SetTransform(selection, transform));
    }
    if let Some((group_id, mut playback)) = pending.animation_change.take()
        && let Some(current) = world
            .model_group(group_id)
            .and_then(|group| group.animation)
    {
        if pending.pause_morph_animation.take() == Some(group_id) {
            playback.playing = false;
        }
        if playback != current {
            scene_edits.push(SceneEdit::SetAnimationPlayback(group_id, playback));
        }
    } else if let Some(group_id) = pending.pause_morph_animation.take()
        && let Some(mut playback) = world
            .model_group(group_id)
            .and_then(|group| group.animation)
    {
        playback.playing = false;
        if world
            .model_group(group_id)
            .and_then(|group| group.animation)
            != Some(playback)
        {
            scene_edits.push(SceneEdit::SetAnimationPlayback(group_id, playback));
        }
    }
    if let Some((selection, weights)) = pending.morph_weights_change.take()
        && let SceneSelection::Part(object_id) | SceneSelection::Object(object_id) = selection
        && world
            .get_object(object_id)
            .is_some_and(|object| object.morph_weights() != weights)
    {
        scene_edits.push(SceneEdit::SetMorphWeights(object_id, weights));
    }
    scene_edits
}
