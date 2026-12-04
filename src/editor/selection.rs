use std::collections::HashMap;

use glam::Mat4;

use crate::math::Transform;
use crate::scene::{LocalLightKind, ModelGroupId, World};

use super::SceneSelection;

pub(super) fn selected_transform(world: &World, selected: SceneSelection) -> Option<&Transform> {
    match selected {
        SceneSelection::Model(id) => world.model_group(id).map(|group| &group.transform),
        SceneSelection::Part(id) | SceneSelection::Object(id) => {
            world.get_object(id).map(|object| &object.transform)
        }
        SceneSelection::Light(_) => None,
    }
}

pub(super) fn selected_name(world: &World, selected: SceneSelection) -> Option<&str> {
    match selected {
        SceneSelection::Model(id) => world.model_group(id).map(|group| group.name.as_str()),
        SceneSelection::Part(id) | SceneSelection::Object(id) => {
            world.get_object(id).map(|object| object.name.as_str())
        }
        SceneSelection::Light(_) => None,
    }
}

pub(super) fn selection_is_valid(world: &World, selected: SceneSelection) -> bool {
    match selected {
        SceneSelection::Model(id) => world.model_group(id).is_some(),
        SceneSelection::Part(id) | SceneSelection::Object(id) => world.get_object(id).is_some(),
        SceneSelection::Light(index) => index < world.local_lights().len(),
    }
}

pub(super) fn show_local_light_tree(
    ui: &mut egui::Ui,
    world: &World,
    parent: Option<ModelGroupId>,
    selected: &mut Option<SceneSelection>,
) {
    for (index, light) in world.local_lights().iter().enumerate() {
        if world.local_light_parent(index) != parent {
            continue;
        }
        let kind = match light.kind {
            LocalLightKind::Point => "Point",
            LocalLightKind::Spot => "Spot",
        };
        if ui
            .selectable_label(
                *selected == Some(SceneSelection::Light(index)),
                format!("{kind} light · {}", light.name),
            )
            .clicked()
        {
            *selected = Some(SceneSelection::Light(index));
        }
    }
}

pub(super) fn show_model_group_tree(
    ui: &mut egui::Ui,
    world: &World,
    children: &HashMap<Option<ModelGroupId>, Vec<ModelGroupId>>,
    parent: Option<ModelGroupId>,
    selected: &mut Option<SceneSelection>,
) {
    let Some(group_ids) = children.get(&parent) else {
        return;
    };
    for &group_id in group_ids {
        let Some(group) = world.model_group(group_id) else {
            continue;
        };
        let is_selected = match *selected {
            Some(SceneSelection::Model(selected_id)) => selected_id == group_id,
            Some(SceneSelection::Part(object_id) | SceneSelection::Object(object_id)) => {
                world.get_object(object_id).is_some_and(|object| {
                    object.model_group() == Some(group_id) || object.parent_node() == Some(group_id)
                })
            }
            Some(SceneSelection::Light(index)) => world.local_light_parent(index) == Some(group_id),
            None => false,
        };
        let label = if group.source_path.is_some() {
            format!("{} ({} parts)", group.name, group.objects.len())
        } else if world.gltf_node_index(group_id).is_some() {
            format!("{} (glTF node)", group.name)
        } else {
            format!("{} (empty node)", group.name)
        };
        let has_children = children
            .get(&Some(group_id))
            .is_some_and(|group_children| !group_children.is_empty())
            || world
                .local_lights()
                .iter()
                .enumerate()
                .any(|(index, _)| world.local_light_parent(index) == Some(group_id));
        if has_children {
            let id = ui.make_persistent_id(("model-group-tree", group_id.0));
            let (_, header, _) = egui::collapsing_header::CollapsingState::load_with_default_open(
                ui.ctx(),
                id,
                false,
            )
            .show_header(ui, |ui| ui.selectable_label(is_selected, label))
            .body(|ui| {
                show_model_group_tree(ui, world, children, Some(group_id), selected);
                show_local_light_tree(ui, world, Some(group_id), selected);
            });
            if header.inner.clicked() {
                *selected = Some(SceneSelection::Model(group_id));
            }
        } else if ui.selectable_label(is_selected, label).clicked() {
            *selected = Some(SceneSelection::Model(group_id));
        }
    }
}

pub(super) fn selected_parent_world_matrix(
    world: &World,
    selected: Option<SceneSelection>,
) -> Mat4 {
    let parent = match selected {
        Some(SceneSelection::Model(id)) => world.model_group_parent(id),
        Some(SceneSelection::Part(id) | SceneSelection::Object(id)) => world
            .get_object(id)
            .and_then(|object| object.parent_node().or_else(|| object.model_group())),
        Some(SceneSelection::Light(index)) => world.local_light_parent(index),
        None => None,
    };
    parent.map_or(Mat4::IDENTITY, |id| world.model_group_world_matrix(id))
}
