use glam::{Quat, Vec3};
use winit::keyboard::KeyCode;

use crate::camera::Camera;
use crate::core::{
    MATERIAL_CHROME, MATERIAL_DEFAULT, MATERIAL_GOLD, MATERIAL_RED_SHINY, MATERIAL_SILVER,
    MESH_CUBE, MESH_PLANE,
};
use crate::input::Input;
use crate::math::Transform;
#[cfg(test)]
use crate::scene::ModelAnimationTransition;
use crate::scene::{
    LocalLight, ModelAnimationClip, ModelAnimationPlayback, ModelGroupId, ObjectId, RenderObject,
    World,
};

const FIXED_STEP: f32 = 1.0 / 60.0;
const MAX_FRAME_DELTA: f32 = 0.1;
const PLAYER_HALF_EXTENTS: Vec3 = Vec3::new(0.35, 0.85, 0.35);
const PLAYER_HEIGHT: f32 = PLAYER_HALF_EXTENTS.y * 2.0;
const HEAD_SKIN: f32 = 1e-4;
const WALK_SPEED: f32 = 4.0;
const RUN_SPEED: f32 = 6.5;
const JUMP_SPEED: f32 = 7.0;
const GRAVITY: f32 = 18.0;
const PLAYER_TURN_RESPONSE: f32 = 8.0;
const GAMEPLAY_CROSSFADE_SECONDS: f32 = 0.2;
const JUMP_CROSSFADE_SECONDS: f32 = 0.04;
const LANDING_ANTICIPATION_SECONDS: f32 = 0.2;
const AIRBORNE_CROSSFADE_SECONDS: f32 = 0.08;
const CAMERA_DISTANCE: f32 = 6.5;
const CAMERA_MOUSE_SENSITIVITY: f32 = 0.0024;
const CAMERA_MIN_PITCH: f32 = -1.1;
const CAMERA_MAX_PITCH: f32 = 0.0;

#[derive(Clone, Copy)]
struct Collider {
    center: Vec3,
    half_extents: Vec3,
    material: crate::core::MaterialId,
}

impl Collider {
    fn top(&self) -> f32 {
        self.center.y + self.half_extents.y
    }

    fn bottom(&self) -> f32 {
        self.center.y - self.half_extents.y
    }
}

#[derive(Clone, Copy, Default)]
struct CharacterAnimations {
    idle: Option<usize>,
    walk: Option<usize>,
    run: Option<usize>,
    idle_gun: Option<usize>,
    idle_shoot: Option<usize>,
    jump: Option<usize>,
    jump_idle: Option<usize>,
    jump_land: Option<usize>,
    duck: Option<usize>,
    hit_react: Option<usize>,
    no: Option<usize>,
    punch: Option<usize>,
    run_gun: Option<usize>,
    run_shoot: Option<usize>,
    walk_gun: Option<usize>,
    wave: Option<usize>,
    yes: Option<usize>,
    death: Option<usize>,
}

impl CharacterAnimations {
    fn from_clips(clips: &[ModelAnimationClip]) -> Self {
        let find = |name: &str| {
            clips.iter().position(|clip| {
                clip.name
                    .rsplit('|')
                    .next()
                    .is_some_and(|suffix| suffix.eq_ignore_ascii_case(name))
            })
        };
        let idle = find("Idle").or_else(|| (!clips.is_empty()).then_some(0));

        Self {
            idle,
            walk: find("Walk").or(idle),
            run: find("Run"),
            idle_gun: find("Idle_Gun"),
            idle_shoot: find("Idle_Shoot"),
            jump: find("Jump"),
            jump_idle: find("Jump_Idle"),
            jump_land: find("Jump_Land"),
            duck: find("Duck"),
            hit_react: find("HitReact"),
            no: find("No"),
            punch: find("Punch"),
            run_gun: find("Run_Gun"),
            run_shoot: find("Run_Shoot"),
            walk_gun: find("Walk_Gun"),
            wave: find("Wave"),
            yes: find("Yes"),
            death: find("Death"),
        }
    }

    fn action_clip(self, action: CharacterAction, moving: bool) -> Option<usize> {
        match action {
            CharacterAction::Duck => self.duck,
            CharacterAction::HitReact => self.hit_react,
            CharacterAction::Shoot if moving => self.run_shoot.or(self.idle_shoot),
            CharacterAction::Shoot => self.idle_shoot.or(self.run_shoot),
            CharacterAction::Punch => self.punch,
            CharacterAction::Death => self.death,
            CharacterAction::Wave => self.wave,
            CharacterAction::No => self.no,
            CharacterAction::Yes => self.yes,
            CharacterAction::Jump => self.jump,
            CharacterAction::JumpLand => self.jump_land,
        }
    }

    fn locomotion_clip(
        self,
        moving: bool,
        running: bool,
        armed: bool,
        airborne: bool,
    ) -> Option<usize> {
        if airborne {
            return self.jump_idle.or(self.jump).or(self.idle);
        }
        if moving && running {
            return if armed {
                self.run_gun.or(self.run).or(self.walk_gun).or(self.walk)
            } else {
                self.run.or(self.walk)
            };
        }
        if moving {
            return if armed {
                self.walk_gun.or(self.walk)
            } else {
                self.walk
            };
        }
        if armed {
            self.idle_gun.or(self.idle)
        } else {
            self.idle
        }
    }
}

