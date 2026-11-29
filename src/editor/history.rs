use crate::scene::{LocalLight, World};

use super::{RenderSnapshot, SceneSelection, selection_is_valid};

#[derive(Clone)]
pub(super) struct SceneSnapshot {
    pub(super) world: World,
    pub(super) selection: Option<SceneSelection>,
    pub(super) render_state: RenderSnapshot,
}

#[derive(Default)]
pub(super) struct UndoHistory {
    pub(super) undo: Vec<SceneSnapshot>,
    pub(super) redo: Vec<SceneSnapshot>,
    pub(super) active_transform_selection: Option<SceneSelection>,
    pub(super) active_local_light: Option<usize>,
}

impl UndoHistory {
    const MAX_STEPS: usize = 32;

    pub(super) fn record(
        &mut self,
        world: &World,
        selection: Option<SceneSelection>,
        render_state: &RenderSnapshot,
    ) {
        self.record_snapshot(world.clone(), selection, render_state.clone());
    }

    pub(super) fn record_gizmo_start(
        &mut self,
        world: &World,
        selection: Option<SceneSelection>,
        render_state: &RenderSnapshot,
    ) {
        self.record(world, selection, render_state);
        if let Some(SceneSelection::Light(index)) = selection {
            self.active_local_light = Some(index);
        }
    }

    pub(super) fn record_snapshot(
        &mut self,
        world: World,
        selection: Option<SceneSelection>,
        render_state: RenderSnapshot,
    ) {
        Self::push_snapshot(
            &mut self.undo,
            SceneSnapshot {
                world,
                selection,
                render_state,
            },
        );
        self.redo.clear();
        self.active_transform_selection = None;
        self.active_local_light = None;
    }

    pub(super) fn record_local_light(
        &mut self,
        world: &World,
        selection: Option<SceneSelection>,
        light_index: usize,
        pointer_down: bool,
        render_state: &RenderSnapshot,
    ) {
        if self.active_local_light != Some(light_index) {
            Self::push_snapshot(
                &mut self.undo,
                SceneSnapshot {
                    world: world.clone(),
                    selection,
                    render_state: render_state.clone(),
                },
            );
            self.redo.clear();
        }
        self.active_local_light = pointer_down.then_some(light_index);
    }

    pub(super) fn record_transform_with_local_lights(
        &mut self,
        world: &World,
        selection: Option<SceneSelection>,
        transform_selection: SceneSelection,
        pointer_down: bool,
        render_state: &RenderSnapshot,
        local_lights: Option<&[LocalLight]>,
    ) {
        if !pointer_down || self.active_transform_selection != Some(transform_selection) {
            Self::push_snapshot(
                &mut self.undo,
                SceneSnapshot {
                    world: Self::snapshot_world(world, local_lights),
                    selection,
                    render_state: render_state.clone(),
                },
            );
            self.redo.clear();
        }
        self.active_transform_selection = pointer_down.then_some(transform_selection);
    }

    pub(super) fn undo_with_local_lights(
        &mut self,
        world: &mut World,
        selection: &mut Option<SceneSelection>,
        render_state: &mut RenderSnapshot,
        local_lights: Option<&[LocalLight]>,
    ) -> bool {
        let Some(snapshot) = self.undo.pop() else {
            return false;
        };
        let id_sequences = world.id_sequences();
        Self::push_snapshot(
            &mut self.redo,
            SceneSnapshot {
                world: Self::snapshot_world(world, local_lights),
                selection: *selection,
                render_state: render_state.clone(),
            },
        );
        *world = snapshot.world;
        world.preserve_id_sequences(id_sequences);
        *selection = snapshot
            .selection
            .filter(|selected| selection_is_valid(world, *selected));
        *render_state = snapshot.render_state;
        self.active_transform_selection = None;
        self.active_local_light = None;
        true
    }

    pub(super) fn redo_with_local_lights(
        &mut self,
        world: &mut World,
        selection: &mut Option<SceneSelection>,
        render_state: &mut RenderSnapshot,
        local_lights: Option<&[LocalLight]>,
    ) -> bool {
        let Some(snapshot) = self.redo.pop() else {
            return false;
        };
        let id_sequences = world.id_sequences();
        Self::push_snapshot(
            &mut self.undo,
            SceneSnapshot {
                world: Self::snapshot_world(world, local_lights),
                selection: *selection,
                render_state: render_state.clone(),
            },
        );
        *world = snapshot.world;
        world.preserve_id_sequences(id_sequences);
        *selection = snapshot
            .selection
            .filter(|selected| selection_is_valid(world, *selected));
        *render_state = snapshot.render_state;
        self.active_transform_selection = None;
        self.active_local_light = None;
        true
    }

    fn snapshot_world(world: &World, local_lights: Option<&[LocalLight]>) -> World {
        let mut snapshot = world.clone();
        if let Some(local_lights) = local_lights {
            snapshot.set_local_lights(local_lights.to_vec());
        }
        snapshot
    }

    pub(super) fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.active_transform_selection = None;
        self.active_local_light = None;
    }

    pub(super) fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub(super) fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    fn push_snapshot(stack: &mut Vec<SceneSnapshot>, snapshot: SceneSnapshot) {
        stack.push(snapshot);
        if stack.len() > Self::MAX_STEPS {
            stack.remove(0);
        }
    }

    #[cfg(test)]
    pub(super) fn record_transform(
        &mut self,
        world: &World,
        selection: Option<SceneSelection>,
        transform_selection: SceneSelection,
        pointer_down: bool,
        render_state: &RenderSnapshot,
    ) {
        self.record_transform_with_local_lights(
            world,
            selection,
            transform_selection,
            pointer_down,
            render_state,
            None,
        );
    }

    #[cfg(test)]
    pub(super) fn undo(
        &mut self,
        world: &mut World,
        selection: &mut Option<SceneSelection>,
        render_state: &mut RenderSnapshot,
    ) -> bool {
        self.undo_with_local_lights(world, selection, render_state, None)
    }

    #[cfg(test)]
    pub(super) fn redo(
        &mut self,
        world: &mut World,
        selection: &mut Option<SceneSelection>,
        render_state: &mut RenderSnapshot,
    ) -> bool {
        self.redo_with_local_lights(world, selection, render_state, None)
    }
}
