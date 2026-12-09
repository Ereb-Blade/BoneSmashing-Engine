use crate::math::Transform;
use crate::scene::{ModelGroupId, ObjectComponent, ObjectId, World};
use std::{collections::HashMap, path::Path};

use super::super::{
    ComponentTarget, SceneSelection, edit_transform, show_local_light_tree, show_model_group_tree,
};

pub(in crate::editor) struct ScenePanelContext<'a> {
    pub(in crate::editor) ui: &'a mut egui::Ui,
    pub(in crate::editor) world: &'a World,
    pub(in crate::editor) scene_path: &'a str,
    pub(in crate::editor) scene_dirty: bool,
    pub(in crate::editor) scene_loading: bool,
    pub(in crate::editor) scene_load_dialog: bool,
    pub(in crate::editor) scene_save_dialog: bool,
    pub(in crate::editor) scene_status: &'a Option<Result<String, String>>,
    pub(in crate::editor) asset_path: &'a str,
    pub(in crate::editor) asset_dialog: bool,
    pub(in crate::editor) asset_import: bool,
    pub(in crate::editor) asset_status: &'a Option<Result<String, String>>,
    pub(in crate::editor) stored_selection: &'a mut Option<SceneSelection>,
    pub(in crate::editor) selected_scene_item: &'a mut Option<SceneSelection>,
    pub(in crate::editor) multi_selection: &'a [ObjectId],
    pub(in crate::editor) morph_filter: &'a mut String,
    pub(in crate::editor) parent_change: &'a mut Option<(ModelGroupId, Option<ModelGroupId>)>,
    pub(in crate::editor) name_change: &'a mut Option<(SceneSelection, String)>,
    pub(in crate::editor) transform_change: &'a mut Option<(SceneSelection, Transform)>,
    pub(in crate::editor) component_change: &'a mut Option<(ComponentTarget, Vec<ObjectComponent>)>,
}