#[derive(Clone, Copy)]
enum CharacterAction {
    Duck,
    HitReact,
    Shoot,
    Punch,
    Death,
    Wave,
    No,
    Yes,
    Jump,
    JumpLand,
}

impl CharacterAction {
    fn locks_movement(self) -> bool {
        !matches!(self, Self::Shoot | Self::Jump | Self::JumpLand)
    }
}

fn switch_gameplay_clip(
    playback: &mut ModelAnimationPlayback,
    clip_index: usize,
    crossfade_duration: f32,
) -> bool {
    if playback.clip_index == clip_index {
        return false;
    }
    if let Some(transition) = playback.transition.take()
        && transition.progress() < 0.5
    {
        playback.clip_index = transition.from_clip_index;
        playback.time = transition.from_time;
    }
    let previous_crossfade_duration = playback.crossfade_duration;
    playback.crossfade_duration = crossfade_duration;
    let switched = playback.switch_to_clip(clip_index);
    playback.crossfade_duration = previous_crossfade_duration;
    switched
}

pub(super) struct GameplayDemo {
    player: ObjectId,
    player_group: Option<ModelGroupId>,
    /// Bottom centre of the player box. Standing on a surface means `feet.y == top` exactly.
    feet: Vec3,
    previous_feet: Vec3,
    facing: Vec3,
    camera_yaw: f32,
    camera_pitch: f32,
    animations: CharacterAnimations,
    weapon_mode: bool,
    pending_action: Option<CharacterAction>,
    active_action_clip: Option<usize>,
    landing_animation_requested: bool,
    action_locks_movement: bool,
    velocity: Vec3,
    grounded: bool,
    moving: bool,
    running: bool,
    accumulator: f32,
    jump_requested: bool,
    spawn_requested: bool,
    spawned_cube_count: u32,
    colliders: Vec<Collider>,
}

impl GameplayDemo {
    pub(super) fn create(world: &mut World) -> Result<Self, String> {
        world.add_object(RenderObject::new(
            Transform::from_translation(Vec3::ZERO),
            MESH_PLANE,
            MATERIAL_DEFAULT,
        ));

        let player = world.add_object(
            RenderObject::new(
                Transform::new(
                    Vec3::new(0.0, PLAYER_HALF_EXTENTS.y, 0.0),
                    Quat::IDENTITY,
                    Vec3::new(0.8, 1.0, 0.8),
                ),
                MESH_CUBE,
                MATERIAL_RED_SHINY,
            )
            .with_name("Player"),
        );

        let colliders = vec![
            Collider {
                center: Vec3::new(2.0, 0.5, -2.0),
                half_extents: Vec3::new(1.0, 0.5, 0.5),
                material: MATERIAL_GOLD,
            },
            Collider {
                center: Vec3::new(-2.0, 0.5, -3.0),
                half_extents: Vec3::splat(0.5),
                material: MATERIAL_CHROME,
            },
            Collider {
                center: Vec3::new(0.0, 0.25, -3.5),
                half_extents: Vec3::new(0.7, 0.25, 0.5),
                material: MATERIAL_SILVER,
            },
            Collider {
                center: Vec3::new(0.0, 0.75, -4.5),
                half_extents: Vec3::new(0.7, 0.75, 0.5),
                material: MATERIAL_GOLD,
            },
        ];
        for collider in &colliders {
            world.add_object(
                RenderObject::new(
                    Transform::new(collider.center, Quat::IDENTITY, collider.half_extents * 2.0),
                    MESH_CUBE,
                    collider.material,
                )
                .with_name("Arena block"),
            );
        }

        let mut amber_light = LocalLight::point("Amber", [0.0, 3.0, -3.0]);
        amber_light.color = [1.0, 0.28, 0.08];
        amber_light.intensity = 35.0;
        amber_light.range = 14.0;
        world.add_local_light(amber_light)?;

        let mut cyan_light = LocalLight::point("Cyan", [-4.0, 2.5, -2.0]);
        cyan_light.color = [0.08, 0.7, 1.0];
        cyan_light.intensity = 28.0;
        cyan_light.range = 12.0;
        world.add_local_light(cyan_light)?;

        let mut pink_light = LocalLight::point("Pink", [4.0, 2.5, -5.0]);
        pink_light.color = [1.0, 0.08, 0.45];
        pink_light.intensity = 24.0;
        pink_light.range = 11.0;
        world.add_local_light(pink_light)?;

        Ok(Self {
            player,
            player_group: None,
            feet: Vec3::ZERO,
            previous_feet: Vec3::ZERO,
            facing: Vec3::NEG_Z,
            camera_yaw: -std::f32::consts::FRAC_PI_2,
            camera_pitch: -1.05,
            animations: CharacterAnimations::default(),
            weapon_mode: false,
            pending_action: None,
            active_action_clip: None,
            landing_animation_requested: false,
            action_locks_movement: false,
            velocity: Vec3::ZERO,
            grounded: true,
            moving: false,
            running: false,
            accumulator: 0.0,
            jump_requested: false,
            spawn_requested: false,
            spawned_cube_count: 0,
            colliders,
        })
    }

