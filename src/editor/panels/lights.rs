use crate::scene::{
    LocalLight, LocalLightKind, MAX_LOCAL_LIGHTS, MAX_LOCAL_SHADOW_SPOTLIGHTS, World,
};
use glam::Vec3;

use super::super::SceneSelection;

pub(in crate::editor) fn draw_lights_panel(
    scene_status: &mut Option<Result<String, String>>,
    ui: &mut egui::Ui,
    world: &World,
    lights: &mut [LocalLight],
    mut selected_scene_item: Option<SceneSelection>,
    add_local_light: &mut Option<LocalLightKind>,
    delete_selection: &mut bool,
) -> Option<SceneSelection> {
    ui.heading("Light sources");
    if let Some(Err(message)) = scene_status.as_ref() {
        ui.colored_label(egui::Color32::LIGHT_RED, message);
    }
    ui.label(format!("{}/{} in scene", lights.len(), MAX_LOCAL_LIGHTS));
    ui.horizontal(|ui| {
        if ui
            .add_enabled(
                lights.len() < MAX_LOCAL_LIGHTS,
                egui::Button::new("Add point"),
            )
            .clicked()
        {
            *add_local_light = Some(LocalLightKind::Point);
        }
        if ui
            .add_enabled(
                lights.len() < MAX_LOCAL_LIGHTS,
                egui::Button::new("Add spot"),
            )
            .clicked()
        {
            *add_local_light = Some(LocalLightKind::Spot);
        }
    });
    ui.small("Select a light here or in the Scene hierarchy. Move it with the viewport gizmo.");
    ui.separator();
    if lights.is_empty() {
        ui.weak("No lights yet. Add a point light or a spotlight.");
    }
    for (index, light) in lights.iter_mut().enumerate() {
        let name = light.name.clone();
        let kind = light.kind;
        ui.horizontal(|ui| {
            let kind = match kind {
                LocalLightKind::Point => "Point",
                LocalLightKind::Spot => "Spot",
            };
            if ui
                .selectable_label(
                    selected_scene_item == Some(SceneSelection::Light(index)),
                    format!("{kind}: {name}"),
                )
                .clicked()
            {
                selected_scene_item = Some(SceneSelection::Light(index));
            }
            ui.checkbox(&mut light.enabled, "Enabled");
        });
    }

    if let Some(SceneSelection::Light(index)) = selected_scene_item {
        if index < lights.len() {
            ui.separator();
            let other_shadow_caster_count = lights
                .iter()
                .enumerate()
                .filter(|(light_index, light)| *light_index != index && light.casts_shadows)
                .count();
            let parent_before = world.local_light_parent(index);
            let mut selected_parent = parent_before;
            let parent_options: Vec<_> = world
                .model_group_ids()
                .iter()
                .filter_map(|&id| {
                    world.model_group(id).map(|group| {
                        let kind = if group.source_path.is_some() {
                            "Model"
                        } else if world.gltf_node_index(id).is_some() {
                            "glTF node"
                        } else {
                            "Empty node"
                        };
                        (id, format!("{kind}: {}", group.name))
                    })
                })
                .collect();
            let parent_label = parent_before
                .and_then(|id| {
                    parent_options
                        .iter()
                        .find(|(candidate, _)| *candidate == id)
                        .map(|(_, label)| label.as_str())
                })
                .unwrap_or("World (unparented)");
            ui.label("Attach to");
            egui::ComboBox::from_id_salt(("light-parent", index))
                .selected_text(parent_label)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut selected_parent, None, "World (unparented)");
                    for (id, label) in &parent_options {
                        ui.selectable_value(&mut selected_parent, Some(*id), label);
                    }
                });
            if selected_parent != parent_before {
                match world.local_light_with_parent(&lights[index], selected_parent) {
                    Ok(light) => lights[index] = light,
                    Err(error) => {
                        selected_parent = parent_before;
                        *scene_status = Some(Err(error));
                    }
                }
            }

            let mut aim_at_origin = false;
            {
                let light = &mut lights[index];
                ui.horizontal(|ui| {
                    ui.checkbox(&mut light.enabled, "Enabled");
                    if ui.button("Delete").clicked() {
                        *delete_selection = true;
                    }
                });
                ui.label("Name");
                ui.text_edit_singleline(&mut light.name);
                egui::ComboBox::from_id_salt(("light-kind", index))
                    .selected_text(match light.kind {
                        LocalLightKind::Point => "Point light",
                        LocalLightKind::Spot => "Spotlight",
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut light.kind, LocalLightKind::Point, "Point light");
                        ui.selectable_value(&mut light.kind, LocalLightKind::Spot, "Spotlight");
                    });
                if light.kind != LocalLightKind::Spot && light.casts_shadows {
                    light.casts_shadows = false;
                }
                if light.kind == LocalLightKind::Spot {
                    let mut casts_shadows = light.casts_shadows;
                    if ui.checkbox(&mut casts_shadows, "Cast shadows").changed() {
                        if casts_shadows && other_shadow_caster_count >= MAX_LOCAL_SHADOW_SPOTLIGHTS
                        {
                            *scene_status = Some(Err(format!(
                                "A scene can have at most {MAX_LOCAL_SHADOW_SPOTLIGHTS} shadow-casting spotlights"
                            )));
                        } else {
                            light.casts_shadows = casts_shadows;
                        }
                    }
                    if other_shadow_caster_count >= MAX_LOCAL_SHADOW_SPOTLIGHTS
                        && !light.casts_shadows
                    {
                        ui.weak(format!(
                                "A maximum of {MAX_LOCAL_SHADOW_SPOTLIGHTS} spotlights can cast shadows."
                            ));
                    }
                }
                let position_label = if selected_parent.is_some() {
                    "Local position"
                } else {
                    "World position"
                };
                super::super::edit_vec3_fields(ui, position_label, &mut light.position);
                ui.horizontal(|ui| {
                    ui.label("Color");
                    ui.color_edit_button_rgb(&mut light.color);
                });
                ui.add(egui::Slider::new(&mut light.intensity, 0.0..=1000.0).text("Intensity"));
                ui.add(egui::Slider::new(&mut light.range, 0.1..=1000.0).text("Range"));
                if light.kind == LocalLightKind::Spot {
                    super::super::edit_vec3_fields(ui, "Direction", &mut light.direction);
                    let direction = Vec3::from_array(light.direction);
                    if !direction.is_finite() || direction.length_squared() <= f32::EPSILON {
                        light.direction = [0.0, -1.0, 0.0];
                        ui.colored_label(
                            egui::Color32::LIGHT_RED,
                            "Zero direction reset downward.",
                        );
                    }
                    if ui.button("Aim at scene origin").clicked() {
                        aim_at_origin = true;
                    }
                    let outer_angle = light.outer_cone_degrees;
                    ui.add(
                        egui::Slider::new(&mut light.inner_cone_degrees, 0.0..=outer_angle)
                            .text("Inner cone"),
                    );
                    let inner_angle = light.inner_cone_degrees;
                    ui.add(
                        egui::Slider::new(&mut light.outer_cone_degrees, inner_angle..=89.0)
                            .text("Outer cone"),
                    );
                }
                if !light.is_valid() {
                    ui.colored_label(
                        egui::Color32::LIGHT_RED,
                        "Invalid light settings. Check the name and direction.",
                    );
                }
            }
            if aim_at_origin {
                match world.aim_light_at(&mut lights[index], Vec3::ZERO) {
                    Ok(()) => {}
                    Err(error) => *scene_status = Some(Err(error)),
                }
            }
            ui.small(
                "Move gizmo: position | Rotate gizmo: spotlight direction | Scale gizmo: range",
            );
        }
    } else {
        ui.weak("Choose a light from the list or Scene hierarchy to edit it.");
    }
    selected_scene_item
}
