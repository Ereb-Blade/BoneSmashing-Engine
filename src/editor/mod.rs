use crate::asset::MaterialParams;
use crate::asset::prepared::CpuPreparedAsset;
use crate::camera::Camera;
use crate::core::{MATERIAL_DEFAULT, MESH_CUBE};
use crate::engine::{Engine, EngineIoJobStatus, SimulationMode};
use crate::io_jobs::CpuPreparedScene;
use crate::io_jobs::{IoJobId, IoJobKind, IoJobPoll, IoJobResult};
use crate::math::Transform;
use crate::render_settings::RendererSettings;
use crate::renderer::state::{
    RenderTimings, RendererEditorSnapshot, RendererProfileSnapshot, RendererStateSnapshot,
};
use crate::scene::{
    LocalLight, LocalLightKind, ModelAnimationPlayback, ModelGroupId, ObjectComponent, ObjectId,
    RaycastEntity, RenderObject, SceneEnvironment, World, WorldEvent,
};
use glam::{EulerRot, Quat, Vec3};
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::Instant;
use winit::window::Window;

mod frame;
mod history;
mod panels;
mod profile;
mod selection;
mod viewport;
use frame::{FrameRequests, FrameUiContext, PendingSceneChanges};
use history::UndoHistory;
use profile::ProfileCapture;
#[cfg(test)]
use profile::{ProfileCapturePhase, ProfileSummary, summarize_profile_metric};
#[cfg(test)]
use selection::selected_parent_world_matrix;
use selection::{
    selected_name, selected_transform, selection_is_valid, show_local_light_tree,
    show_model_group_tree,
};
#[cfg(test)]
use viewport::axis_vector;
use viewport::{GizmoDrag, GizmoMode, object_id, paint_scene_gizmo};
use viewport::{MarqueeSelection, MultiDrag};
#[cfg(test)]
use viewport::{
    drag_local_light, gizmo_axis_increment, marquee_scene_objects, multi_selection_world_position,
    pick_local_light_icon, pick_scene_object, project_to_screen,
    rotate_object_transform_around_pivot, rotation_ring_basis,
};

use panels::{
    RenderPanelActions, RenderPanelContext, ScenePanelContext, draw_animation_panel,
    draw_lights_panel, draw_render_panel, draw_scene_panel,
};

struct PreparedFrame {
    paint_jobs: Vec<egui::ClippedPrimitive>,
    textures_delta: egui::TexturesDelta,
    screen: egui_wgpu::ScreenDescriptor,
}