    pub(super) fn attach_player_model(
        &mut self,
        world: &mut World,
        group_id: ModelGroupId,
    ) -> Result<(), String> {
        let group = world
            .model_group(group_id)
            .ok_or_else(|| "Gameplay character model group does not exist".to_owned())?;
        let animations = CharacterAnimations::from_clips(&group.animation_clips);
        let group = world
            .model_group_mut(group_id)
            .ok_or_else(|| "Gameplay character model group no longer exists".to_owned())?;
        group.transform.position = self.feet;
        group.transform.rotation = Quat::from_rotation_y(std::f32::consts::PI);
        group.transform.scale = Vec3::ONE;
        if let Some(playback) = group.animation.as_mut() {
            playback.clip_index = animations.idle.unwrap_or(0);
            playback.time = 0.0;
            playback.playing = true;
            playback.looping = true;
            playback.crossfade_duration = GAMEPLAY_CROSSFADE_SECONDS;
        }
        world.remove_object(self.player);
        self.player_group = Some(group_id);
        self.animations = animations;
        Ok(())
    }

    pub(super) fn handle_animation_key(&mut self, keycode: KeyCode) {
        if keycode == KeyCode::Digit1 {
            self.weapon_mode = !self.weapon_mode;
            return;
        }
        if !self.grounded {
            return;
        }
        let action = match keycode {
            KeyCode::KeyQ => Some(CharacterAction::Duck),
            KeyCode::KeyH => Some(CharacterAction::HitReact),
            KeyCode::KeyR => Some(CharacterAction::Shoot),
            KeyCode::KeyF => Some(CharacterAction::Punch),
            KeyCode::KeyK => Some(CharacterAction::Death),
            KeyCode::KeyG => Some(CharacterAction::Wave),
            KeyCode::KeyN => Some(CharacterAction::No),
            KeyCode::KeyY => Some(CharacterAction::Yes),
            _ => None,
        };
        if let Some(action) = action {
            self.pending_action = Some(action);
            self.action_locks_movement = self.grounded
                && action.locks_movement()
                && self.animations.action_clip(action, self.moving).is_some();
        }
    }

    pub(super) fn request_jump(&mut self) {
        self.jump_requested = true;
    }

    pub(super) fn request_spawn(&mut self) {
        self.spawn_requested = true;
    }

    pub(super) fn update(
        &mut self,
        world: &mut World,
        input: &Input,
        frame_delta: f32,
    ) -> Option<Vec3> {
        if self.spawn_requested {
            self.spawn_requested = false;
            self.spawn_cube(world);
        }

        if frame_delta.is_finite() && frame_delta > 0.0 {
            self.accumulator += frame_delta.min(MAX_FRAME_DELTA);
            while self.accumulator >= FIXED_STEP {
                self.fixed_update(input);
                self.accumulator -= FIXED_STEP;
            }
        }

        // Render between the last two simulation ticks so motion stays smooth
        // when the display refresh rate is not 60 Hz.
        let alpha = (self.accumulator / FIXED_STEP).clamp(0.0, 1.0);
        let feet = self.previous_feet.lerp(self.feet, alpha);
        let center = feet + Vec3::Y * PLAYER_HALF_EXTENTS.y;

        if let Some(player) = world.get_object_mut(self.player) {
            player.transform.position = center;
        }
        if let Some(group_id) = self.player_group
            && let Some(group) = world.model_group_mut(group_id)
        {
            group.transform.position = feet;
            group.transform.rotation = Quat::from_rotation_y(self.facing.x.atan2(self.facing.z));
            if let Some(playback) = group.animation.as_mut() {
                self.update_player_animation(playback);
            }
        }
        Some(center)
    }

    pub(super) fn update_camera(&mut self, camera: &mut Camera, target: Vec3, input: &Input) {
        if input.cursor_locked {
            self.camera_yaw += input.mouse_delta.0 as f32 * CAMERA_MOUSE_SENSITIVITY;
            self.camera_pitch = (self.camera_pitch
                - input.mouse_delta.1 as f32 * CAMERA_MOUSE_SENSITIVITY)
                .clamp(CAMERA_MIN_PITCH, CAMERA_MAX_PITCH);
        }

        let look_direction = Vec3::new(
            self.camera_yaw.cos() * self.camera_pitch.cos(),
            self.camera_pitch.sin(),
            self.camera_yaw.sin() * self.camera_pitch.cos(),
        );
        camera.eye = target - look_direction * CAMERA_DISTANCE;
        camera.yaw = self.camera_yaw;
        camera.pitch = self.camera_pitch;
    }

