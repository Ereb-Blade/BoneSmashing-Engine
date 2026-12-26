use crate::editor::{SceneCommand, SceneEdit, SceneSelection};
use crate::scene::{ModelGroupId, ObjectId, RenderObject, World};
use std::collections::HashSet;

pub(super) enum SceneCommandOutcome {
    Applied(Option<SceneSelection>),
    AppliedPreservingSelection,
    AppliedPreservingSelectionWithoutUndo,
    AppliedRuntimeOnly,
    AppliedWithoutUndo,
    NoChange,
}

fn model_group_is_in_subtree(world: &World, root: ModelGroupId, group_id: ModelGroupId) -> bool {
    let mut current = Some(group_id);
    let mut remaining = world.model_group_ids().len();
    while let Some(id) = current {
        if id == root {
            return true;
        }
        if remaining == 0 {
            return false;
        }
        current = world.model_group_parent(id);
        remaining -= 1;
    }
    false
}

fn object_is_in_model_group_subtree(
    world: &World,
    object: &RenderObject,
    root: ModelGroupId,
) -> bool {
    object
        .model_group()
        .is_some_and(|group_id| model_group_is_in_subtree(world, root, group_id))
        || object
            .parent_node()
            .is_some_and(|group_id| model_group_is_in_subtree(world, root, group_id))
}

fn model_group_subtree_object_ids(world: &World, root: ModelGroupId) -> Vec<ObjectId> {
    world
        .objects()
        .iter()
        .enumerate()
        .filter(|(_, object)| object_is_in_model_group_subtree(world, object, root))
        .filter_map(|(index, _)| world.object_id_at(index))
        .collect()
}

fn delete_scene_items(
    world: &mut World,
    selections: &[SceneSelection],
    promote_complete_model_selections: bool,
) -> bool {
    let mut selected_objects = Vec::new();
    let mut model_groups = Vec::new();
    let mut local_lights = Vec::new();
    for selection in selections {
        match selection {
            SceneSelection::Model(id) => {
                if world.model_group(*id).is_none() {
                    return false;
                }
                model_groups.push(*id);
            }
            SceneSelection::Part(id) | SceneSelection::Object(id) => {
                if world.get_object(*id).is_none() {
                    return false;
                }
                selected_objects.push(*id);
            }
            SceneSelection::Light(index) => {
                if world.local_lights().get(*index).is_none() {
                    return false;
                }
                local_lights.push(*index);
            }
        }
    }

    let selected_object_set: HashSet<_> = selected_objects.iter().copied().collect();
    if promote_complete_model_selections {
        for &object_id in &selected_objects {
            let Some(model_group) = world
                .get_object(object_id)
                .and_then(RenderObject::model_group)
            else {
                continue;
            };
            if model_groups.contains(&model_group) {
                continue;
            }
            let group_objects = model_group_subtree_object_ids(world, model_group);
            if !group_objects.is_empty()
                && group_objects
                    .iter()
                    .all(|id| selected_object_set.contains(id))
            {
                model_groups.push(model_group);
            }
        }
    }
    model_groups.sort_unstable_by_key(|id| id.0);
    model_groups.dedup();
    let model_groups: Vec<_> = model_groups
        .iter()
        .copied()
        .filter(|&group_id| {
            !model_groups.iter().copied().any(|candidate| {
                candidate != group_id && model_group_is_in_subtree(world, candidate, group_id)
            })
        })
        .collect();
    local_lights.sort_unstable();
    local_lights.dedup();
    let selected_objects: Vec<_> = selected_objects
        .into_iter()
        .filter(|&object_id| {
            world.get_object(object_id).is_some_and(|object| {
                !model_groups
                    .iter()
                    .any(|&group_id| object_is_in_model_group_subtree(world, object, group_id))
            })
        })
        .collect();

    let mut deleted = false;
    for index in local_lights.into_iter().rev() {
        deleted |= world.remove_local_light(index).is_some();
    }
    for group_id in model_groups {
        deleted |= world.remove_model_group(group_id).is_some();
    }
    for object_id in selected_objects {
        deleted |= world.remove_object(object_id).is_some();
    }
    deleted
}

