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
    pub(super) enter_play_mode: bool,
    pub(super) pause_play_mode: bool,
    pub(super) resume_play_mode: bool,
    pub(super) step_play_mode: bool,
    pub(super) stop_play_mode: bool,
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
    pub(super) component_change: Option<(super::ComponentTarget, Vec<super::ObjectComponent>)>,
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

pub(super) struct FrameUiContext<'a, 'renderer> {
    pub(super) camera: Camera,
    pub(super) world: &'a World,
    pub(super) engine: &'a Engine,
    pub(super) camera_cursor_captured: bool,
    pub(super) frame_time: f32,
    pub(super) fps: f32,
    pub(super) cpu_frame_time: f32,
    pub(super) timings: RenderTimings,
    pub(super) renderer_view: &'a RendererEditorSnapshot<'renderer>,
    pub(super) environment_load_queued: bool,
    pub(super) settings: RendererSettings,
    pub(super) settings_before: RendererSettings,
    pub(super) selected_params: MaterialParams,
    pub(super) selected_params_before: MaterialParams,
    pub(super) material_count: usize,
    pub(super) render_state: RenderSnapshot,
    pub(super) initial_render_state: RenderSnapshot,
    pub(super) editor_commands: Vec<EditorCommand>,
    pub(super) scene_commands: Vec<SceneCommand>,
    pub(super) requests: FrameRequests,
    pub(super) pending: PendingSceneChanges,
    pub(super) selected_scene_item: Option<SceneSelection>,
    pub(super) local_lights_before: Vec<LocalLight>,
    pub(super) local_lights_after: Vec<LocalLight>,
    pub(super) scene_modified: bool,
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
    pub(super) fn apply_pending_scene_changes(&mut self, frame: &mut FrameUiContext<'_, '_>) {
        if frame.requests.enter_play_mode {
            frame.editor_commands.push(EditorCommand::EnterPlayMode);
        }
        if frame.requests.pause_play_mode {
            frame.editor_commands.push(EditorCommand::PausePlayMode);
        }
        if frame.requests.resume_play_mode {
            frame.editor_commands.push(EditorCommand::ResumePlayMode);
        }
        if frame.requests.step_play_mode {
            frame.editor_commands.push(EditorCommand::StepPlayMode);
        }
        if frame.requests.stop_play_mode {
            frame.editor_commands.push(EditorCommand::StopPlayMode);
        }
        if frame.engine.simulation_mode() != SimulationMode::Editing {
            frame.pending = PendingSceneChanges::default();
            frame.scene_commands.clear();
            frame.local_lights_after = frame.local_lights_before.clone();
            frame.selected_scene_item = frame
                .selected_scene_item
                .filter(|selection| selection_is_valid(frame.world, *selection));
            frame.requests.undo_requested = false;
            frame.requests.redo_requested = false;
            frame.requests.save_requested = false;
            frame.requests.save_current = false;
            frame.requests.pick_scene_to_save = false;
            frame.requests.pick_scene_to_load = false;
            frame.requests.pick_asset = false;
            frame.requests.add_cube = false;
            frame.requests.add_empty_node = false;
            frame.requests.duplicate_selection = false;
            frame.requests.delete_selection = false;
            frame.requests.add_local_light = None;
            return;
        }
        let local_light_collection_change_requested = self.apply_local_light_requests(
            &frame.camera,
            frame.world,
            frame.requests.add_local_light.take(),
            &mut frame.local_lights_after,
            &mut frame.selected_scene_item,
        );
        let local_lights_changed = frame.local_lights_after != frame.local_lights_before;
        let local_lights_override =
            local_lights_changed.then_some(frame.local_lights_after.as_slice());
        self.sync_multi_selection(frame.selected_scene_item);
        let render_state_modified = frame.settings != frame.settings_before
            || frame.selected_params != frame.selected_params_before;
        let scene_edits = collect_scene_edits(frame.world, &mut frame.pending);
        let transform_edit = self.record_history(HistoryFrame {
            world: frame.world,
            selected_scene_item: frame.selected_scene_item,
            render_state: &frame.render_state,
            scene_edits: &scene_edits,
            render_state_modified,
            local_lights_changed,
            local_light_collection_change_requested,
            local_lights_override,
        });
        frame.scene_modified |= local_lights_changed;
        frame.scene_modified |= render_state_modified;
        if render_state_modified {
            frame.render_state.settings = frame.settings;
            if let Some(params) = frame.render_state.materials.get_mut(self.selected_material) {
                *params = frame.selected_params;
            }
        }
        if frame.requests.save_current {
            self.scene_save_request = Some(PathBuf::from(&self.scene_path));
            self.scene_status = None;
        }
        if !self.context.input(|input| input.pointer.any_down()) {
            self.history.active_transform_selection = None;
            self.history.active_local_light = None;
        }
        let (history_modified, history_state_restored) = self.apply_undo_redo(
            &frame.requests,
            UndoRedoFrame {
                world: frame.world,
                scene_edits: &scene_edits,
                gizmo_scene_edit: frame.pending.gizmo_scene_edit.as_ref(),
                local_lights_override,
                animation_time_change: frame.pending.animation_time_change,
            },
            &mut frame.render_state,
            &mut frame.selected_scene_item,
            &mut frame.scene_commands,
        );
        frame.scene_modified |= history_modified;
        self.emit_scene_commands(
            SceneCommandFrame {
                camera: &frame.camera,
                requests: &frame.requests,
                scene_edits,
                gizmo_scene_edit: frame.pending.gizmo_scene_edit.take(),
                animation_time_change: frame.pending.animation_time_change,
                transform_edit,
                history_state_restored,
                local_lights_changed,
                local_lights_after: std::mem::take(&mut frame.local_lights_after),
                selected_scene_item: frame.selected_scene_item,
            },
            &mut frame.scene_commands,
        );
    }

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
            IoJobPoll::Completed {
                id,
                result,
                cpu_prepare_time,
            } => match *result {
                IoJobResult::AssetImport { path, result } => {
                    if self.active_asset_job == Some(id) {
                        self.active_asset_job = None;
                        self.asset_request = Some((id, path, result, cpu_prepare_time));
                        self.asset_status =
                            Some(Ok("Preparing model for GPU upload...".to_owned()));
                    }
                }
                IoJobResult::SceneLoad { path, result } => {
                    if self.active_scene_load_job == Some(id) {
                        self.active_scene_load_job = None;
                        self.scene_load_request = Some((id, path, result, cpu_prepare_time));
                    }
                }
            },
            IoJobPoll::Failed { id, kind, error } => {
                if kind == IoJobKind::AssetImport && self.active_asset_job == Some(id) {
                    self.active_asset_job = None;
                    self.asset_status = Some(Err(error));
                } else if kind == IoJobKind::SceneLoad && self.active_scene_load_job == Some(id) {
                    self.active_scene_load_job = None;
                    self.scene_status = Some(Err(error));
                }
            }
            IoJobPoll::Cancelled { id, kind } => {
                if kind == IoJobKind::AssetImport && self.active_asset_job == Some(id) {
                    self.active_asset_job = None;
                } else if kind == IoJobKind::SceneLoad && self.active_scene_load_job == Some(id) {
                    self.active_scene_load_job = None;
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
                    if let Some(active_job) = self.active_asset_job.take() {
                        engine.cancel_io_job(active_job);
                    }
                    self.asset_request = None;
                    match engine.start_asset_import(&path) {
                        Ok(id) => {
                            self.active_asset_job = Some(id);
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
                    if let Some(active_job) = self.active_scene_load_job.take() {
                        engine.cancel_io_job(active_job);
                    }
                    self.scene_load_request = None;
                    match engine.start_scene_load(&path) {
                        Ok(id) => {
                            self.active_scene_load_job = Some(id);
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

    pub(super) fn finish_editor_frame(
        &mut self,
        window: &Window,
        output: egui::FullOutput,
        mut frame: FrameUiContext<'_, '_>,
    ) -> Vec<EditorCommand> {
        self.platform
            .handle_platform_output(window, output.platform_output);
        self.run_file_dialogs(window, &frame.requests, &mut frame.editor_commands);
        let FrameUiContext {
            initial_render_state,
            render_state,
            editor_commands,
            scene_commands,
            ..
        } = frame;
        let mut editor_commands = editor_commands;
        if render_state != initial_render_state {
            editor_commands.push(EditorCommand::ApplyState(render_state.into_state()));
        }
        self.finish_frame(
            window,
            output.shapes,
            output.textures_delta,
            output.pixels_per_point,
            editor_commands,
            scene_commands,
        )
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
    if let Some((target, components)) = pending.component_change.take() {
        let current = match target {
            super::ComponentTarget::ModelGroup(id) => world
                .model_group_components(id)
                .map(|values| values.to_vec()),
            super::ComponentTarget::Object(id) => world
                .get_object(id)
                .map(|object| object.components().to_vec()),
        };
        if current.is_some_and(|current| current != components) {
            scene_edits.push(SceneEdit::SetComponents(target, components));
        }
    }
    scene_edits
}

impl DebugUi {
    pub(super) fn draw_editor_ui(
        &mut self,
        input: egui::RawInput,
        frame: &mut FrameUiContext<'_, '_>,
    ) -> egui::FullOutput {
        let context = self.context.clone();
        context.run(input, |context| {
            if !self.visible {
                return;
            }
            Self::handle_shortcuts(context, frame);
            let scene_io_enabled = !frame.engine.is_io_busy()
                && self.scene_save_dialog.is_none()
                && self.scene_load_dialog.is_none()
                && self.scene_save_request.is_none()
                && self.scene_load_request.is_none()
                && self.asset_dialog.is_none()
                && self.asset_request.is_none()
                && frame.engine.simulation_mode() == SimulationMode::Editing;
            if frame.requests.save_requested && scene_io_enabled {
                if self.scene_path.is_empty() {
                    frame.requests.pick_scene_to_save = true;
                } else {
                    frame.requests.save_current = true;
                }
            }
            self.draw_toolbar(context, frame, scene_io_enabled);
            self.draw_sidebar(context, frame);
            if frame.requests.start_profile_capture {
                frame
                    .editor_commands
                    .push(EditorCommand::StartProfileCapture);
            }
            self.draw_viewport(context, frame);
            if self.visible && self.show_camera_settings {
                self.draw_camera_settings_window(context);
            }
        })
    }

    fn handle_shortcuts(context: &egui::Context, frame: &mut FrameUiContext<'_, '_>) {
        let requests = &mut frame.requests;
        let camera_cursor_captured = frame.camera_cursor_captured;
        let wants_keyboard_input = context.wants_keyboard_input();
        context.input_mut(|input| {
            if !wants_keyboard_input {
                requests.undo_requested |=
                    input.consume_key(egui::Modifiers::COMMAND, egui::Key::Z);
                requests.redo_requested |= input
                    .consume_key(egui::Modifiers::COMMAND, egui::Key::Y)
                    || input.consume_key(
                        egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                        egui::Key::Z,
                    );
                if !camera_cursor_captured {
                    requests.delete_selection |=
                        input.consume_key(egui::Modifiers::NONE, egui::Key::Delete);
                }
            }
            requests.save_requested |= input.consume_key(egui::Modifiers::COMMAND, egui::Key::S);
        });
    }

    fn draw_toolbar(
        &mut self,
        context: &egui::Context,
        frame: &mut FrameUiContext<'_, '_>,
        scene_io_enabled: bool,
    ) {
        let engine = frame.engine;
        let renderer_view = frame.renderer_view;
        let environment_load_queued = frame.environment_load_queued;
        let fps = frame.fps;
        let selected_scene_item = frame.selected_scene_item;
        let mut requests = std::mem::take(&mut frame.requests);
        let import_enabled = self.asset_dialog.is_none()
            && !engine.is_io_busy()
            && self.scene_save_dialog.is_none()
            && self.scene_load_dialog.is_none()
            && self.scene_save_request.is_none()
            && self.scene_load_request.is_none();
        egui::TopBottomPanel::top("editor-toolbar")
            .exact_height(42.0)
            .show(context, |ui| {
                egui::MenuBar::new().ui(ui, |ui| {
                    ui.menu_button("File", |ui| {
                        if ui
                            .add_enabled(scene_io_enabled, egui::Button::new("Open scene..."))
                            .clicked()
                        {
                            requests.pick_scene_to_load = true;
                            ui.close();
                        }
                        if ui
                            .add_enabled(
                                scene_io_enabled,
                                egui::Button::new("Save scene").shortcut_text("Ctrl+S"),
                            )
                            .clicked()
                        {
                            if self.scene_path.is_empty() {
                                requests.pick_scene_to_save = true;
                            } else {
                                requests.save_current = true;
                            }
                            ui.close();
                        }
                        if ui
                            .add_enabled(scene_io_enabled, egui::Button::new("Save scene as..."))
                            .clicked()
                        {
                            requests.pick_scene_to_save = true;
                            ui.close();
                        }
                    });
                    if ui
                        .add_enabled(
                            self.history.can_undo(),
                            egui::Button::new("Undo").shortcut_text("Ctrl+Z"),
                        )
                        .clicked()
                    {
                        requests.undo_requested = true;
                    }
                    if ui
                        .add_enabled(
                            self.history.can_redo(),
                            egui::Button::new("Redo").shortcut_text("Ctrl+Y"),
                        )
                        .clicked()
                    {
                        requests.redo_requested = true;
                    }
                    if ui
                        .add_enabled(import_enabled, egui::Button::new("Import model"))
                        .clicked()
                    {
                        requests.pick_asset = true;
                    }
                    if ui
                        .add_enabled(scene_io_enabled, egui::Button::new("Add cube"))
                        .clicked()
                    {
                        requests.add_cube = true;
                    }
                    if ui
                        .add_enabled(scene_io_enabled, egui::Button::new("Add empty node"))
                        .clicked()
                    {
                        requests.add_empty_node = true;
                    }
                    let has_selection =
                        selected_scene_item.is_some() || !self.multi_selection.is_empty();
                    if ui
                        .add_enabled(
                            scene_io_enabled && has_selection,
                            egui::Button::new("Duplicate"),
                        )
                        .clicked()
                    {
                        requests.duplicate_selection = true;
                    }
                    if ui
                        .add_enabled(
                            scene_io_enabled && has_selection,
                            egui::Button::new("Delete"),
                        )
                        .clicked()
                    {
                        requests.delete_selection = true;
                    }
                    ui.separator();
                    match engine.simulation_mode() {
                        SimulationMode::Editing => {
                            if ui.button("Play").clicked() {
                                requests.enter_play_mode = true;
                            }
                        }
                        SimulationMode::Playing => {
                            if ui.button("Pause").clicked() {
                                requests.pause_play_mode = true;
                            }
                            if ui.button("Stop").clicked() {
                                requests.stop_play_mode = true;
                            }
                        }
                        SimulationMode::Paused => {
                            if ui.button("Resume").clicked() {
                                requests.resume_play_mode = true;
                            }
                            if ui.button("Step").clicked() {
                                requests.step_play_mode = true;
                            }
                            if ui.button("Stop").clicked() {
                                requests.stop_play_mode = true;
                            }
                        }
                    }
                    if ui
                        .add_enabled(
                            !renderer_view.environment_is_loading
                                && !environment_load_queued
                                && self.environment_dialog.is_none()
                                && engine.simulation_mode() == SimulationMode::Editing,
                            egui::Button::new("Load HDR"),
                        )
                        .clicked()
                    {
                        requests.pick_environment = true;
                    }
                    ui.separator();
                    match engine.simulation_mode() {
                        SimulationMode::Editing => {}
                        SimulationMode::Playing => {
                            ui.label(
                                egui::RichText::new("PLAY MODE")
                                    .strong()
                                    .color(egui::Color32::from_rgb(100, 220, 140)),
                            );
                        }
                        SimulationMode::Paused => {
                            ui.label(
                                egui::RichText::new("PAUSED")
                                    .strong()
                                    .color(egui::Color32::from_rgb(255, 200, 90)),
                            );
                            ui.label(format!("STEP {} · 1/60s", engine.fixed_step_count()));
                        }
                    }
                    for (mode, label) in [
                        (GizmoMode::Move, "Move"),
                        (GizmoMode::Rotate, "Rotate"),
                        (GizmoMode::Scale, "Scale"),
                    ] {
                        if ui
                            .add_enabled(
                                engine.simulation_mode() == SimulationMode::Editing,
                                egui::Button::selectable(self.gizmo_mode == mode, label),
                            )
                            .clicked()
                        {
                            self.gizmo_mode = mode;
                        }
                    }
                    ui.menu_button("View", |ui| {
                        if ui.button("Camera controls...").clicked() {
                            self.show_camera_settings = true;
                            ui.close();
                        }
                    });
                    ui.separator();
                    ui.label(format!("{:.0} FPS", fps));
                });
            });
        frame.requests = requests;
    }

    fn draw_sidebar(&mut self, context: &egui::Context, frame: &mut FrameUiContext<'_, '_>) {
        let world = frame.world;
        let engine = frame.engine;
        let renderer_view = frame.renderer_view;
        let environment_load_queued = frame.environment_load_queued;
        let frame_time = frame.frame_time;
        let fps = frame.fps;
        let cpu_frame_time = frame.cpu_frame_time;
        let timings = frame.timings;
        let material_count = frame.material_count;
        let mut settings = frame.settings;
        let mut selected_params = frame.selected_params;
        let mut requests = std::mem::take(&mut frame.requests);
        let mut pending = std::mem::take(&mut frame.pending);
        let mut selected_scene_item = frame.selected_scene_item;
        let mut local_lights_after = std::mem::take(&mut frame.local_lights_after);
        egui::SidePanel::right("editor-sidebar")
            .default_width(400.0)
            .width_range(320.0..=520.0)
            .resizable(true)
            .show(context, |ui| {
                ui.horizontal(|ui| {
                    if ui
                        .selectable_label(self.active_tab == EditorTab::Scene, "Scene")
                        .clicked()
                    {
                        self.active_tab = EditorTab::Scene;
                    }
                    if ui
                        .selectable_label(self.active_tab == EditorTab::Lights, "Lights")
                        .clicked()
                    {
                        self.active_tab = EditorTab::Lights;
                    }
                    if ui
                        .selectable_label(self.active_tab == EditorTab::Animation, "Animation")
                        .clicked()
                    {
                        self.active_tab = EditorTab::Animation;
                    }
                    if ui
                        .selectable_label(self.active_tab == EditorTab::Render, "Render")
                        .clicked()
                    {
                        self.active_tab = EditorTab::Render;
                    }
                });
                ui.separator();

                egui::ScrollArea::vertical()
                    .id_salt("editor-sidebar-content")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if engine.simulation_mode() != SimulationMode::Editing {
                            ui.weak("Stop Play mode to edit colliders and components.");
                            ui.disable();
                        }
                        if self.active_tab == EditorTab::Scene {
                            draw_scene_panel(ScenePanelContext {
                                ui,
                                world,
                                meshes: renderer_view.meshes,
                                scene_path: &self.scene_path,
                                scene_dirty: self.scene_dirty,
                                scene_loading: engine.io_job_status(IoJobKind::SceneLoad)
                                    != EngineIoJobStatus::Idle,
                                scene_load_dialog: self.scene_load_dialog.is_some(),
                                scene_save_dialog: self.scene_save_dialog.is_some(),
                                scene_status: &self.scene_status,
                                trigger_event_log: &self.trigger_event_log,
                                asset_path: &self.asset_path,
                                asset_dialog: self.asset_dialog.is_some(),
                                asset_import: engine.io_job_status(IoJobKind::AssetImport)
                                    != EngineIoJobStatus::Idle,
                                asset_status: &self.asset_status,
                                stored_selection: &mut self.selected_scene_item,
                                selected_scene_item: &mut selected_scene_item,
                                multi_selection: &self.multi_selection,
                                morph_filter: &mut self.morph_filter,
                                parent_change: &mut pending.parent_change,
                                name_change: &mut pending.name_change,
                                transform_change: &mut pending.transform_change,
                                component_change: &mut pending.component_change,
                            });
                        } else if self.active_tab == EditorTab::Lights {
                            selected_scene_item = draw_lights_panel(
                                &mut self.scene_status,
                                ui,
                                world,
                                &mut local_lights_after,
                                selected_scene_item,
                                &mut requests.add_local_light,
                                &mut requests.delete_selection,
                            );
                        } else if self.active_tab == EditorTab::Animation {
                            draw_animation_panel(
                                ui,
                                selected_scene_item,
                                world,
                                &mut self.morph_filter,
                                &mut pending.animation_change,
                                &mut pending.animation_time_change,
                                &mut pending.pause_morph_animation,
                                &mut pending.morph_weights_change,
                            );
                        } else {
                            let environment_is_loading =
                                renderer_view.environment_is_loading || environment_load_queued;
                            let actions: RenderPanelActions =
                                draw_render_panel(RenderPanelContext {
                                    ui,
                                    frame_time,
                                    fps,
                                    cpu_frame_time,
                                    timings,
                                    supported_msaa_samples: renderer_view.supported_msaa_samples,
                                    environment_name: renderer_view.environment_name,
                                    environment_mip_count: renderer_view.environment_mip_count,
                                    environment_is_loading,
                                    material_labels: &renderer_view.material_labels,
                                    settings: &mut settings,
                                    selected_params: &mut selected_params,
                                    selected_material: &mut self.selected_material,
                                    material_count,
                                    profile_capture: &mut self.profile_capture,
                                    profile_status: &mut self.profile_status,
                                    environment_dialog: self.environment_dialog.is_some(),
                                    environment_path: &mut self.environment_path,
                                    status: &self.status,
                                });
                            requests.load_environment |= actions.load_environment;
                            requests.pick_environment |= actions.pick_environment;
                            requests.start_profile_capture = actions.start_profile_capture;
                        }
                    });
                ui.separator();
                ui.small("LMB: select/marquee/drag | Ctrl+LMB: add/remove | RMB: look");
            });
        frame.settings = settings;
        frame.selected_params = selected_params;
        frame.requests = requests;
        frame.pending = pending;
        frame.selected_scene_item = selected_scene_item;
        frame.local_lights_after = local_lights_after;
    }

    fn draw_viewport(&mut self, context: &egui::Context, frame: &mut FrameUiContext<'_, '_>) {
        let camera = &frame.camera;
        let world = frame.world;
        let render_state = &frame.render_state;
        let mut pending = std::mem::take(&mut frame.pending);
        let mut selected_scene_item = frame.selected_scene_item;
        let mut local_lights_after = std::mem::take(&mut frame.local_lights_after);
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(context, |ui| {
                let viewport_rect = ui.max_rect();
                self.viewport_rect = Some(viewport_rect);
                let had_gizmo_drag = self.gizmo_drag.is_some();
                let had_multi_drag = self.multi_drag.is_some();
                if frame.engine.simulation_mode() == SimulationMode::Editing {
                    pending.gizmo_scene_edit = paint_scene_gizmo(
                        ui,
                        viewport_rect,
                        context.screen_rect(),
                        camera,
                        world,
                        &mut local_lights_after,
                        &mut selected_scene_item,
                        &mut self.multi_selection,
                        &mut self.marquee_selection,
                        &mut self.multi_drag,
                        self.gizmo_mode,
                        &mut self.gizmo_drag,
                    );
                } else {
                    self.gizmo_drag = None;
                    self.multi_drag = None;
                    self.marquee_selection = None;
                }
                if !had_gizmo_drag && self.gizmo_drag.is_some() {
                    self.history
                        .record_gizmo_start(world, selected_scene_item, render_state);
                }
                if !had_multi_drag && self.multi_drag.is_some() {
                    self.history
                        .record_gizmo_start(world, selected_scene_item, render_state);
                }
            });
        frame.pending = pending;
        frame.selected_scene_item = selected_scene_item;
        frame.local_lights_after = local_lights_after;
    }

    fn draw_camera_settings_window(&mut self, context: &egui::Context) {
        egui::Window::new("Camera controls")
            .default_width(300.0)
            .resizable(false)
            .open(&mut self.show_camera_settings)
            .show(context, |ui| {
                ui.label("Viewport navigation");
                ui.separator();
                ui.horizontal(|ui| {
                    if ui
                        .selectable_label(
                            self.camera_control_mode == CameraControlMode::ClickToCapture,
                            "Click to capture",
                        )
                        .clicked()
                    {
                        self.camera_control_mode = CameraControlMode::ClickToCapture;
                    }
                    if ui
                        .selectable_label(
                            self.camera_control_mode == CameraControlMode::HoldMouseButton,
                            "Hold mouse",
                        )
                        .clicked()
                    {
                        self.camera_control_mode = CameraControlMode::HoldMouseButton;
                    }
                });
                if self.camera_control_mode == CameraControlMode::ClickToCapture {
                    ui.label("Click the viewport to capture the cursor.");
                    ui.label("Press Esc to release it.");
                } else {
                    ui.horizontal(|ui| {
                        ui.label("Look while holding");
                        egui::ComboBox::from_id_salt("camera-look-button")
                            .selected_text(match self.camera_look_button {
                                CameraLookButton::Left => "LMB",
                                CameraLookButton::Right => "RMB",
                            })
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    &mut self.camera_look_button,
                                    CameraLookButton::Right,
                                    "Right mouse button",
                                );
                                ui.selectable_value(
                                    &mut self.camera_look_button,
                                    CameraLookButton::Left,
                                    "Left mouse button",
                                );
                            });
                    });
                    ui.label("The cursor returns when the button is released.");
                }
                ui.separator();
                ui.label("Move: W A S D");
                ui.label("Up / down: Space / Shift");
            });
    }
}