    fn spawn_cube(&mut self, world: &mut World) {
        let right = self.facing.cross(Vec3::Y);
        let column = (self.spawned_cube_count % 5) as f32 - 2.0;
        let row = (self.spawned_cube_count / 5) as f32;
        let half_extents = Vec3::splat(0.2);
        let mut position = self.feet + self.facing * (1.5 + row * 0.55) + right * (column * 0.55);
        position.y = half_extents.y;
        let material = match self.spawned_cube_count % 3 {
            0 => MATERIAL_GOLD,
            1 => MATERIAL_CHROME,
            _ => MATERIAL_RED_SHINY,
        };

        world.add_object(
            RenderObject::new(
                Transform::new(position, Quat::IDENTITY, half_extents * 2.0),
                MESH_CUBE,
                material,
            )
            .with_name(format!("Spawned cube {}", self.spawned_cube_count + 1)),
        );
        self.colliders.push(Collider {
            center: position,
            half_extents,
            material,
        });
        self.spawned_cube_count += 1;
    }

    fn fixed_update(&mut self, input: &Input) {
        let forward = Vec3::new(self.camera_yaw.cos(), 0.0, self.camera_yaw.sin());
        let right = forward.cross(Vec3::Y).normalize_or_zero();
        let mut direction = Vec3::ZERO;
        if input.is_key_pressed(KeyCode::KeyW) {
            direction += forward;
        }
        if input.is_key_pressed(KeyCode::KeyS) {
            direction -= forward;
        }
        if input.is_key_pressed(KeyCode::KeyA) {
            direction -= right;
        }
        if input.is_key_pressed(KeyCode::KeyD) {
            direction += right;
        }
        direction = direction.normalize_or_zero();
        if self.action_locks_movement {
            direction = Vec3::ZERO;
        }
        if direction != Vec3::ZERO {
            let current_yaw = self.facing.x.atan2(self.facing.z);
            let target_yaw = direction.x.atan2(direction.z);
            let yaw_delta = (target_yaw - current_yaw + std::f32::consts::PI)
                .rem_euclid(std::f32::consts::TAU)
                - std::f32::consts::PI;
            let turn_blend = 1.0 - (-PLAYER_TURN_RESPONSE * FIXED_STEP).exp();
            let facing_yaw = current_yaw + yaw_delta * turn_blend;
            self.facing = Vec3::new(facing_yaw.sin(), 0.0, facing_yaw.cos());
        }

        self.previous_feet = self.feet;
        let mut feet = self.feet;

        self.running =
            input.is_key_pressed(KeyCode::ShiftLeft) || input.is_key_pressed(KeyCode::ShiftRight);
        let speed = if self.running { RUN_SPEED } else { WALK_SPEED };
        self.velocity.x = direction.x * speed;
        self.velocity.z = direction.z * speed;

        let was_grounded = self.grounded;
        if self.jump_requested && self.grounded {
            self.velocity.y = JUMP_SPEED;
            self.grounded = false;
            self.landing_animation_requested = false;
            self.pending_action = Some(CharacterAction::Jump);
        }
        self.jump_requested = false;
        self.velocity.y -= GRAVITY * FIXED_STEP;

        // Horizontal movement, one axis at a time so the player slides along walls.
        let try_x = Vec3::new(feet.x + self.velocity.x * FIXED_STEP, feet.y, feet.z);
        if !self.blocked(try_x) {
            feet.x = try_x.x;
        }
        let try_z = Vec3::new(feet.x, feet.y, feet.z + self.velocity.z * FIXED_STEP);
        if !self.blocked(try_z) {
            feet.z = try_z.z;
        }

        // Vertical movement.
        let next_y = feet.y + self.velocity.y * FIXED_STEP;
        if self.velocity.y <= 0.0 {
            // Highest surface between the feet and where they would end up.
            // The ground plane at y = 0 is always a candidate.
            let floor = self
                .colliders
                .iter()
                .filter(|collider| Self::overlaps_xz(feet, collider))
                .map(Collider::top)
                .filter(|top| *top <= feet.y && *top >= next_y)
                .fold(0.0_f32, f32::max);
            if next_y <= floor {
                feet.y = floor;
                self.velocity.y = 0.0;
                self.grounded = true;
            } else {
                feet.y = next_y;
                self.grounded = false;
            }
        } else {
            // Lowest underside between the head and where it would end up.
            let head = feet.y + PLAYER_HEIGHT;
            let ceiling = self
                .colliders
                .iter()
                .filter(|collider| Self::overlaps_xz(feet, collider))
                .map(Collider::bottom)
                .filter(|bottom| *bottom >= head && *bottom <= next_y + PLAYER_HEIGHT)
                .fold(f32::INFINITY, f32::min);
            if ceiling.is_finite() {
                feet.y = ceiling - PLAYER_HEIGHT - HEAD_SKIN;
                self.velocity.y = 0.0;
            } else {
                feet.y = next_y;
            }
            self.grounded = false;
        }

        if !was_grounded && self.grounded && !self.landing_animation_requested {
            self.pending_action = Some(CharacterAction::JumpLand);
            self.landing_animation_requested = self.animations.jump_land.is_some();
        } else if !self.grounded
            && self.velocity.y < 0.0
            && !self.landing_animation_requested
            && self.animations.jump_land.is_some()
            && self
                .time_to_landing(feet)
                .is_some_and(|time| time <= LANDING_ANTICIPATION_SECONDS)
        {
            self.pending_action = Some(CharacterAction::JumpLand);
            self.landing_animation_requested = true;
        }

        // Use the distance actually covered, so pushing into a wall is not "walking".
        let dx = feet.x - self.feet.x;
        let dz = feet.z - self.feet.z;
        self.moving = dx * dx + dz * dz > 1e-8;
        self.feet = feet;
    }