fn insert_trigger_event_log(log: &mut Vec<String>, message: String) {
    if message.starts_with("TRIGGER STAY:")
        && let Some(existing) = log.iter().position(|entry| entry == &message)
    {
        log.swap(existing, 0);
        return;
    }
    log.insert(0, message);
    log.truncate(12);
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CameraControlMode {
    ClickToCapture,
    HoldMouseButton,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CameraLookButton {
    Left,
    Right,
}

impl CameraLookButton {
    pub fn mouse_button(self) -> winit::event::MouseButton {
        match self {
            Self::Left => winit::event::MouseButton::Left,
            Self::Right => winit::event::MouseButton::Right,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SceneSelection {
    Model(ModelGroupId),
    Part(ObjectId),
    Object(ObjectId),
    Light(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ComponentTarget {
    ModelGroup(ModelGroupId),
    Object(ObjectId),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditorTab {
    Scene,
    Lights,
    Animation,
    Render,
}

#[derive(Clone, PartialEq)]
struct RenderSnapshot {
    settings: RendererSettings,
    materials: Vec<MaterialParams>,
}

pub(crate) enum EditorCommand {
    ApplyState(RendererStateSnapshot),
    LoadEnvironment(Option<PathBuf>),
    StartProfileCapture,
    EnterPlayMode,
    PausePlayMode,
    ResumePlayMode,
    StepPlayMode,
    StopPlayMode,
    Scene(SceneCommand),
}

pub(crate) enum SceneCommand {
    AddObject(RenderObject),
    AddEmptyNode { name: String, transform: Transform },
    SetLocalLights(Vec<LocalLight>),
    Edit(Vec<SceneEdit>),
    SetTransform(SceneSelection, Transform),
    SetAnimationTime(ModelGroupId, f32),
    RestoreWorld(Box<World>),
    DuplicateSceneItem(SceneSelection),
    DeleteSceneItem(SceneSelection),
    DeleteSceneItems(Vec<SceneSelection>),
}

#[derive(Clone)]
pub(crate) enum SceneEdit {
    SetName(SceneSelection, String),
    SetTransform(SceneSelection, Transform),
    SetMultipleTransforms(Vec<(ObjectId, Transform)>),
    ReparentModelGroup(ModelGroupId, Option<ModelGroupId>),
    SetAnimationPlayback(ModelGroupId, ModelAnimationPlayback),
    SetMorphWeights(ObjectId, Vec<f32>),
    SetComponents(ComponentTarget, Vec<ObjectComponent>),
}

impl SceneEdit {
    pub(crate) fn validate(&self, world: &World) -> Result<(), String> {
        match self {
            Self::SetName(selection, _) => match selection {
                SceneSelection::Model(id) => {
                    if world.model_group(*id).is_none() {
                        return Err("Model group no longer exists".to_owned());
                    }
                }
                SceneSelection::Part(id) | SceneSelection::Object(id) => {
                    if world.get_object(*id).is_none() {
                        return Err("Scene object no longer exists".to_owned());
                    }
                }
                SceneSelection::Light(_) => {
                    return Err("Local light names must be edited in the Lights panel".to_owned());
                }
            },
            Self::SetTransform(selection, transform) => {
                match selection {
                    SceneSelection::Model(id) => {
                        if world.model_group(*id).is_none() {
                            return Err("Model group no longer exists".to_owned());
                        }
                        if world.model_group_components(*id).is_some_and(|components| {
                            components.iter().any(|component| {
                                matches!(component, ObjectComponent::PhysicsBody { .. })
                            })
                        }) {
                            crate::scene::world::validate_physics_body_transform(transform)?;
                        }
                    }
                    SceneSelection::Part(id) | SceneSelection::Object(id) => {
                        let object = world
                            .get_object(*id)
                            .ok_or("Scene object no longer exists")?;
                        if object.components().iter().any(|component| {
                            matches!(component, ObjectComponent::PhysicsBody { .. })
                        }) {
                            crate::scene::world::validate_physics_body_transform(transform)?;
                        }
                    }
                    SceneSelection::Light(_) => {
                        return Err(
                            "Local light transforms must be edited in the Lights panel".to_owned()
                        );
                    }
                }
            }
            Self::SetMultipleTransforms(transforms) => {
                for (object_id, transform) in transforms {
                    let object = world
                        .get_object(*object_id)
                        .ok_or("Scene object no longer exists")?;
                    if object
                        .components()
                        .iter()
                        .any(|component| matches!(component, ObjectComponent::PhysicsBody { .. }))
                    {
                        crate::scene::world::validate_physics_body_transform(transform)?;
                    }
                }
            }
            Self::ReparentModelGroup(group_id, parent) => {
                if world.model_group(*group_id).is_none() {
                    return Err("Model group no longer exists".to_owned());
                }
                if parent.is_some()
                    && world
                        .model_group_components(*group_id)
                        .is_some_and(|components| {
                            components.iter().any(|component| {
                                matches!(component, ObjectComponent::PhysicsBody { .. })
                            })
                        })
                {
                    return Err("PhysicsBody must remain attached to a root scene node".to_owned());
                }
                if world.model_group_parent(*group_id) != *parent {
                    world.validate_reparent_model_group_preserving_world(*group_id, *parent)?;
                }
            }
            Self::SetAnimationPlayback(group_id, _) => {
                let group = world
                    .model_group(*group_id)
                    .ok_or("Model group no longer exists")?;
                if group.animation.is_none() {
                    return Err("Model group has no animation playback".to_owned());
                }
            }
            Self::SetMorphWeights(object_id, weights) => {
                let object = world
                    .get_object(*object_id)
                    .ok_or("Scene object no longer exists")?;
                if weights.len() != object.morph_weights().len() {
                    return Err(
                        "Scene object morph weight count does not match its morph targets"
                            .to_owned(),
                    );
                }
            }
            Self::SetComponents(target, components) => {
                if components.len() > crate::scene::world::MAX_COMPONENTS_PER_ENTITY {
                    return Err("Too many components for scene entity".to_owned());
                }
                for component in components {
                    component.validate()?;
                }
                match target {
                    ComponentTarget::Object(id) if world.get_object(*id).is_none() => {
                        return Err("Scene object no longer exists".to_owned());
                    }
                    ComponentTarget::ModelGroup(id) if world.model_group(*id).is_none() => {
                        return Err("Model group no longer exists".to_owned());
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    pub(crate) fn apply(&self, world: &mut World) -> Result<bool, String> {
        self.validate(world)?;
        self.apply_after_validation(world)
    }

    pub(crate) fn apply_after_validation(&self, world: &mut World) -> Result<bool, String> {
        match self {
            Self::SetName(selection, name) => {
                let current = match selection {
                    SceneSelection::Model(id) => {
                        &mut world
                            .model_group_mut(*id)
                            .ok_or("Model group no longer exists")?
                            .name
                    }
                    SceneSelection::Part(id) | SceneSelection::Object(id) => {
                        &mut world
                            .get_object_mut(*id)
                            .ok_or("Scene object no longer exists")?
                            .name
                    }
                    SceneSelection::Light(_) => {
                        return Err(
                            "Local light names must be edited in the Lights panel".to_owned()
                        );
                    }
                };
                if *current == *name {
                    Ok(false)
                } else {
                    *current = name.clone();
                    Ok(true)
                }
            }
            Self::SetTransform(selection, transform) => {
                let current = match selection {
                    SceneSelection::Model(id) => {
                        &mut world
                            .model_group_mut(*id)
                            .ok_or("Model group no longer exists")?
                            .transform
                    }
                    SceneSelection::Part(id) | SceneSelection::Object(id) => {
                        &mut world
                            .get_object_mut(*id)
                            .ok_or("Scene object no longer exists")?
                            .transform
                    }
                    SceneSelection::Light(_) => {
                        return Err(
                            "Local light transforms must be edited in the Lights panel".to_owned()
                        );
                    }
                };
                let changed = current.position != transform.position
                    || current.rotation != transform.rotation
                    || current.scale != transform.scale;
                if changed {
                    *current = *transform;
                }
                Ok(changed)
            }
            Self::SetMultipleTransforms(transforms) => {
                let mut changed = false;
                for (object_id, transform) in transforms {
                    let Some(current) = world.get_object_mut(*object_id) else {
                        return Err("Scene object no longer exists".to_owned());
                    };
                    let changed_transform = current.transform.position != transform.position
                        || current.transform.rotation != transform.rotation
                        || current.transform.scale != transform.scale;
                    if changed_transform {
                        current.transform = *transform;
                        changed = true;
                    }
                }
                Ok(changed)
            }
            Self::ReparentModelGroup(group_id, parent) => {
                if world.model_group(*group_id).is_none() {
                    return Err("Model group no longer exists".to_owned());
                }
                if world.model_group_parent(*group_id) == *parent {
                    return Ok(false);
                }
                world.reparent_model_group_preserving_world(*group_id, *parent)?;
                Ok(true)
            }
            Self::SetAnimationPlayback(group_id, playback) => {
                let group = world
                    .model_group_mut(*group_id)
                    .ok_or("Model group no longer exists")?;
                let current = group
                    .animation
                    .as_mut()
                    .ok_or("Model group has no animation playback")?;
                if *current == *playback {
                    Ok(false)
                } else {
                    *current = *playback;
                    Ok(true)
                }
            }
            Self::SetMorphWeights(object_id, weights) => {
                let object = world
                    .get_object_mut(*object_id)
                    .ok_or("Scene object no longer exists")?;
                if object.morph_weights() == weights {
                    Ok(false)
                } else {
                    object.set_morph_weights(weights);
                    Ok(true)
                }
            }
            Self::SetComponents(target, components) => match target {
                ComponentTarget::Object(id) => {
                    let object = world
                        .get_object(*id)
                        .ok_or("Scene object no longer exists")?;
                    if object.components() == components {
                        return Ok(false);
                    }
                    world.set_object_components(*id, components.clone())?;
                    Ok(true)
                }
                ComponentTarget::ModelGroup(id) => {
                    let current = world
                        .model_group_components(*id)
                        .ok_or("Model group no longer exists")?;
                    if current == components {
                        return Ok(false);
                    }
                    world.set_model_group_components(*id, components.clone())?;
                    Ok(true)
                }
            },
        }
    }
}

impl RenderSnapshot {
    fn capture(state: &RendererStateSnapshot) -> Self {
        Self {
            settings: state.settings,
            materials: state.materials.clone(),
        }
    }

    fn into_state(self) -> RendererStateSnapshot {
        RendererStateSnapshot {
            settings: self.settings,
            materials: self.materials,
        }
    }
}

pub struct DebugUi {
    context: egui::Context,
    platform: egui_winit::State,
    renderer: egui_wgpu::Renderer,
    visible: bool,
    active_tab: EditorTab,
    show_camera_settings: bool,
    camera_control_mode: CameraControlMode,
    camera_look_button: CameraLookButton,
    environment_path: String,
    status: Option<Result<String, String>>,
    environment_dialog: Option<mpsc::Receiver<Option<PathBuf>>>,
    selected_material: usize,
    asset_path: String,
    asset_status: Option<Result<String, String>>,
    asset_request: Option<(
        IoJobId,
        PathBuf,
        Result<CpuPreparedAsset, String>,
        std::time::Duration,
    )>,
    active_asset_job: Option<IoJobId>,
    asset_dialog: Option<mpsc::Receiver<Option<PathBuf>>>,
    scene_path: String,
    scene_dirty: bool,
    scene_status: Option<Result<String, String>>,
    trigger_event_log: Vec<String>,
    trigger_stay_log_last: Option<Instant>,
    profile_capture: Option<ProfileCapture>,
    profile_status: Option<Result<String, String>>,
    scene_save_dialog: Option<mpsc::Receiver<Option<PathBuf>>>,
    scene_load_dialog: Option<mpsc::Receiver<Option<PathBuf>>>,
    scene_save_request: Option<PathBuf>,
    scene_load_request: Option<(
        IoJobId,
        PathBuf,
        Result<CpuPreparedScene, String>,
        std::time::Duration,
    )>,
    active_scene_load_job: Option<IoJobId>,
    scene_environment_request: Option<Option<PathBuf>>,
    scene_environment_load_pending: bool,
    selected_scene_item: Option<SceneSelection>,
    multi_selection: Vec<ObjectId>,
    marquee_selection: Option<MarqueeSelection>,
    multi_drag: Option<MultiDrag>,
    morph_filter: String,
    history: UndoHistory,
    gizmo_mode: GizmoMode,
    gizmo_drag: Option<GizmoDrag>,
    viewport_rect: Option<egui::Rect>,
    last_pointer_pos: Option<egui::Pos2>,
    prepared: Option<PreparedFrame>,
}

fn edit_transform(ui: &mut egui::Ui, transform: &mut Transform) -> bool {
    let (mut pitch, mut yaw, mut roll) = transform.rotation.to_euler(EulerRot::XYZ);
    pitch = pitch.to_degrees();
    yaw = yaw.to_degrees();
    roll = roll.to_degrees();
    let mut changed = false;
    let mut rotation_changed = false;
    egui::Grid::new("transform-inspector")
        .num_columns(4)
        .spacing(egui::vec2(6.0, 5.0))
        .show(ui, |ui| {
            ui.weak("");
            ui.weak("X");
            ui.weak("Y");
            ui.weak("Z");
            ui.end_row();

            ui.label("Position");
            changed |= ui
                .add_sized(
                    [72.0, 26.0],
                    egui::DragValue::new(&mut transform.position.x)
                        .speed(0.1)
                        .range(-100_000.0..=100_000.0),
                )
                .changed();
            changed |= ui
                .add_sized(
                    [72.0, 26.0],
                    egui::DragValue::new(&mut transform.position.y)
                        .speed(0.1)
                        .range(-100_000.0..=100_000.0),
                )
                .changed();
            changed |= ui
                .add_sized(
                    [72.0, 26.0],
                    egui::DragValue::new(&mut transform.position.z)
                        .speed(0.1)
                        .range(-100_000.0..=100_000.0),
                )
                .changed();
            ui.end_row();

            ui.label("Rotation");
            let value_changed = ui
                .add_sized(
                    [72.0, 26.0],
                    egui::DragValue::new(&mut pitch)
                        .speed(1.0)
                        .range(-36_000.0..=36_000.0)
                        .suffix("°"),
                )
                .changed();
            rotation_changed |= value_changed;
            changed |= value_changed;
            let value_changed = ui
                .add_sized(
                    [72.0, 26.0],
                    egui::DragValue::new(&mut yaw)
                        .speed(1.0)
                        .range(-36_000.0..=36_000.0)
                        .suffix("°"),
                )
                .changed();
            rotation_changed |= value_changed;
            changed |= value_changed;
            let value_changed = ui
                .add_sized(
                    [72.0, 26.0],
                    egui::DragValue::new(&mut roll)
                        .speed(1.0)
                        .range(-36_000.0..=36_000.0)
                        .suffix("°"),
                )
                .changed();
            rotation_changed |= value_changed;
            changed |= value_changed;
            ui.end_row();

            ui.label("Scale");
            changed |= ui
                .add_sized(
                    [72.0, 26.0],
                    egui::DragValue::new(&mut transform.scale.x)
                        .speed(0.05)
                        .range(-1_000.0..=1_000.0),
                )
                .changed();
            changed |= ui
                .add_sized(
                    [72.0, 26.0],
                    egui::DragValue::new(&mut transform.scale.y)
                        .speed(0.05)
                        .range(-1_000.0..=1_000.0),
                )
                .changed();
            changed |= ui
                .add_sized(
                    [72.0, 26.0],
                    egui::DragValue::new(&mut transform.scale.z)
                        .speed(0.05)
                        .range(-1_000.0..=1_000.0),
                )
                .changed();
            ui.end_row();
        });
    if rotation_changed {
        transform.rotation = Quat::from_euler(
            EulerRot::XYZ,
            pitch.to_radians(),
            yaw.to_radians(),
            roll.to_radians(),
        );
    }
    changed
}

fn edit_vec3_fields(ui: &mut egui::Ui, label: &str, values: &mut [f32; 3]) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(label);
        for (axis, value) in ["X", "Y", "Z"].into_iter().zip(values) {
            ui.weak(axis);
            changed |= ui
                .add(
                    egui::DragValue::new(value)
                        .speed(0.05)
                        .range(-1000.0..=1000.0),
                )
                .changed();
        }
    });
    changed
}

fn world_with_pending_edits(
    world: &World,
    scene_edits: &[SceneEdit],
    gizmo_edit: Option<&SceneEdit>,
    local_lights: Option<&[LocalLight]>,
    animation_time: Option<(ModelGroupId, f32)>,
) -> Result<World, String> {
    let mut pending = world.clone();
    for edit in scene_edits {
        edit.apply(&mut pending)?;
    }
    if let Some(edit) = gizmo_edit {
        edit.apply(&mut pending)?;
    }
    if let Some(local_lights) = local_lights {
        pending.set_local_lights(local_lights.to_vec());
    }
    if let Some((group_id, time)) = animation_time {
        pending
            .model_group_mut(group_id)
            .and_then(|group| group.animation.as_mut())
            .ok_or("Model group has no animation playback")?
            .time = time;
    }
    Ok(pending)
}

impl DebugUi {
    pub fn new(window: &Arc<Window>, device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let context = egui::Context::default();
        let mut visuals = egui::Visuals::dark();
        visuals.override_text_color = Some(egui::Color32::from_rgb(222, 222, 222));
        visuals.weak_text_color = Some(egui::Color32::from_rgb(150, 150, 150));
        visuals.panel_fill = egui::Color32::from_rgb(30, 30, 30);
        visuals.window_fill = egui::Color32::from_rgb(38, 38, 38);
        visuals.extreme_bg_color = egui::Color32::from_rgb(24, 24, 24);
        visuals.faint_bg_color = egui::Color32::from_rgb(44, 44, 44);
        visuals.selection.bg_fill = egui::Color32::from_rgb(68, 68, 68);
        visuals.selection.stroke = egui::Stroke::new(1.0_f32, egui::Color32::from_gray(115));
        visuals.widgets.noninteractive.bg_fill = egui::Color32::from_rgb(36, 36, 36);
        visuals.widgets.noninteractive.bg_stroke =
            egui::Stroke::new(1.0_f32, egui::Color32::from_gray(53));
        visuals.widgets.inactive.bg_fill = egui::Color32::from_rgb(48, 48, 48);
        visuals.widgets.inactive.weak_bg_fill = egui::Color32::from_rgb(42, 42, 42);
        visuals.widgets.inactive.bg_stroke =
            egui::Stroke::new(1.0_f32, egui::Color32::from_gray(72));
        visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(61, 61, 61);
        visuals.widgets.hovered.weak_bg_fill = egui::Color32::from_rgb(56, 56, 56);
        visuals.widgets.hovered.bg_stroke =
            egui::Stroke::new(1.0_f32, egui::Color32::from_gray(90));
        visuals.widgets.active.bg_fill = egui::Color32::from_rgb(68, 68, 68);
        visuals.widgets.active.weak_bg_fill = egui::Color32::from_rgb(62, 62, 62);
        visuals.widgets.open.bg_fill = egui::Color32::from_rgb(48, 48, 48);
        visuals.widgets.open.weak_bg_fill = egui::Color32::from_rgb(48, 48, 48);
        visuals.collapsing_header_frame = true;
        visuals.button_frame = true;
        context.set_visuals(visuals);
        let mut style = (*context.style()).clone();
        style.spacing.item_spacing = egui::vec2(8.0, 7.0);
        style.spacing.button_padding = egui::vec2(10.0, 7.0);
        style.spacing.window_margin = egui::Margin::same(12);
        style.spacing.menu_margin = egui::Margin::same(8);
        context.set_style(style);
        let platform = egui_winit::State::new(
            context.clone(),
            egui::ViewportId::ROOT,
            window.as_ref(),
            Some(window.scale_factor() as f32),
            window.theme(),
            Some(device.limits().max_texture_dimension_2d as usize),
        );
        Self {
            context,
            platform,
            renderer: egui_wgpu::Renderer::new(device, format, None, 1, false),
            visible: true,
            active_tab: EditorTab::Scene,
            show_camera_settings: false,
            camera_control_mode: CameraControlMode::HoldMouseButton,
            camera_look_button: CameraLookButton::Right,
            environment_path: String::new(),
            status: None,
            environment_dialog: None,
            selected_material: 0,
            asset_path: String::new(),
            asset_status: None,
            asset_request: None,
            active_asset_job: None,
            asset_dialog: None,
            scene_path: String::new(),
            scene_dirty: false,
            scene_status: None,
            trigger_event_log: Vec::new(),
            trigger_stay_log_last: None,
            profile_capture: None,
            profile_status: None,
            scene_save_dialog: None,
            scene_load_dialog: None,
            scene_save_request: None,
            scene_load_request: None,
            active_scene_load_job: None,
            scene_environment_request: None,
            scene_environment_load_pending: false,
            selected_scene_item: None,
            multi_selection: Vec::new(),
            marquee_selection: None,
            multi_drag: None,
            morph_filter: String::new(),
            history: UndoHistory::default(),
            gizmo_mode: GizmoMode::Move,
            gizmo_drag: None,
            viewport_rect: None,
            last_pointer_pos: None,
            prepared: None,
        }
    }

    pub fn on_window_event(&mut self, window: &Window, event: &winit::event::WindowEvent) -> bool {
        let consumed = self.platform.on_window_event(window, event).consumed;
        if let winit::event::WindowEvent::CursorMoved { position, .. } = event {
            let pixels_per_point = window.scale_factor() as f32;
            self.last_pointer_pos = Some(egui::pos2(
                position.x as f32 / pixels_per_point,
                position.y as f32 / pixels_per_point,
            ));
        }
        let pointer_in_viewport = self.last_pointer_pos.is_some_and(|position| {
            self.viewport_rect
                .is_some_and(|rect| rect.contains(position))
        });
        if self.visible
            && pointer_in_viewport
            && self.camera_control_mode == CameraControlMode::HoldMouseButton
            && matches!(
                event,
                winit::event::WindowEvent::MouseInput {
                    state: winit::event::ElementState::Pressed,
                    button: winit::event::MouseButton::Left,
                    ..
                }
            )
        {
            return true;
        }
        if self.visible
            && pointer_in_viewport
            && self.camera_control_mode == CameraControlMode::ClickToCapture
            && matches!(
                event,
                winit::event::WindowEvent::MouseInput {
                    state: winit::event::ElementState::Pressed,
                    button: winit::event::MouseButton::Left,
                    ..
                }
            )
        {
            return false;
        }
        if self.visible
            && pointer_in_viewport
            && self.camera_control_mode == CameraControlMode::HoldMouseButton
            && matches!(
                event,
                winit::event::WindowEvent::MouseInput {
                    state: winit::event::ElementState::Pressed,
                    button,
                    ..
                } if *button == self.camera_look_button.mouse_button()
            )
        {
            return false;
        }
        consumed
    }

    pub fn toggle(&mut self) {
        self.visible = !self.visible;
    }

    pub fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    pub fn camera_control_mode(&self) -> CameraControlMode {
        self.camera_control_mode
    }

    pub fn camera_look_button(&self) -> CameraLookButton {
        self.camera_look_button
    }

    pub fn profile_capture_active(&self) -> bool {
        self.profile_capture.is_some()
    }

    pub fn profile_environment_ready(&self, environment_is_loading: bool) -> bool {
        self.scene_environment_request.is_none()
            && !self.scene_environment_load_pending
            && !environment_is_loading
    }

    pub fn start_profile_capture(
        &mut self,
        camera: &Camera,
        renderer_snapshot: RendererProfileSnapshot,
        world: &World,
        timings: RenderTimings,
    ) {
        if self.profile_capture.is_none() {
            self.profile_capture = Some(ProfileCapture::new(
                camera,
                renderer_snapshot,
                world,
                self.scene_path.clone(),
                timings,
            ));
        }
    }

    pub fn take_profile_status(&mut self) -> Option<Result<String, String>> {
        self.profile_status.take()
    }

    pub fn animation_controller_target(&self, world: &World) -> Option<ModelGroupId> {
        if self.active_tab != EditorTab::Animation {
            return None;
        }
        match self.selected_scene_item {
            Some(SceneSelection::Model(group_id)) => Some(group_id),
            Some(SceneSelection::Part(object_id) | SceneSelection::Object(object_id)) => world
                .get_object(object_id)
                .and_then(RenderObject::model_group),
            Some(SceneSelection::Light(_)) => None,
            None => None,
        }
    }

    pub fn selected_object_ids(&self, world: &World) -> Vec<ObjectId> {
        if !self.multi_selection.is_empty() {
            return self.multi_selection.clone();
        }

        match self.selected_scene_item {
            Some(SceneSelection::Part(id) | SceneSelection::Object(id)) => vec![id],
            Some(SceneSelection::Model(group_id)) => world
                .objects()
                .iter()
                .enumerate()
                .filter_map(|(index, object)| {
                    let mut current = object.parent_node().or_else(|| object.model_group());
                    let mut visited = 0;
                    while let Some(id) = current {
                        if id == group_id {
                            return world.object_id_at(index);
                        }
                        current = world.model_group_parent(id);
                        visited += 1;
                        if visited > world.model_group_ids().len() {
                            break;
                        }
                    }
                    None
                })
                .collect(),
            Some(SceneSelection::Light(_)) | None => Vec::new(),
        }
    }

    pub fn update_profile_capture(&mut self, timings: RenderTimings, cpu_frame_ms: f32, fps: f32) {
        let finished = self
            .profile_capture
            .as_mut()
            .is_some_and(|capture| capture.tick(timings, cpu_frame_ms, fps));
        if finished && let Some(capture) = self.profile_capture.take() {
            self.profile_status = Some(capture.write_log());
        }
    }

    fn handle_environment_load_result(&mut self, result: Result<Option<PathBuf>, String>) {
        match result {
            Ok(Some(_)) => {
                self.status = Some(Ok("HDR environment loaded".to_owned()));
                if self.scene_environment_load_pending || self.scene_environment_request.is_some() {
                    self.scene_environment_load_pending = false;
                } else {
                    self.mark_scene_dirty();
                }
            }
            Ok(None) => {
                self.scene_environment_load_pending = false;
            }
            Err(error) => {
                self.scene_environment_load_pending = false;
                self.status = Some(Err(error));
            }
        }
    }

    pub(crate) fn environment_load_started(&mut self, result: Result<(), String>) {
        match result {
            Ok(()) if self.scene_environment_load_pending => {}
            Ok(()) => self.status = Some(Ok("Loading HDR environment...".to_owned())),
            Err(error) => {
                self.scene_environment_load_pending = false;
                self.status = Some(Err(error));
            }
        }
    }

    pub fn take_asset_request(
        &mut self,
    ) -> Option<(
        IoJobId,
        PathBuf,
        Result<CpuPreparedAsset, String>,
        std::time::Duration,
    )> {
        self.asset_request.take()
    }

    pub fn set_asset_status(&mut self, status: Result<String, String>) {
        self.asset_status = Some(status);
    }

    pub fn take_scene_save_request(&mut self) -> Option<PathBuf> {
        self.scene_save_request.take()
    }

    pub fn take_scene_load_request(
        &mut self,
    ) -> Option<(
        IoJobId,
        PathBuf,
        Result<CpuPreparedScene, String>,
        std::time::Duration,
    )> {
        self.scene_load_request.take()
    }

    pub fn set_scene_status(&mut self, status: Result<String, String>) {
        self.scene_status = Some(status);
    }

    pub fn scene_save_finished(&mut self, path: PathBuf, result: Result<String, String>) {
        if result.is_ok() {
            self.scene_path = path.display().to_string();
            self.scene_dirty = false;
        }
        self.scene_status = Some(result);
    }

    pub fn mark_scene_dirty(&mut self) {
        self.scene_dirty = true;
    }

    pub fn clear_editor_selection(&mut self) {
        self.selected_scene_item = None;
        self.multi_selection.clear();
        self.marquee_selection = None;
        self.multi_drag = None;
        self.gizmo_drag = None;
        self.history.active_transform_selection = None;
        self.history.active_local_light = None;
    }

    fn raycast_entity_name(world: &World, entity: RaycastEntity) -> String {
        match entity {
            RaycastEntity::Object(id) => world
                .get_object(id)
                .map(|object| object.name.clone())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| format!("Object {}", id.0)),
            RaycastEntity::ModelGroup(id) => world
                .model_group(id)
                .map(|group| group.name.clone())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| format!("Node {}", id.0)),
        }
    }

    pub fn record_world_events(&mut self, world: &World, events: Vec<WorldEvent>) {
        let now = Instant::now();
        for event in events {
            let message = match event {
                WorldEvent::TriggerEntered { trigger, other } => Some(format!(
                    "TRIGGER ENTER: {} <- {}",
                    Self::raycast_entity_name(world, trigger),
                    Self::raycast_entity_name(world, other),
                )),
                WorldEvent::TriggerExited { trigger, other } => Some(format!(
                    "TRIGGER EXIT: {} <- {}",
                    Self::raycast_entity_name(world, trigger),
                    Self::raycast_entity_name(world, other),
                )),
                WorldEvent::TriggerStayed { trigger, other } => {
                    let should_log = self
                        .trigger_stay_log_last
                        .is_none_or(|last| now.duration_since(last).as_millis() >= 500);
                    if should_log {
                        self.trigger_stay_log_last = Some(now);
                        Some(format!(
                            "TRIGGER STAY: {} <- {}",
                            Self::raycast_entity_name(world, trigger),
                            Self::raycast_entity_name(world, other),
                        ))
                    } else {
                        None
                    }
                }
                _ => None,
            };
            if let Some(message) = message {
                insert_trigger_event_log(&mut self.trigger_event_log, message);
            }
        }
    }

    pub fn clear_trigger_event_log(&mut self) {
        self.trigger_event_log.clear();
        self.trigger_stay_log_last = None;
    }

    pub fn scene_loaded(&mut self, path: PathBuf, environment: Option<SceneEnvironment>) {
        self.scene_path = path.display().to_string();
        self.scene_dirty = false;
        self.selected_scene_item = None;
        self.multi_selection.clear();
        self.marquee_selection = None;
        self.multi_drag = None;
        self.history.clear();
        self.scene_environment_load_pending = false;
        self.scene_environment_request =
            environment.map(|environment| environment.path.map(PathBuf::from));
        if let Some(path) = self.scene_environment_request.as_ref() {
            self.environment_path = path
                .as_ref()
                .map(|path| path.display().to_string())
                .unwrap_or_default();
        }
    }

    pub fn record_undo_snapshot(&mut self, world: World, state: RendererStateSnapshot) {
        self.history.record_snapshot(
            world,
            self.selected_scene_item,
            RenderSnapshot::capture(&state),
        );
    }

    pub(crate) fn scene_command_applied(
        &mut self,
        previous_world: World,
        state: RendererStateSnapshot,
        selection: Option<SceneSelection>,
    ) {
        self.record_undo_snapshot(previous_world, state);
        self.selected_scene_item = selection;
        if selection.is_none() {
            self.multi_selection.clear();
        }
        self.gizmo_drag = None;
        self.mark_scene_dirty();
    }

    pub(crate) fn scene_edit_applied(
        &mut self,
        previous_world: World,
        state: RendererStateSnapshot,
    ) {
        if self.gizmo_drag.is_none() && self.multi_drag.is_none() {
            self.record_undo_snapshot(previous_world, state);
        }
        self.mark_scene_dirty();
    }

    pub(crate) fn scene_transform_applied(&mut self) {
        self.mark_scene_dirty();
    }

    #[allow(clippy::too_many_arguments)]
    pub fn prepare_frame(
        &mut self,
        engine: &mut Engine,
        window: &Window,
        camera_cursor_captured: bool,
        frame_time: f32,
        fps: f32,
        cpu_frame_time: f32,
        timings: RenderTimings,
        environment_load_result: Option<Result<Option<PathBuf>, String>>,
        renderer_state: &RendererStateSnapshot,
        renderer_view: &RendererEditorSnapshot<'_>,
    ) -> Vec<EditorCommand> {
        self.update_profile_capture(timings, cpu_frame_time, fps);
        if let Some(result) = environment_load_result {
            self.handle_environment_load_result(result);
        }
        let mut editor_commands = Vec::new();
        let scene_commands = Vec::new();
        let mut environment_load_queued = false;
        if !renderer_view.environment_is_loading
            && let Some(path) = self.scene_environment_request.take()
        {
            self.scene_environment_load_pending = true;
            environment_load_queued = true;
            editor_commands.push(EditorCommand::LoadEnvironment(path));
        }

        let initial_render_state = RenderSnapshot::capture(renderer_state);
        let render_state = initial_render_state.clone();
        let settings = render_state.settings;
        let material_count = render_state.materials.len();
        self.selected_material = self.selected_material.min(material_count.saturating_sub(1));
        let selected_params = render_state
            .materials
            .get(self.selected_material)
            .copied()
            .unwrap_or_default();
        let settings_before = settings;
        let selected_params_before = selected_params;
        let mut requests = FrameRequests::default();
        let pending = PendingSceneChanges::default();
        self.poll_background_results(engine, &mut requests);
        let camera = *engine.camera();
        let world = engine.world();
        let selection_is_valid = self
            .selected_scene_item
            .is_some_and(|selected| selection_is_valid(world, selected));
        let selected_scene_item = if selection_is_valid {
            self.selected_scene_item
        } else {
            None
        };
        let local_lights_before = world.local_lights().to_vec();
        let local_lights_after = local_lights_before.clone();
        let input = self.platform.take_egui_input(window);
        let mut ui_frame = FrameUiContext {
            camera,
            world,
            engine: &*engine,
            camera_cursor_captured,
            frame_time,
            fps,
            cpu_frame_time,
            timings,
            renderer_view,
            environment_load_queued,
            settings,
            settings_before,
            selected_params,
            selected_params_before,
            material_count,
            render_state,
            initial_render_state,
            editor_commands,
            scene_commands,
            requests,
            pending,
            selected_scene_item,
            local_lights_before,
            local_lights_after,
            scene_modified: false,
        };
        let output = self.draw_editor_ui(input, &mut ui_frame);
        self.apply_pending_scene_changes(&mut ui_frame);
        if ui_frame.scene_modified {
            self.mark_scene_dirty();
        }
        self.selected_scene_item = ui_frame.selected_scene_item;
        self.finish_editor_frame(window, output, ui_frame)
    }

    fn open_file_dialog(
        window: &Window,
        filter: &str,
        extensions: &[&str],
        thread_name: &str,
    ) -> std::io::Result<mpsc::Receiver<Option<PathBuf>>> {
        let (sender, receiver) = mpsc::channel();
        let dialog = rfd::FileDialog::new()
            .add_filter(filter, extensions)
            .set_parent(window);
        std::thread::Builder::new()
            .name(format!("{thread_name}-file-dialog"))
            .spawn(move || {
                let _ = sender.send(dialog.pick_file());
            })?;
        Ok(receiver)
    }

    fn save_file_dialog(window: &Window) -> std::io::Result<mpsc::Receiver<Option<PathBuf>>> {
        let (sender, receiver) = mpsc::channel();
        let dialog = rfd::FileDialog::new()
            .add_filter("BoneSmashing scenes", &["bse-scene", "json"])
            .set_file_name("scene.bse-scene")
            .set_parent(window);
        std::thread::Builder::new()
            .name("scene-save-file-dialog".to_owned())
            .spawn(move || {
                let _ = sender.send(dialog.save_file());
            })?;
        Ok(receiver)
    }

    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
    ) -> Vec<wgpu::CommandBuffer> {
        if !self.visible {
            self.prepared = None;
            return Vec::new();
        }
        let Some(prepared) = self.prepared.take() else {
            return Vec::new();
        };
        for (id, delta) in &prepared.textures_delta.set {
            self.renderer.update_texture(device, queue, *id, delta);
        }
        let user_commands = self.renderer.update_buffers(
            device,
            queue,
            encoder,
            &prepared.paint_jobs,
            &prepared.screen,
        );
        {
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("debug UI overlay"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            self.renderer.render(
                &mut pass.forget_lifetime(),
                &prepared.paint_jobs,
                &prepared.screen,
            );
        }
        for id in &prepared.textures_delta.free {
            self.renderer.free_texture(id);
        }
        user_commands
    }
}

#[cfg(test)]
mod tests;