fn edit_components(
    ui: &mut egui::Ui,
    components: &mut Vec<ObjectComponent>,
    default_target: [f32; 3],
) -> bool {
    let mut changed = false;
    let capsule_profiles = components
        .iter()
        .filter_map(|component| match component {
            ObjectComponent::CapsuleCollider {
                center,
                radius,
                half_height,
            } => Some((*center, *radius, *half_height)),
            _ => None,
        })
        .collect::<Vec<_>>();
    let has_body = components
        .iter()
        .any(|component| matches!(component, ObjectComponent::PhysicsBody { .. }));
    let has_kinematic_motion = components.iter().any(|component| {
        matches!(
            component,
            ObjectComponent::Move { .. } | ObjectComponent::MoveTo { .. }
        )
    });
    let can_add_body = !has_body
        && !has_kinematic_motion
        && (capsule_profiles.is_empty()
            || (capsule_profiles.len() == 1
                && (capsule_profiles[0].0[0]).abs() <= 1e-4
                && (capsule_profiles[0].0[1]).abs() <= 1e-4
                && (capsule_profiles[0].0[2]).abs() <= 1e-4));
    ui.menu_button("+ Add component", |ui| {
        if ui.button("Spin").clicked() {
            components.push(ObjectComponent::Spin {
                axis: [0.0, 1.0, 0.0],
                degrees_per_second: 60.0,
            });
            changed = true;
            ui.close();
        }
        if ui.button("Move to").clicked() {
            components.push(ObjectComponent::MoveTo {
                target_position: default_target,
                speed: 1.0,
            });
            changed = true;
            ui.close();
        }
        if ui.button("Box collider").clicked() {
            components.push(ObjectComponent::BoxCollider {
                center: [0.0; 3],
                half_extents: [0.5; 3],
            });
            changed = true;
            ui.close();
        }
        if ui.button("Sphere collider").clicked() {
            components.push(ObjectComponent::SphereCollider {
                center: [0.0; 3],
                radius: 0.5,
            });
            changed = true;
            ui.close();
        }
        if ui.button("Capsule collider").clicked() {
            components.push(ObjectComponent::CapsuleCollider {
                center: [0.0; 3],
                radius: 0.25,
                half_height: 0.5,
            });
            changed = true;
            ui.close();
        }
        let body_button = ui
            .add_enabled(can_add_body, egui::Button::new("Physics body"))
            .on_hover_text("Requires one upright capsule on a root entity with unit scale");
        if body_button.clicked() {
            if capsule_profiles.is_empty() {
                components.push(ObjectComponent::CapsuleCollider {
                    center: [0.0; 3],
                    radius: 0.35,
                    half_height: 0.15,
                });
            }
            components.push(ObjectComponent::PhysicsBody {
                velocity: [0.0; 3],
                gravity: 9.81,
                grounded: false,
            });
            changed = true;
            ui.close();
        }
    });

    let mut remove_index = None;
    for (index, component) in components.iter_mut().enumerate() {
        ui.push_id(index, |ui| {
            ui.horizontal(|ui| {
                let name = match component {
                    ObjectComponent::Spin { .. } => "Spin",
                    ObjectComponent::Move { .. } => "Move (legacy)",
                    ObjectComponent::MoveTo { .. } => "Move to",
                    ObjectComponent::BoxCollider { .. } => "Box collider",
                    ObjectComponent::SphereCollider { .. } => "Sphere collider",
                    ObjectComponent::CapsuleCollider { .. } => "Capsule collider",
                    ObjectComponent::PhysicsBody { .. } => "Physics body",
                };
                ui.strong(name);
                if ui.small_button("Remove").clicked() {
                    remove_index = Some(index);
                }
            });
            match component {
                ObjectComponent::Spin {
                    axis,
                    degrees_per_second,
                } => {
                    ui.horizontal(|ui| {
                        ui.label("Axis");
                        for value in axis {
                            changed |= ui
                                .add(egui::DragValue::new(value).speed(0.1).range(-1.0..=1.0))
                                .changed();
                        }
                    });
                    changed |= ui
                        .add(
                            egui::DragValue::new(degrees_per_second)
                                .speed(1.0)
                                .range(-3600.0..=3600.0)
                                .suffix(" deg/s"),
                        )
                        .changed();
                }
                ObjectComponent::Move { velocity } => {
                    ui.horizontal(|ui| {
                        ui.label("Legacy velocity");
                        for value in velocity {
                            changed |= ui
                                .add(
                                    egui::DragValue::new(value)
                                        .speed(0.1)
                                        .range(-10_000.0..=10_000.0),
                                )
                                .changed();
                        }
                    });
                }
                ObjectComponent::MoveTo {
                    target_position,
                    speed,
                } => {
                    ui.horizontal(|ui| {
                        ui.label("Target");
                        for value in target_position {
                            changed |= ui
                                .add(
                                    egui::DragValue::new(value)
                                        .speed(0.1)
                                        .range(-100_000.0..=100_000.0),
                                )
                                .changed();
                        }
                    });
                    changed |= ui
                        .add(
                            egui::DragValue::new(speed)
                                .speed(0.1)
                                .range(0.0..=10_000.0)
                                .suffix(" units/s"),
                        )
                        .changed();
                }
                ObjectComponent::BoxCollider {
                    center,
                    half_extents,
                } => {
                    ui.horizontal(|ui| {
                        ui.label("Local center");
                        for value in center {
                            changed |= ui
                                .add(
                                    egui::DragValue::new(value)
                                        .speed(0.1)
                                        .range(-100_000.0..=100_000.0),
                                )
                                .changed();
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Local half extents");
                        for value in half_extents {
                            changed |= ui
                                .add(
                                    egui::DragValue::new(value)
                                        .speed(0.1)
                                        .range(0.001..=100_000.0),
                                )
                                .changed();
                        }
                    });
                }
                ObjectComponent::SphereCollider { center, radius } => {
                    ui.horizontal(|ui| {
                        ui.label("Local center");
                        for value in center {
                            changed |= ui
                                .add(
                                    egui::DragValue::new(value)
                                        .speed(0.1)
                                        .range(-100_000.0..=100_000.0),
                                )
                                .changed();
                        }
                    });
                    changed |= ui
                        .add(
                            egui::DragValue::new(radius)
                                .speed(0.1)
                                .range(0.001..=100_000.0)
                                .suffix(" radius"),
                        )
                        .changed();
                }
                ObjectComponent::CapsuleCollider {
                    center,
                    radius,
                    half_height,
                } => {
                    ui.horizontal(|ui| {
                        ui.label("Local center");
                        for value in center {
                            changed |= ui
                                .add(
                                    egui::DragValue::new(value)
                                        .speed(0.1)
                                        .range(-100_000.0..=100_000.0),
                                )
                                .changed();
                        }
                    });
                    changed |= ui
                        .add(
                            egui::DragValue::new(radius)
                                .speed(0.1)
                                .range(0.001..=100_000.0)
                                .suffix(" radius"),
                        )
                        .changed();
                    changed |= ui
                        .add(
                            egui::DragValue::new(half_height)
                                .speed(0.1)
                                .range(0.0..=100_000.0)
                                .suffix(" half height"),
                        )
                        .changed();
                }
                ObjectComponent::PhysicsBody {
                    velocity,
                    gravity,
                    grounded,
                } => {
                    ui.horizontal(|ui| {
                        ui.label("Velocity");
                        for value in velocity {
                            changed |= ui
                                .add(
                                    egui::DragValue::new(value)
                                        .speed(0.1)
                                        .range(-10_000.0..=10_000.0),
                                )
                                .changed();
                        }
                    });
                    changed |= ui
                        .add(
                            egui::DragValue::new(gravity)
                                .speed(0.1)
                                .range(0.0..=10_000.0)
                                .suffix(" gravity"),
                        )
                        .changed();
                    ui.label(if *grounded { "Grounded" } else { "Airborne" });
                }
            }
        });
    }
    if let Some(index) = remove_index {
        components.remove(index);
        changed = true;
    }
    changed
}

#[allow(clippy::collapsible_if)]
pub(in crate::editor) fn draw_scene_panel(panel: ScenePanelContext<'_>) {
    let ui = panel.ui;
    let world = panel.world;
    let scene_path = panel.scene_path;
    let scene_dirty = panel.scene_dirty;
    let scene_loading = panel.scene_loading;
    let scene_load_dialog = panel.scene_load_dialog;
    let scene_save_dialog = panel.scene_save_dialog;
    let scene_status = panel.scene_status;
    let asset_path = panel.asset_path;
    let asset_dialog = panel.asset_dialog;
    let asset_import = panel.asset_import;
    let asset_status = panel.asset_status;
    let mut stored_selection = *panel.stored_selection;
    let mut selected_scene_item = *panel.selected_scene_item;
    let multi_selection = panel.multi_selection;
    let morph_filter = panel.morph_filter;
    let mut parent_change = *panel.parent_change;
    let mut name_change = std::mem::take(panel.name_change);
    let mut transform_change = *panel.transform_change;
    let mut component_change = panel.component_change.clone();

    egui::CollapsingHeader::new("Hierarchy")
        .default_open(true)
        .show(ui, |ui| {
            let scene_name = Path::new(&scene_path)
                .file_name()
                .and_then(|name| name.to_str())
                .filter(|_| !scene_path.is_empty())
                .unwrap_or("Untitled scene");
            ui.horizontal(|ui| {
                ui.add(
                    egui::Label::new(egui::RichText::new(format!("Scene: {scene_name}")).small())
                        .truncate(),
                )
                .on_hover_text(scene_path);
                if scene_dirty {
                    let (rect, response) =
                        ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                    ui.painter()
                        .circle_filled(rect.center(), 3.0, egui::Color32::YELLOW);
                    response.on_hover_text("Unsaved changes — press Ctrl+S to save");
                }
            });
            if scene_loading || scene_load_dialog || scene_save_dialog {
                ui.label("Working with scene...");
            }
            if let Some(status) = &scene_status {
                match status {
                    Ok(message) => {
                        ui.colored_label(egui::Color32::LIGHT_GREEN, message);
                    }
                    Err(message) => {
                        ui.colored_label(egui::Color32::LIGHT_RED, message);
                    }
                }
            }
            if !asset_path.is_empty() {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(format!(
                            "Model: {}",
                            Path::new(&asset_path)
                                .file_name()
                                .and_then(|name| name.to_str())
                                .unwrap_or(asset_path)
                        ))
                        .small(),
                    )
                    .truncate(),
                )
                .on_hover_text(asset_path);
            }
            if asset_dialog {
                ui.label("Waiting for file selection...");
            } else if asset_import {
                ui.label("Reading model data...");
            }
            if let Some(status) = &asset_status {
                match status {
                    Ok(message) => {
                        ui.colored_label(egui::Color32::LIGHT_GREEN, message);
                    }
                    Err(message) => {
                        ui.colored_label(egui::Color32::LIGHT_RED, message);
                    }
                }
            }
            ui.small("Supported formats: .glb, .gltf, .obj");

            if world.objects().is_empty()
                && world.model_groups().is_empty()
                && world.local_lights().is_empty()
            {
                ui.label("The scene is empty");
            } else {
                let row_height = ui.text_style_height(&egui::TextStyle::Button);
                ui.label(egui::RichText::new("HIERARCHY").small().strong());
                egui::ScrollArea::vertical()
                    .id_salt("model-list")
                    .max_height(180.0)
                    .show(ui, |ui| {
                        let mut children = HashMap::new();
                        for &id in world.model_group_ids() {
                            children
                                .entry(world.model_group_parent(id))
                                .or_insert_with(Vec::new)
                                .push(id);
                        }
                        show_model_group_tree(ui, world, &children, None, &mut selected_scene_item);
                        show_local_light_tree(ui, world, None, &mut selected_scene_item);
                    });

                let active_group = match selected_scene_item {
                    Some(SceneSelection::Model(group_id)) => Some(group_id),
                    Some(SceneSelection::Part(object_id)) => world
                        .get_object(object_id)
                        .and_then(|object| object.model_group()),
                    Some(SceneSelection::Light(_)) => None,
                    _ => None,
                };
                if let Some(group_id) = active_group {
                    if let Some(group) = world.model_group(group_id) {
                        ui.label(format!("{} parts", group.name));
                        egui::ScrollArea::vertical()
                            .id_salt("model-part-list")
                            .max_height(120.0)
                            .show_rows(ui, row_height, group.objects.len(), |ui, rows| {
                                for part_index in rows {
                                    let object_id = group.objects[part_index];
                                    let Some(object) = world.get_object(object_id) else {
                                        continue;
                                    };
                                    let label = if object.name.is_empty() {
                                        object
                                            .asset_source()
                                            .map(|source| {
                                                format!("Part {}", source.instance_index + 1)
                                            })
                                            .unwrap_or_else(|| format!("Part {}", part_index + 1))
                                    } else {
                                        object.name.clone()
                                    };
                                    if ui
                                        .selectable_label(
                                            selected_scene_item
                                                == Some(SceneSelection::Part(object_id))
                                                || multi_selection.contains(&object_id),
                                            format!("  {label}"),
                                        )
                                        .clicked()
                                    {
                                        selected_scene_item = Some(SceneSelection::Part(object_id));
                                    }
                                }
                            });
                    }
                }

                ui.add_space(4.0);
                ui.label(egui::RichText::new("SCENE OBJECTS").small().strong());
                egui::ScrollArea::vertical()
                    .id_salt("standalone-object-list")
                    .max_height(140.0)
                    .show_rows(
                        ui,
                        row_height,
                        world.standalone_objects().len(),
                        |ui, rows| {
                            for row in rows {
                                let id = world.standalone_objects()[row];
                                let Some(object) = world.get_object(id) else {
                                    continue;
                                };
                                if ui
                                    .selectable_label(
                                        selected_scene_item == Some(SceneSelection::Object(id))
                                            || multi_selection.contains(&id),
                                        format!(
                                            "{} (mesh {}, material {})",
                                            if object.name.is_empty() {
                                                format!("Object {}", id.0 + 1)
                                            } else {
                                                object.name.clone()
                                            },
                                            object.mesh_id.0,
                                            object.material_id.0
                                        ),
                                    )
                                    .clicked()
                                {
                                    selected_scene_item = Some(SceneSelection::Object(id));
                                }
                            }
                        },
                    );

                ui.add_space(6.0);
                egui::CollapsingHeader::new("Inspector")
                    .default_open(true)
                    .show(ui, |ui| match selected_scene_item {
                        Some(SceneSelection::Model(group_id)) => {
                            let parent_before = world.model_group_parent(group_id);
                            let mut selected_parent = parent_before;
                            let parent_name = selected_parent
                                .and_then(|id| {
                                    world.model_group(id).map(|group| group.name.clone())
                                })
                                .unwrap_or_else(|| "Root".to_owned());
                            ui.label("Parent node");
                            egui::ComboBox::from_id_salt(("model-parent", group_id.0))
                                .selected_text(parent_name)
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(&mut selected_parent, None, "Root");
                                    for &candidate in world.model_group_ids() {
                                        if world
                                            .can_set_model_group_parent(group_id, Some(candidate))
                                        {
                                            let label = world
                                                .model_group(candidate)
                                                .map(|group| group.name.as_str())
                                                .unwrap_or("Model");
                                            ui.selectable_value(
                                                &mut selected_parent,
                                                Some(candidate),
                                                label,
                                            );
                                        }
                                    }
                                });
                            if selected_parent != parent_before {
                                parent_change = Some((group_id, selected_parent));
                            }
                            let is_gltf_node = world.gltf_node_index(group_id).is_some();
                            if let Some(group) = world.model_group(group_id) {
                                ui.label(if group.source_path.is_some() {
                                    "Model"
                                } else if is_gltf_node {
                                    "glTF node"
                                } else {
                                    "Empty node"
                                });
                                let mut name = group.name.clone();
                                if ui.text_edit_singleline(&mut name).changed() {
                                    name_change = Some((SceneSelection::Model(group_id), name));
                                }
                                ui.separator();
                                let mut transform = group.transform;
                                if edit_transform(ui, &mut transform) {
                                    transform_change =
                                        Some((SceneSelection::Model(group_id), transform));
                                }
                                ui.separator();
                                ui.label("Components");
                                let mut components = world
                                    .model_group_components(group_id)
                                    .unwrap_or_default()
                                    .to_vec();
                                if edit_components(
                                    ui,
                                    &mut components,
                                    group.transform.position.to_array(),
                                ) {
                                    component_change =
                                        Some((ComponentTarget::ModelGroup(group_id), components));
                                }
                            }
                        }
                        Some(
                            selection @ (SceneSelection::Part(object_id)
                            | SceneSelection::Object(object_id)),
                        ) => {
                            if let Some(object) = world.get_object(object_id) {
                                ui.label("Object");
                                let mut name = object.name.clone();
                                if ui.text_edit_singleline(&mut name).changed() {
                                    name_change = Some((selection, name));
                                }
                                ui.separator();
                                let mut transform = object.transform;
                                if edit_transform(ui, &mut transform) {
                                    transform_change = Some((selection, transform));
                                }
                                ui.separator();
                                ui.label("Components");
                                let mut components = object.components().to_vec();
                                if edit_components(
                                    ui,
                                    &mut components,
                                    object.transform.position.to_array(),
                                ) {
                                    component_change =
                                        Some((ComponentTarget::Object(object_id), components));
                                }
                            }
                        }
                        Some(SceneSelection::Light(_)) => {
                            ui.weak("Edit this source in the Lights tab.");
                        }
                        None => {
                            ui.weak("Select an object to inspect it.");
                        }
                    });
                if stored_selection != selected_scene_item {
                    morph_filter.clear();
                }
                stored_selection = selected_scene_item;
            }
        });

    *panel.stored_selection = stored_selection;
    *panel.selected_scene_item = selected_scene_item;
    *panel.parent_change = parent_change;
    *panel.name_change = name_change;
    *panel.transform_change = transform_change;
    *panel.component_change = component_change;
}