    fn time_to_landing(&self, feet: Vec3) -> Option<f32> {
        let time_to_height = |height: f32| {
            let distance = feet.y - height;
            if distance < 0.0 {
                return None;
            }
            let discriminant = self.velocity.y * self.velocity.y + 2.0 * GRAVITY * distance;
            let time = (self.velocity.y + discriminant.sqrt()) / GRAVITY;
            (time.is_finite() && time >= 0.0).then_some(time)
        };

        let mut earliest = time_to_height(0.0);
        for collider in &self.colliders {
            let Some(time) = time_to_height(collider.top()) else {
                continue;
            };
            let predicted_feet = feet + Vec3::new(self.velocity.x, 0.0, self.velocity.z) * time;
            if Self::overlaps_xz(predicted_feet, collider)
                && earliest.is_none_or(|current| time < current)
            {
                earliest = Some(time);
            }
        }
        earliest
    }

    fn update_player_animation(&mut self, playback: &mut ModelAnimationPlayback) {
        if !self.grounded {
            if self.pending_action.is_some_and(|action| {
                !matches!(action, CharacterAction::Jump)
                    && !(matches!(action, CharacterAction::JumpLand)
                        && self.landing_animation_requested)
            }) {
                self.pending_action = None;
            }
            if self.active_action_clip.is_some_and(|clip_index| {
                Some(clip_index) != self.animations.jump
                    && !(self.landing_animation_requested
                        && Some(clip_index) == self.animations.jump_land)
            }) {
                self.active_action_clip = None;
            }
            self.action_locks_movement = false;
        }

        if let Some(action) = self.pending_action {
            match self.animations.action_clip(action, self.moving) {
                None => self.pending_action = None,
                Some(clip_index) => {
                    let restart =
                        playback.clip_index == clip_index && playback.transition.is_none();
                    if restart {
                        playback.time = 0.0;
                    }
                    let crossfade_duration =
                        if matches!(action, CharacterAction::Jump | CharacterAction::JumpLand) {
                            JUMP_CROSSFADE_SECONDS
                        } else {
                            playback.crossfade_duration
                        };
                    if restart || switch_gameplay_clip(playback, clip_index, crossfade_duration) {
                        playback.looping = false;
                        playback.playing = true;
                        self.pending_action = None;
                        self.active_action_clip = Some(clip_index);
                        self.action_locks_movement = action.locks_movement();
                    }
                    // If the switch was refused, keep the action pending and retry next frame.
                    return;
                }
            }
            self.action_locks_movement = false;
        }

        if let Some(clip_index) = self.active_action_clip {
            if playback.clip_index == clip_index && playback.playing {
                return;
            }
            if playback.transition.is_some() {
                return;
            }
            self.active_action_clip = None;
            self.action_locks_movement = false;
            if Some(clip_index) == self.animations.jump_land {
                self.landing_animation_requested = false;
            }
        }

        let Some(clip_index) = self.animations.locomotion_clip(
            self.moving,
            self.running,
            self.weapon_mode,
            !self.grounded,
        ) else {
            return;
        };
        let crossfade_duration = if self.grounded {
            playback.crossfade_duration
        } else {
            AIRBORNE_CROSSFADE_SECONDS
        };
        if playback.clip_index != clip_index
            && !switch_gameplay_clip(playback, clip_index, crossfade_duration)
        {
            return;
        }
        if !playback.playing {
            playback.time = 0.0;
        }
        playback.looping = true;
        playback.playing = true;
        self.action_locks_movement = false;
    }

    fn blocked(&self, feet: Vec3) -> bool {
        self.colliders.iter().any(|collider| {
            feet.y < collider.top()
                && feet.y + PLAYER_HEIGHT > collider.bottom()
                && Self::overlaps_xz(feet, collider)
        })
    }

    fn overlaps_xz(feet: Vec3, collider: &Collider) -> bool {
        (feet.x - collider.center.x).abs() < PLAYER_HALF_EXTENTS.x + collider.half_extents.x
            && (feet.z - collider.center.z).abs() < PLAYER_HALF_EXTENTS.z + collider.half_extents.z
    }

    #[cfg(test)]
    fn center(&self) -> Vec3 {
        self.feet + Vec3::Y * PLAYER_HALF_EXTENTS.y
    }

