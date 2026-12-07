use std::collections::{HashMap, HashSet};
use winit::keyboard::KeyCode;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GameplayAction {
    MoveForward,
    MoveBackward,
    MoveLeft,
    MoveRight,
    Sprint,
    Jump,
    Interact,
    WeaponMode,
    Duck,
    HitReact,
    Shoot,
    Punch,
    Death,
    Wave,
    Yes,
    No,
}

pub struct Input {
    keys: HashSet<KeyCode>,
    action_bindings: HashMap<GameplayAction, Vec<KeyCode>>,
    action_edges: HashSet<GameplayAction>,
    pub mouse_delta: (f64, f64),
    pub cursor_locked: bool,
}

impl Default for Input {
    fn default() -> Self {
        Self::new()
    }
}

impl Input {
    pub fn new() -> Self {
        let mut action_bindings = HashMap::new();
        action_bindings.insert(
            GameplayAction::MoveForward,
            vec![KeyCode::KeyW, KeyCode::ArrowUp],
        );
        action_bindings.insert(
            GameplayAction::MoveBackward,
            vec![KeyCode::KeyS, KeyCode::ArrowDown],
        );
        action_bindings.insert(
            GameplayAction::MoveLeft,
            vec![KeyCode::KeyA, KeyCode::ArrowLeft],
        );
        action_bindings.insert(
            GameplayAction::MoveRight,
            vec![KeyCode::KeyD, KeyCode::ArrowRight],
        );
        action_bindings.insert(
            GameplayAction::Sprint,
            vec![KeyCode::ShiftLeft, KeyCode::ShiftRight],
        );
        action_bindings.insert(GameplayAction::Jump, vec![KeyCode::Space]);
        action_bindings.insert(GameplayAction::Interact, vec![KeyCode::KeyE]);
        action_bindings.insert(GameplayAction::WeaponMode, vec![KeyCode::Digit1]);
        action_bindings.insert(GameplayAction::Duck, vec![KeyCode::KeyQ]);
        action_bindings.insert(GameplayAction::HitReact, vec![KeyCode::KeyH]);
        action_bindings.insert(GameplayAction::Shoot, vec![KeyCode::KeyR]);
        action_bindings.insert(GameplayAction::Punch, vec![KeyCode::KeyF]);
        action_bindings.insert(GameplayAction::Death, vec![KeyCode::KeyK]);
        action_bindings.insert(GameplayAction::Wave, vec![KeyCode::KeyG]);
        action_bindings.insert(GameplayAction::Yes, vec![KeyCode::KeyY]);
        action_bindings.insert(GameplayAction::No, vec![KeyCode::KeyN]);
        Self {
            keys: HashSet::new(),
            action_bindings,
            action_edges: HashSet::new(),
            mouse_delta: (0.0, 0.0),
            cursor_locked: false,
        }
    }

    pub fn process_key(&mut self, keycode: KeyCode, pressed: bool) {
        if pressed {
            if self.keys.insert(keycode) {
                for (&action, bindings) in &self.action_bindings {
                    if bindings.contains(&keycode) {
                        self.action_edges.insert(action);
                    }
                }
            }
        } else {
            self.keys.remove(&keycode);
        }
    }

    pub fn process_mouse_motion(&mut self, delta: (f64, f64)) {
        self.mouse_delta.0 += delta.0;
        self.mouse_delta.1 += delta.1;
    }

    pub fn is_key_pressed(&self, keycode: KeyCode) -> bool {
        self.keys.contains(&keycode)
    }

    pub fn is_action_pressed(&self, action: GameplayAction) -> bool {
        self.action_bindings
            .get(&action)
            .is_some_and(|bindings| bindings.iter().any(|key| self.keys.contains(key)))
    }

    pub fn take_action_edge(&mut self, action: GameplayAction) -> bool {
        self.action_edges.remove(&action)
    }

    pub fn take_action_edges(&mut self) -> Vec<GameplayAction> {
        self.action_edges.drain().collect()
    }

    pub fn reset_mouse_delta(&mut self) {
        self.mouse_delta = (0.0, 0.0);
    }

    pub fn clear(&mut self) {
        self.keys.clear();
        self.action_edges.clear();
        self.reset_mouse_delta();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gameplay_action_edges_fire_once_per_press() {
        let mut input = Input::new();
        input.process_key(KeyCode::KeyW, true);
        assert!(input.is_action_pressed(GameplayAction::MoveForward));
        assert!(input.take_action_edge(GameplayAction::MoveForward));
        assert!(!input.take_action_edge(GameplayAction::MoveForward));

        input.process_key(KeyCode::KeyW, true);
        assert!(!input.take_action_edge(GameplayAction::MoveForward));
    }

    #[test]
    fn gameplay_action_supports_multiple_bindings_and_release() {
        let mut input = Input::new();
        input.process_key(KeyCode::ArrowUp, true);
        assert!(input.is_action_pressed(GameplayAction::MoveForward));
        input.process_key(KeyCode::ArrowUp, false);
        assert!(!input.is_action_pressed(GameplayAction::MoveForward));
    }

    #[test]
    fn gameplay_jump_and_interact_have_distinct_edges() {
        let mut input = Input::new();
        input.process_key(KeyCode::Space, true);
        input.process_key(KeyCode::KeyE, true);
        let actions = input.take_action_edges();
        assert!(actions.contains(&GameplayAction::Jump));
        assert!(actions.contains(&GameplayAction::Interact));
        assert!(input.take_action_edges().is_empty());
    }
}