pub(super) fn apply_scene_command(
    world: &mut World,
    command: SceneCommand,
) -> Result<SceneCommandOutcome, String> {
    match command {
        SceneCommand::AddObject(object) => Ok(SceneCommandOutcome::Applied(Some(
            SceneSelection::Object(world.add_object(object)),
        ))),
        SceneCommand::AddEmptyNode { name, transform } => Ok(SceneCommandOutcome::Applied(Some(
            SceneSelection::Model(world.add_empty_node(&name, transform)),
        ))),
        SceneCommand::SetLocalLights(lights) => {
            world.set_local_lights(lights);
            Ok(SceneCommandOutcome::AppliedWithoutUndo)
        }
        SceneCommand::Edit(edits) => {
            if edits
                .iter()
                .any(|edit| matches!(edit, SceneEdit::ReparentModelGroup(..)))
            {
                let mut candidate = world.clone();
                let mut changed = false;
                for edit in edits {
                    changed |= edit.apply(&mut candidate)?;
                }
                if changed {
                    *world = candidate;
                    Ok(SceneCommandOutcome::AppliedPreservingSelection)
                } else {
                    Ok(SceneCommandOutcome::NoChange)
                }
            } else {
                for edit in &edits {
                    edit.validate(world)?;
                }
                let mut changed = false;
                for edit in edits {
                    changed |= edit.apply_after_validation(world)?;
                }
                if changed {
                    Ok(SceneCommandOutcome::AppliedPreservingSelection)
                } else {
                    Ok(SceneCommandOutcome::NoChange)
                }
            }
        }
        SceneCommand::SetTransform(selection, transform) => {
            if SceneEdit::SetTransform(selection, transform).apply(world)? {
                Ok(SceneCommandOutcome::AppliedPreservingSelectionWithoutUndo)
            } else {
                Ok(SceneCommandOutcome::NoChange)
            }
        }
        SceneCommand::SetAnimationTime(group_id, time) => {
            let playback = world
                .model_group_mut(group_id)
                .ok_or("Model group no longer exists")?
                .animation
                .as_mut()
                .ok_or("Model group has no animation playback")?;
            if playback.time == time {
                Ok(SceneCommandOutcome::NoChange)
            } else {
                playback.time = time;
                Ok(SceneCommandOutcome::AppliedRuntimeOnly)
            }
        }
        SceneCommand::RestoreWorld(snapshot) => {
            *world = *snapshot;
            Ok(SceneCommandOutcome::AppliedWithoutUndo)
        }
        SceneCommand::DuplicateSceneItem(selection) => {
            let duplicate = match selection {
                SceneSelection::Model(id) => {
                    world.duplicate_model_group(id).map(SceneSelection::Model)
                }
                SceneSelection::Part(id) => world.duplicate_object(id).map(SceneSelection::Part),
                SceneSelection::Object(id) => {
                    world.duplicate_object(id).map(SceneSelection::Object)
                }
                SceneSelection::Light(index) => world
                    .duplicate_local_light(index)
                    .map(SceneSelection::Light),
            };
            Ok(
                duplicate.map_or(SceneCommandOutcome::NoChange, |selection| {
                    SceneCommandOutcome::Applied(Some(selection))
                }),
            )
        }
        SceneCommand::DeleteSceneItem(selection) => {
            let deleted = delete_scene_items(world, &[selection], false);
            Ok(if deleted {
                SceneCommandOutcome::Applied(None)
            } else {
                SceneCommandOutcome::NoChange
            })
        }
        SceneCommand::DeleteSceneItems(selections) => {
            let deleted = delete_scene_items(world, &selections, true);
            Ok(if deleted {
                SceneCommandOutcome::Applied(None)
            } else {
                SceneCommandOutcome::NoChange
            })
        }
    }
}