    #[cfg(test)]
    fn teleport(&mut self, feet: Vec3) {
        self.feet = feet;
        self.previous_feet = feet;
        self.velocity = Vec3::ZERO;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_camera() -> Camera {
        Camera {
            eye: Vec3::new(0.0, 2.0, 6.0),
            yaw: -90.0_f32.to_radians(),
            pitch: -15.0_f32.to_radians(),
            up: Vec3::Y,
            aspect: 1.0,
        }
    }

    #[test]
    fn player_moves_and_camera_follows() {
        let mut world = World::new();
        let mut demo = GameplayDemo::create(&mut world).unwrap();
        let mut input = Input::new();
        input.process_key(KeyCode::KeyW, true);
        let mut camera = test_camera();

        let target = demo.update(&mut world, &input, 1.0 / 30.0).unwrap();
        demo.update_camera(&mut camera, target, &input);

        let position = world.get_object(demo.player).unwrap().transform.position;
        assert!(position.z < 0.0);
        assert!(camera.eye.y > position.y + 5.5);
        assert!((camera.eye.distance(target) - CAMERA_DISTANCE).abs() < 0.001);
        assert!(camera.eye.z > position.z);
    }

    #[test]
    fn jump_returns_to_the_ground() {
        let mut world = World::new();
        let mut demo = GameplayDemo::create(&mut world).unwrap();
        let input = Input::new();
        let mut camera = test_camera();
        let player = world.get_object(demo.player).unwrap();
        assert_eq!(player.transform.position.y, PLAYER_HALF_EXTENTS.y);

        demo.request_jump();
        demo.update(&mut world, &input, 0.1);
        assert!(
            world.get_object(demo.player).unwrap().transform.position.y > PLAYER_HALF_EXTENTS.y
        );

        for _ in 0..60 {
            demo.update(&mut world, &input, 1.0 / 60.0);
        }
        let target = world.get_object(demo.player).unwrap().transform.position;
        demo.update_camera(&mut camera, target, &input);
        let player = world.get_object(demo.player).unwrap();
        assert_eq!(player.transform.position.y, PLAYER_HALF_EXTENTS.y);
        assert_eq!(demo.feet.y, 0.0);
        assert!(demo.grounded);
    }

    #[test]
    fn player_stops_at_a_block() {
        let mut world = World::new();
        let mut demo = GameplayDemo::create(&mut world).unwrap();
        demo.teleport(Vec3::new(2.0, 0.0, 0.0));
        let mut input = Input::new();
        input.process_key(KeyCode::KeyW, true);

        for _ in 0..10 {
            demo.update(&mut world, &input, 0.1);
        }

        assert!(demo.feet.z < 0.0);
        assert!(demo.feet.z > -1.2);
        assert!(!demo.moving);
    }

    #[test]
    fn player_stays_on_top_of_blocks() {
        let mut world = World::new();
        let mut demo = GameplayDemo::create(&mut world).unwrap();
        // Above the tall gold block, whose top is at 1.5.
        demo.teleport(Vec3::new(0.0, 2.0, -4.5));
        demo.grounded = false;

        for _ in 0..120 {
            demo.update(&mut world, &Input::new(), FIXED_STEP);
        }

        assert_eq!(demo.feet.y, 1.5);
        assert!(demo.grounded);
    }

    #[test]
    fn player_stays_on_top_of_spawned_cubes() {
        let mut world = World::new();
        let mut demo = GameplayDemo::create(&mut world).unwrap();
        demo.request_spawn();
        demo.update(&mut world, &Input::new(), 0.0);
        let cube = *demo.colliders.last().unwrap();
        demo.teleport(Vec3::new(cube.center.x, 1.0, cube.center.z));
        demo.grounded = false;

        for _ in 0..120 {
            demo.update(&mut world, &Input::new(), FIXED_STEP);
        }

        assert_eq!(demo.feet.y, cube.top());
        assert!(demo.grounded);
    }

    #[test]
    fn spawn_request_adds_one_cube() {
        let mut world = World::new();
        let mut demo = GameplayDemo::create(&mut world).unwrap();
        let initial_count = world.objects().len();
        demo.request_spawn();
        demo.update(&mut world, &Input::new(), 0.0);
        assert_eq!(world.objects().len(), initial_count + 1);
    }

    #[test]
    fn spawned_cube_blocks_the_player() {
        let mut world = World::new();
        let mut demo = GameplayDemo::create(&mut world).unwrap();
        demo.request_spawn();
        demo.update(&mut world, &Input::new(), 0.0);
        demo.teleport(Vec3::new(-1.1, 0.0, 0.0));
        let mut input = Input::new();
        input.process_key(KeyCode::KeyW, true);

        for _ in 0..10 {
            demo.update(&mut world, &input, 0.1);
        }

        assert!(demo.feet.z < 0.0);
        assert!(demo.feet.z > -1.0);
    }

    #[test]
    fn animation_key_plays_a_one_shot_clip() {
        let mut world = World::new();
        let mut demo = GameplayDemo::create(&mut world).unwrap();
        let group = world.add_empty_node("Player", Transform::default());
        let clips = ["Idle", "Walk", "Punch"]
            .into_iter()
            .map(|name| ModelAnimationClip {
                name: format!("CharacterArmature|{name}"),
                duration: 1.0,
            })
            .collect();
        let model = world.model_group_mut(group).unwrap();
        model.animation_clips = clips;
        model.animation = Some(ModelAnimationPlayback::default());
        demo.attach_player_model(&mut world, group).unwrap();

        demo.handle_animation_key(KeyCode::KeyF);
        demo.update(&mut world, &Input::new(), FIXED_STEP);

        let playback = world.model_group(group).unwrap().animation.unwrap();
        assert_eq!(playback.clip_index, 2);
        assert!(playback.playing);
        assert!(!playback.looping);
        assert!(demo.action_locks_movement);

        let locked_position = demo.feet;
        let mut input = Input::new();
        input.process_key(KeyCode::KeyW, true);
        demo.update(&mut world, &input, FIXED_STEP);
        assert_eq!(demo.feet, locked_position);

        let playback = world
            .model_group_mut(group)
            .unwrap()
            .animation
            .as_mut()
            .unwrap();
        playback.playing = false;
        playback.transition = None;
        demo.update(&mut world, &input, FIXED_STEP);
        assert!(!demo.action_locks_movement);

        demo.update(&mut world, &input, FIXED_STEP);
        assert!(demo.feet.z < locked_position.z);
    }

    #[test]
    fn airborne_movement_uses_jump_clips_instead_of_walk() {
        let mut world = World::new();
        let mut demo = GameplayDemo::create(&mut world).unwrap();
        let group = world.add_empty_node("Player", Transform::default());
        let clips = [
            ("Idle", 1.0),
            ("Walk", 0.8),
            ("Jump", 0.25),
            ("Jump_Idle", 0.5),
            ("Jump_Land", 0.3),
            ("Punch", 0.5),
        ]
        .into_iter()
        .map(|(name, duration)| ModelAnimationClip {
            name: format!("CharacterArmature|{name}"),
            duration,
        })
        .collect();
        let model = world.model_group_mut(group).unwrap();
        model.animation_clips = clips;
        model.animation = Some(ModelAnimationPlayback::default());
        demo.attach_player_model(&mut world, group).unwrap();

        let mut engine = crate::engine::Engine::new(world, test_camera());
        let mut input = Input::new();
        input.process_key(KeyCode::KeyW, true);
        demo.request_jump();

        let mut saw_jump = false;
        let mut saw_airborne_idle = false;
        let mut requested_action_in_air = false;
        let mut requested_action_before_landing = false;
        let mut saw_early_landing_animation = false;
        let mut saw_landing_animation = false;
        for _ in 0..90 {
            if !demo.grounded && saw_airborne_idle && !requested_action_in_air {
                demo.handle_animation_key(KeyCode::KeyF);
                requested_action_in_air = true;
            }
            if !demo.grounded
                && demo.landing_animation_requested
                && !requested_action_before_landing
            {
                demo.handle_animation_key(KeyCode::KeyF);
                requested_action_before_landing = true;
            }
            let was_grounded = demo.grounded;
            demo.update(engine.world_mut(), &input, FIXED_STEP);
            engine.advance_animations(FIXED_STEP);

            let playback = engine
                .world()
                .model_group(group)
                .unwrap()
                .animation
                .unwrap();
            if !was_grounded && demo.grounded {
                assert_eq!(playback.clip_index, 4);
                assert!(playback.time >= LANDING_ANTICIPATION_SECONDS - FIXED_STEP * 2.0);
                saw_landing_animation = true;
            }
            if !demo.grounded {
                assert_ne!(playback.clip_index, 1, "walk clip played while airborne");
                assert_ne!(playback.clip_index, 5, "punch clip played while airborne");
                if playback.clip_index == 4 && !saw_early_landing_animation {
                    assert_eq!(
                        playback.transition.unwrap().duration,
                        JUMP_CROSSFADE_SECONDS
                    );
                    saw_early_landing_animation = true;
                }
                if playback.clip_index == 2 {
                    if !saw_jump {
                        assert_eq!(
                            playback.transition.unwrap().duration,
                            JUMP_CROSSFADE_SECONDS
                        );
                    }
                    saw_jump = true;
                }
                saw_airborne_idle |= playback.clip_index == 3;
            }
        }

        assert!(saw_jump);
        assert!(saw_airborne_idle);
        assert!(requested_action_in_air);
        assert!(requested_action_before_landing);
        assert!(saw_early_landing_animation);
        assert!(saw_landing_animation);
        assert!(demo.grounded);
    }

    #[test]
    fn gameplay_clip_switch_interrupts_crossfade_from_nearest_endpoint() {
        let mut playback = ModelAnimationPlayback {
            clip_index: 1,
            time: 0.25,
            transition: Some(ModelAnimationTransition {
                from_clip_index: 0,
                from_time: 0.75,
                elapsed: 0.05,
                duration: 0.2,
            }),
            ..ModelAnimationPlayback::default()
        };

        assert!(switch_gameplay_clip(
            &mut playback,
            2,
            GAMEPLAY_CROSSFADE_SECONDS
        ));
        assert_eq!(playback.clip_index, 2);
        assert_eq!(playback.transition.unwrap().from_clip_index, 0);

        let mut playback = ModelAnimationPlayback {
            clip_index: 1,
            time: 0.25,
            transition: Some(ModelAnimationTransition {
                from_clip_index: 0,
                from_time: 0.75,
                elapsed: 0.15,
                duration: 0.2,
            }),
            ..ModelAnimationPlayback::default()
        };

        assert!(switch_gameplay_clip(
            &mut playback,
            2,
            GAMEPLAY_CROSSFADE_SECONDS
        ));
        assert_eq!(playback.clip_index, 2);
        assert_eq!(playback.transition.unwrap().from_clip_index, 1);
    }

    #[test]
    fn shift_moves_the_player_faster_than_walking() {
        let mut world = World::new();
        let mut demo = GameplayDemo::create(&mut world).unwrap();
        let mut input = Input::new();
        input.process_key(KeyCode::KeyW, true);
        input.process_key(KeyCode::ShiftLeft, true);

        demo.update(&mut world, &input, FIXED_STEP);

        assert!((demo.feet.z.abs() - RUN_SPEED * FIXED_STEP).abs() < 0.001);
        assert!(demo.moving);
        assert!(demo.running);
    }

    #[test]
    fn model_player_replaces_placeholder_and_follows_gameplay_position() {
        let mut world = World::new();
        let mut demo = GameplayDemo::create(&mut world).unwrap();
        let placeholder = demo.player;
        let group = world.add_empty_node("Player", Transform::default());
        let child = world.add_empty_node("CharacterArmature", Transform::default());
        world.set_model_group_parent(child, Some(group)).unwrap();
        demo.attach_player_model(&mut world, group).unwrap();
        assert!(world.get_object(placeholder).is_none());

        let mut input = Input::new();
        input.process_key(KeyCode::KeyW, true);
        // Two ticks: the rendered position trails the simulation by up to one tick.
        for _ in 0..2 {
            demo.update(&mut world, &input, FIXED_STEP);
        }

        let transform = world.model_group(group).unwrap().transform;
        assert!(transform.position.z < 0.0);
        assert_eq!(transform.scale, Vec3::ONE);
        let child_position = world
            .model_group_world_matrix(child)
            .transform_point3(Vec3::ZERO);
        assert!(child_position.z < 0.0);
    }

    #[test]
    fn player_turns_smoothly_toward_movement_direction() {
        let mut world = World::new();
        let mut demo = GameplayDemo::create(&mut world).unwrap();
        let mut input = Input::new();
        input.process_key(KeyCode::KeyD, true);

        demo.update(&mut world, &input, FIXED_STEP);

        assert!(demo.facing.x > 0.0);
        assert!(demo.facing.x < 1.0);
        assert!(demo.facing.z < 0.0);
    }

    #[test]
    fn mouse_orbits_camera_only_after_cursor_capture() {
        let mut world = World::new();
        let mut demo = GameplayDemo::create(&mut world).unwrap();
        let mut camera = test_camera();
        let initial_yaw = demo.camera_yaw;
        let initial_pitch = demo.camera_pitch;
        let mut input = Input::new();
        input.process_mouse_motion((100.0, 30.0));

        let target = demo.center();
        demo.update_camera(&mut camera, target, &input);
        assert_eq!(demo.camera_yaw, initial_yaw);

        input.cursor_locked = true;
        demo.update_camera(&mut camera, target, &input);
        assert_ne!(demo.camera_yaw, initial_yaw);
        assert_ne!(demo.camera_pitch, initial_pitch);
    }

    #[test]
    fn forward_movement_follows_camera_yaw() {
        let mut world = World::new();
        let mut demo = GameplayDemo::create(&mut world).unwrap();
        demo.camera_yaw = 0.0;
        let mut input = Input::new();
        input.process_key(KeyCode::KeyW, true);

        demo.update(&mut world, &input, FIXED_STEP);

        assert!(demo.feet.x > 0.0);
        assert!(demo.feet.z.abs() < f32::EPSILON);
    }

    #[test]
    fn dikhololo_environment_asset_decodes() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets")
            .join("environments")
            .join("dikhololo_night_2k.hdr");
        let image = image::ImageReader::open(path).unwrap().decode().unwrap();

        assert_eq!((image.width(), image.height()), (2048, 1024));
    }

    #[test]
    fn quaternius_platformer_character_asset_imports_with_idle_and_walk_clips() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets")
            .join("models")
            .join("QuaterniusPlatformer")
            .join("Character.glb");
        let parsed = crate::asset::gltf::GltfModelData::load(&path).unwrap();
        let loaded = parsed.into_loaded(0, 0).unwrap();

        assert_eq!(loaded.animations.len(), 18);
        let clips = loaded
            .animations
            .iter()
            .map(|clip| ModelAnimationClip {
                name: clip.name.clone(),
                duration: clip.duration,
            })
            .collect::<Vec<_>>();
        let animations = CharacterAnimations::from_clips(&clips);
        let mapped = [
            animations.death,
            animations.duck,
            animations.hit_react,
            animations.idle,
            animations.idle_gun,
            animations.idle_shoot,
            animations.jump,
            animations.jump_idle,
            animations.jump_land,
            animations.no,
            animations.punch,
            animations.run,
            animations.run_gun,
            animations.run_shoot,
            animations.walk,
            animations.walk_gun,
            animations.wave,
            animations.yes,
        ];
        let mut mapped_indices = mapped.into_iter().flatten().collect::<Vec<_>>();
        mapped_indices.sort_unstable();
        mapped_indices.dedup();
        assert_eq!(mapped_indices.len(), 18);
    }
}
