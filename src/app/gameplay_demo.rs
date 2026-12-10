use glam::{Quat, Vec3};
#[cfg(test)]
use winit::keyboard::KeyCode;

use crate::camera::Camera;
use crate::core::{MATERIAL_CHROME, MATERIAL_GOLD, MATERIAL_RED_SHINY, MESH_CUBE};
#[cfg(test)]
use crate::core::{MATERIAL_DEFAULT, MATERIAL_SILVER, MESH_PLANE, MESH_SPHERE};
use crate::engine::FrameSimulation;
use crate::input::{GameplayAction, Input};
use crate::math::Transform;
use crate::physics::{
    CharacterPhysicsConfig, CharacterPhysicsState, Collider, step_character, time_to_landing,
};
#[cfg(test)]
use crate::scene::{LocalLight, ModelAnimationTransition};
use crate::scene::{
    ModelAnimationClip, ModelAnimationPlayback, ModelGroupId, ObjectComponent, ObjectId,
    RenderObject, World,
};

const FIXED_STEP: f32 = 1.0 / 60.0;
const MAX_FRAME_DELTA: f32 = 0.1;
#[cfg(test)]
const GROUND_PLANE_HALF_SIZE: f32 = 10.0;
#[cfg(test)]
const GROUND_CENTER_Z: f32 = -8.0;
#[cfg(test)]
const GROUND_Z_SCALE: f32 = 2.0;
const PLAYER_HALF_EXTENTS: Vec3 = Vec3::new(0.35, 0.85, 0.35);
const PLAYER_STEP_HEIGHT: f32 = 0.3;
const HEAD_SKIN: f32 = 1e-4;
const WALK_SPEED: f32 = 4.0;
const RUN_SPEED: f32 = 6.5;
const JUMP_SPEED: f32 = 4.8;
const GRAVITY: f32 = 8.0;
const PLAYER_TURN_RESPONSE: f32 = 8.0;
const GAMEPLAY_CROSSFADE_SECONDS: f32 = 0.2;
const JUMP_CROSSFADE_SECONDS: f32 = 0.04;
const LANDING_ANTICIPATION_SECONDS: f32 = 0.2;
const AIRBORNE_CROSSFADE_SECONDS: f32 = 0.08;
const CAMERA_DISTANCE: f32 = 4.5;
const CAMERA_MOUSE_SENSITIVITY: f32 = 0.0024;
const CAMERA_MIN_PITCH: f32 = -1.1;
const CAMERA_MAX_PITCH: f32 = 0.0;
pub(super) const GAMEPLAY_PLAYER_GROUP_NAME: &str = "Gameplay Character";

fn player_half_extents_from_group(world: &World, group_id: ModelGroupId) -> Result<Vec3, String> {
    let components = world
        .model_group_components(group_id)
        .ok_or_else(|| "Gameplay character model group no longer exists".to_owned())?;
    let mut capsule = components.iter().filter_map(|component| match component {
        ObjectComponent::CapsuleCollider {
            center,
            radius,
            half_height,
        } => Some((*center, *radius, *half_height)),
        _ => None,
    });
    let (center, radius, half_height) = capsule.next().ok_or_else(|| {
        "Gameplay character must have exactly one CapsuleCollider component".to_owned()
    })?;
    if capsule.next().is_some() {
        return Err(
            "Gameplay character must have exactly one CapsuleCollider component".to_owned(),
        );
    }

    let half_height = radius + half_height;
    let center = Vec3::from_array(center);
    if center.x.abs() > 1e-4 || center.z.abs() > 1e-4 || (center.y - half_height).abs() > 1e-4 {
        return Err(
            "Gameplay character CapsuleCollider must be centered above the group origin".to_owned(),
        );
    }
    Ok(Vec3::new(radius, half_height, radius))
}

#[cfg(test)]
fn add_level_box(
    world: &mut World,
    name: impl Into<String>,
    center: Vec3,
    half_extents: Vec3,
    material: crate::core::MaterialId,
    with_collider: bool,
) -> Collider {
    let object = RenderObject::new(
        Transform::new(center, Quat::IDENTITY, half_extents * 2.0),
        MESH_CUBE,
        material,
    );
    let object = if with_collider {
        object.with_component(ObjectComponent::BoxCollider {
            center: [0.0; 3],
            half_extents: [0.5; 3],
        })
    } else {
        object
    };
    world.add_object(object.with_name(name));
    Collider::aabb(center, half_extents, material)
}

#[cfg(test)]
fn add_solid_box(
    world: &mut World,
    colliders: &mut Vec<Collider>,
    name: impl Into<String>,
    center: Vec3,
    half_extents: Vec3,
    material: crate::core::MaterialId,
) {
    colliders.push(add_level_box(
        world,
        name,
        center,
        half_extents,
        material,
        true,
    ));
}

#[cfg(test)]
fn add_solid_dome(
    world: &mut World,
    colliders: &mut Vec<Collider>,
    name: impl Into<String>,
    center: Vec3,
    half_extents: Vec3,
    material: crate::core::MaterialId,
) {
    world.add_object(
        RenderObject::new(
            Transform::new(center, Quat::IDENTITY, half_extents),
            MESH_SPHERE,
            material,
        )
        .with_component(ObjectComponent::BoxCollider {
            center: [0.0; 3],
            half_extents: [1.0; 3],
        })
        .with_name(name),
    );
    colliders.push(Collider::aabb(center, half_extents, material));
}

#[cfg(test)]
fn add_detail_box(
    world: &mut World,
    name: impl Into<String>,
    center: Vec3,
    half_extents: Vec3,
    material: crate::core::MaterialId,
) {
    add_level_box(world, name, center, half_extents, material, false);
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
        let find = |names: &[&str]| {
            clips.iter().position(|clip| {
                clip.name.rsplit('|').next().is_some_and(|suffix| {
                    names.iter().any(|name| suffix.eq_ignore_ascii_case(name))
                })
            })
        };
        let idle = find(&["Idle", "parado"]).or_else(|| (!clips.is_empty()).then_some(0));

        Self {
            idle,
            walk: find(&["Walk", "andar"]).or(idle),
            run: find(&["Run", "correr"]),
            idle_gun: find(&["Idle_Gun"]),
            idle_shoot: find(&["Idle_Shoot"]),
            jump: find(&["Jump", "pular"]),
            jump_idle: find(&["Jump_Idle"]),
            jump_land: find(&["Jump_Land"]),
            duck: find(&["Duck"]),
            hit_react: find(&["HitReact"]),
            no: find(&["No"]),
            punch: find(&["Punch"]),
            run_gun: find(&["Run_Gun"]),
            run_shoot: find(&["Run_Shoot"]),
            walk_gun: find(&["Walk_Gun"]),
            wave: find(&["Wave", "acenar"]),
            yes: find(&["Yes"]),
            death: find(&["Death"]),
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
        jumping: bool,
    ) -> Option<usize> {
        if airborne && jumping {
            return self.jump_idle.or(self.idle);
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
        if airborne {
            return self.idle;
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
    player_half_extents: Vec3,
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
    jumping: bool,
    moving: bool,
    running: bool,
    accumulator: f32,
    jump_requested: bool,
    spawn_requested: bool,
    spawned_cube_count: u32,
    colliders: Vec<Collider>,
}

impl GameplayDemo {
    #[cfg(test)]
    pub(super) fn create(world: &mut World) -> Result<Self, String> {
        Self::create_procedural(world)
    }

    pub(super) fn from_loaded_scene(world: &mut World) -> Result<Self, String> {
        let mut player_groups = world.model_group_ids().iter().copied().filter(|group_id| {
            world
                .model_group(*group_id)
                .is_some_and(|group| group.name == GAMEPLAY_PLAYER_GROUP_NAME)
        });
        let player_group = player_groups.next().ok_or_else(|| {
            format!("Gameplay scene is missing the '{GAMEPLAY_PLAYER_GROUP_NAME}' model group")
        })?;
        if player_groups.next().is_some() {
            return Err(format!(
                "Gameplay scene contains more than one '{GAMEPLAY_PLAYER_GROUP_NAME}' model group"
            ));
        }
        let player_half_extents = player_half_extents_from_group(world, player_group)?;
        let spawn_position = world
            .model_group(player_group)
            .ok_or_else(|| "Gameplay character model group no longer exists".to_owned())?
            .transform
            .position;
        let player = world.add_object(
            RenderObject::new(
                Transform::new(
                    spawn_position + Vec3::Y * player_half_extents.y,
                    Quat::IDENTITY,
                    Vec3::new(0.8, 1.0, 0.8),
                ),
                MESH_CUBE,
                MATERIAL_RED_SHINY,
            )
            .with_name("Player"),
        );
        let colliders = world.physics_colliders_excluding_group(player_group)?;
        let mut demo = Self::from_player_and_colliders(player, colliders);
        demo.player_half_extents = player_half_extents;
        demo.player_group = Some(player_group);
        demo.feet = spawn_position;
        demo.previous_feet = spawn_position;
        demo.attach_player_model(world, player_group)?;
        Ok(demo)
    }

    #[cfg(test)]
    fn create_procedural(world: &mut World) -> Result<Self, String> {
        let mut colliders = Vec::new();
        world.add_object(
            RenderObject::new(
                Transform::new(
                    Vec3::new(0.0, 0.0, GROUND_CENTER_Z),
                    Quat::IDENTITY,
                    Vec3::new(1.0, 1.0, GROUND_Z_SCALE),
                ),
                MESH_PLANE,
                MATERIAL_DEFAULT,
            )
            .with_name("Training yard ground")
            .with_component(ObjectComponent::BoxCollider {
                center: [0.0, -0.01, 0.0],
                half_extents: [GROUND_PLANE_HALF_SIZE, 0.01, GROUND_PLANE_HALF_SIZE],
            }),
        );
        colliders.push(Collider::aabb(
            Vec3::new(0.0, -0.01, GROUND_CENTER_Z),
            Vec3::new(
                GROUND_PLANE_HALF_SIZE,
                0.01,
                GROUND_PLANE_HALF_SIZE * GROUND_Z_SCALE,
            ),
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

        for side in [-1.0, 1.0] {
            add_solid_box(
                world,
                &mut colliders,
                "Perimeter wall",
                Vec3::new(side * 8.6, 1.5, -8.0),
                Vec3::new(0.25, 1.5, 14.0),
                MATERIAL_DEFAULT,
            );
        }
        add_solid_box(
            world,
            &mut colliders,
            "Rear perimeter wall",
            Vec3::new(0.0, 1.5, -22.0),
            Vec3::new(8.6, 1.5, 0.25),
            MATERIAL_DEFAULT,
        );

        for side in [-1.0, 1.0] {
            add_solid_box(
                world,
                &mut colliders,
                "Gate pillar",
                Vec3::new(side * 3.2, 1.8, -1.8),
                Vec3::new(0.28, 1.8, 0.3),
                MATERIAL_CHROME,
            );
            add_solid_box(
                world,
                &mut colliders,
                "Gate pillar cap",
                Vec3::new(side * 3.2, 3.7, -1.8),
                Vec3::new(0.45, 0.12, 0.45),
                MATERIAL_GOLD,
            );
        }
        add_solid_box(
            world,
            &mut colliders,
            "Gate lintel",
            Vec3::new(0.0, 3.32, -1.8),
            Vec3::new(3.2, 0.22, 0.34),
            MATERIAL_CHROME,
        );

        add_solid_box(
            world,
            &mut colliders,
            "Upper plaza",
            Vec3::new(0.0, 0.6, -10.0),
            Vec3::new(5.2, 0.6, 3.0),
            MATERIAL_SILVER,
        );
        add_solid_box(
            world,
            &mut colliders,
            "East lookout",
            Vec3::new(6.6, 0.6, -10.0),
            Vec3::new(1.4, 0.6, 3.0),
            MATERIAL_DEFAULT,
        );
        for index in 0..8 {
            let rise = 0.15 * (index + 1) as f32;
            let center_y = rise * 0.5;
            let center_z = -3.4 - index as f32 * 0.48;
            add_solid_box(
                world,
                &mut colliders,
                format!("Main stair {}", index + 1),
                Vec3::new(0.0, center_y, center_z),
                Vec3::new(2.2, center_y, 0.24),
                MATERIAL_CHROME,
            );
            add_detail_box(
                world,
                "Main stair nosing",
                Vec3::new(0.0, rise + 0.012, center_z + 0.22),
                Vec3::new(2.12, 0.012, 0.045),
                MATERIAL_GOLD,
            );
            for side in [-1.0, 1.0] {
                add_solid_box(
                    world,
                    &mut colliders,
                    "Stair curb",
                    Vec3::new(side * 2.32, rise + 0.12, center_z),
                    Vec3::new(0.12, 0.12, 0.24),
                    MATERIAL_GOLD,
                );
            }
        }

        for index in 0..8 {
            let rise = 0.15 * (index + 1) as f32;
            let center_y = rise * 0.5;
            let center_z = -3.4 - index as f32 * 0.48;
            add_solid_box(
                world,
                &mut colliders,
                format!("Lookout stair {}", index + 1),
                Vec3::new(6.6, center_y, center_z),
                Vec3::new(1.15, center_y, 0.24),
                MATERIAL_SILVER,
            );
            add_detail_box(
                world,
                "Lookout stair nosing",
                Vec3::new(6.6, rise + 0.012, center_z + 0.22),
                Vec3::new(1.08, 0.012, 0.045),
                MATERIAL_GOLD,
            );
        }

        for side in [-1.0, 1.0] {
            add_solid_box(
                world,
                &mut colliders,
                "Upper plaza column",
                Vec3::new(side * 4.35, 1.75, -10.0),
                Vec3::new(0.28, 1.15, 0.28),
                MATERIAL_CHROME,
            );
            add_solid_box(
                world,
                &mut colliders,
                "Upper plaza column capital",
                Vec3::new(side * 4.35, 2.98, -10.0),
                Vec3::splat(0.42),
                MATERIAL_GOLD,
            );
        }

        add_solid_box(
            world,
            &mut colliders,
            "Relay beacon pedestal",
            Vec3::new(0.0, 1.47, -12.0),
            Vec3::new(0.5, 0.27, 0.5),
            MATERIAL_CHROME,
        );
        colliders.push(Collider::sphere(
            Vec3::new(0.0, 2.12, -12.0),
            0.84,
            MATERIAL_GOLD,
        ));
        world.add_object(
            RenderObject::new(
                Transform::new(
                    Vec3::new(0.0, 2.12, -12.0),
                    Quat::IDENTITY,
                    Vec3::splat(0.84),
                ),
                MESH_SPHERE,
                MATERIAL_GOLD,
            )
            .with_component(ObjectComponent::SphereCollider {
                center: [0.0; 3],
                radius: 1.0,
            })
            .with_name("Relay beacon"),
        );

        for (index, (x, z)) in [(-5.4, -2.5), (5.4, -2.5), (-5.1, -6.0), (5.1, -6.0)]
            .into_iter()
            .enumerate()
        {
            add_solid_dome(
                world,
                &mut colliders,
                format!("Bunker mound {}", index + 1),
                Vec3::new(x, 0.48, z),
                Vec3::new(0.8, 0.48, 0.7),
                if index % 2 == 0 {
                    MATERIAL_DEFAULT
                } else {
                    MATERIAL_CHROME
                },
            );
        }

        for side in [-1.0, 1.0] {
            for z in [-3.0, -15.0] {
                let lamp_center = Vec3::new(side * 7.4, 2.85, z);
                add_solid_box(
                    world,
                    &mut colliders,
                    "Yard lamp column",
                    Vec3::new(side * 7.4, 1.35, z),
                    Vec3::new(0.18, 1.35, 0.18),
                    MATERIAL_CHROME,
                );
                colliders.push(Collider::sphere(lamp_center, 0.42, MATERIAL_GOLD));
                world.add_object(
                    RenderObject::new(
                        Transform::new(lamp_center, Quat::IDENTITY, Vec3::splat(0.42)),
                        MESH_SPHERE,
                        MATERIAL_GOLD,
                    )
                    .with_component(ObjectComponent::SphereCollider {
                        center: [0.0; 3],
                        radius: 1.0,
                    })
                    .with_name("Yard lamp"),
                );
            }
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

        let mut pink_light = LocalLight::point("Lookout", [6.5, 3.5, -10.0]);
        pink_light.color = [1.0, 0.08, 0.45];
        pink_light.intensity = 24.0;
        pink_light.range = 10.0;
        world.add_local_light(pink_light)?;

        let scene_colliders = world.physics_colliders()?;
        if scene_colliders != colliders {
            return Err(
                "Gameplay demo collider components do not match its level geometry".to_owned(),
            );
        }

        Ok(Self::from_player_and_colliders(player, scene_colliders))
    }

    fn from_player_and_colliders(player: ObjectId, colliders: Vec<Collider>) -> Self {
        Self {
            player,
            player_group: None,
            player_half_extents: PLAYER_HALF_EXTENTS,
            feet: Vec3::ZERO,
            previous_feet: Vec3::ZERO,
            facing: Vec3::NEG_Z,
            camera_yaw: -std::f32::consts::FRAC_PI_2,
            camera_pitch: -0.5,
            animations: CharacterAnimations::default(),
            weapon_mode: false,
            pending_action: None,
            active_action_clip: None,
            landing_animation_requested: false,
            action_locks_movement: false,
            velocity: Vec3::ZERO,
            grounded: true,
            jumping: false,
            moving: false,
            running: false,
            accumulator: 0.0,
            jump_requested: false,
            spawn_requested: false,
            spawned_cube_count: 0,
            colliders,
        }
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

    pub(super) fn handle_action(&mut self, action: GameplayAction) {
        match action {
            GameplayAction::WeaponMode => {
                self.weapon_mode = !self.weapon_mode;
            }
            GameplayAction::Jump => self.request_jump(),
            GameplayAction::Interact => self.request_spawn(),
            GameplayAction::Duck
            | GameplayAction::HitReact
            | GameplayAction::Shoot
            | GameplayAction::Punch
            | GameplayAction::Death
            | GameplayAction::Wave
            | GameplayAction::Yes
            | GameplayAction::No => {
                if !self.grounded {
                    return;
                }
                let character_action = match action {
                    GameplayAction::Duck => CharacterAction::Duck,
                    GameplayAction::HitReact => CharacterAction::HitReact,
                    GameplayAction::Shoot => CharacterAction::Shoot,
                    GameplayAction::Punch => CharacterAction::Punch,
                    GameplayAction::Death => CharacterAction::Death,
                    GameplayAction::Wave => CharacterAction::Wave,
                    GameplayAction::Yes => CharacterAction::Yes,
                    GameplayAction::No => CharacterAction::No,
                    _ => unreachable!("character action branch"),
                };
                self.pending_action = Some(character_action);
                self.action_locks_movement = self.grounded
                    && character_action.locks_movement()
                    && self
                        .animations
                        .action_clip(character_action, self.moving)
                        .is_some();
            }
            GameplayAction::MoveForward
            | GameplayAction::MoveBackward
            | GameplayAction::MoveLeft
            | GameplayAction::MoveRight
            | GameplayAction::Sprint => {}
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
        let center = feet + Vec3::Y * self.player_half_extents.y;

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
            .with_component(ObjectComponent::BoxCollider {
                center: [0.0; 3],
                half_extents: [0.5; 3],
            })
            .with_name(format!("Spawned cube {}", self.spawned_cube_count + 1)),
        );
        self.colliders = match self.player_group {
            Some(player_group) => world.physics_colliders_excluding_group(player_group),
            None => world.physics_colliders(),
        }
        .expect("spawned cube has a valid box collider");
        self.spawned_cube_count += 1;
    }

    fn fixed_update(&mut self, input: &Input) {
        let forward = Vec3::new(self.camera_yaw.cos(), 0.0, self.camera_yaw.sin());
        let right = forward.cross(Vec3::Y).normalize_or_zero();
        let mut direction = Vec3::ZERO;
        if input.is_action_pressed(GameplayAction::MoveForward) {
            direction += forward;
        }
        if input.is_action_pressed(GameplayAction::MoveBackward) {
            direction -= forward;
        }
        if input.is_action_pressed(GameplayAction::MoveLeft) {
            direction -= right;
        }
        if input.is_action_pressed(GameplayAction::MoveRight) {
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

        self.running = input.is_action_pressed(GameplayAction::Sprint);
        let speed = if self.running { RUN_SPEED } else { WALK_SPEED };
        let physics_step = step_character(
            CharacterPhysicsState {
                feet: self.feet,
                velocity: self.velocity,
                grounded: self.grounded,
            },
            self.jump_requested,
            direction * speed,
            FIXED_STEP,
            CharacterPhysicsConfig {
                jump_speed: JUMP_SPEED,
                gravity: GRAVITY,
                height: self.player_half_extents.y * 2.0,
                half_width: self.player_half_extents.x,
                half_depth: self.player_half_extents.z,
                step_height: PLAYER_STEP_HEIGHT,
                head_skin: HEAD_SKIN,
            },
            &self.colliders,
        );
        if self.jump_requested && physics_step.was_grounded {
            self.landing_animation_requested = false;
            self.pending_action = Some(CharacterAction::Jump);
            self.jumping = !physics_step.grounded;
        }
        self.jump_requested = false;
        self.velocity = physics_step.velocity;
        self.grounded = physics_step.grounded;
        if !physics_step.was_grounded && physics_step.grounded {
            self.jumping = false;
        }
        let feet = physics_step.feet;

        if !physics_step.was_grounded && physics_step.grounded && !self.landing_animation_requested
        {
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
        time_to_landing(
            feet,
            self.velocity,
            GRAVITY,
            &self.colliders,
            self.player_half_extents.x,
            self.player_half_extents.z,
        )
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
            self.jumping,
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

    #[cfg(test)]
    fn center(&self) -> Vec3 {
        self.feet + Vec3::Y * self.player_half_extents.y
    }

    #[cfg(test)]
    fn teleport(&mut self, feet: Vec3) {
        self.feet = feet;
        self.previous_feet = feet;
        self.velocity = Vec3::ZERO;
    }
}

impl FrameSimulation for GameplayDemo {
    fn update(&mut self, world: &mut World, input: &Input, dt: f32) -> Option<Vec3> {
        GameplayDemo::update(self, world, input, dt)
    }

    fn handle_action(&mut self, action: GameplayAction) {
        GameplayDemo::handle_action(self, action);
    }

    fn attach_player_model(
        &mut self,
        world: &mut World,
        group_id: ModelGroupId,
    ) -> Result<(), String> {
        GameplayDemo::attach_player_model(self, world, group_id)
    }

    fn update_camera(&mut self, camera: &mut crate::camera::Camera, target: Vec3, input: &Input) {
        GameplayDemo::update_camera(self, camera, target, input);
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

    fn add_gameplay_character_group(world: &mut World) {
        let model_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets")
            .join("models")
            .join("Scitizia")
            .join("lu.glb");
        let crate::asset::ParsedAsset::Gltf(model) =
            crate::asset::parse_asset(&model_path).unwrap()
        else {
            panic!("gameplay character must be a glTF asset");
        };
        let group = world.add_model_group(
            GAMEPLAY_PLAYER_GROUP_NAME,
            model_path.clone(),
            Transform::new(
                Vec3::ZERO,
                Quat::from_rotation_y(std::f32::consts::PI),
                Vec3::ONE,
            ),
        );
        world
            .set_model_group_components(
                group,
                vec![ObjectComponent::CapsuleCollider {
                    center: [0.0, PLAYER_HALF_EXTENTS.y, 0.0],
                    radius: PLAYER_HALF_EXTENTS.x,
                    half_height: PLAYER_HALF_EXTENTS.y - PLAYER_HALF_EXTENTS.x,
                }],
            )
            .expect("gameplay character capsule is valid");
        for instance_index in 0..model.instance_count() {
            let object = RenderObject::new(Transform::default(), MESH_CUBE, MATERIAL_DEFAULT)
                .with_name(format!("Gameplay Character part {instance_index}"))
                .with_asset_source(model_path.clone(), instance_index);
            world
                .add_group_object(group, object)
                .expect("asset group accepts its glTF primitives");
        }
    }

    fn normalize_asset_paths(file: &mut crate::scene::SceneFile, scene_path: &std::path::Path) {
        let scene_directory = scene_path.parent().unwrap();
        let canonicalize = |path: &mut String| {
            *path = crate::scene::serialization::resolve_asset_path(path, scene_directory)
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned();
        };
        for group in &mut file.groups {
            if let Some(path) = &mut group.path {
                canonicalize(path);
            }
        }
        for object in &mut file.objects {
            if let crate::scene::SceneObjectSource::Asset { path, .. } = &mut object.source {
                canonicalize(path);
            }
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
        assert!(camera.eye.y > target.y);
        assert!(camera.eye.y < target.y + CAMERA_DISTANCE * 0.6);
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

        for _ in 0..90 {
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
    fn gate_lintel_blocks_a_jump_through_its_beam() {
        let mut world = World::new();
        let mut demo = GameplayDemo::create(&mut world).unwrap();
        demo.teleport(Vec3::new(0.0, 0.0, -1.8));
        demo.request_jump();

        let mut highest_feet = 0.0_f32;
        for _ in 0..90 {
            demo.update(&mut world, &Input::new(), FIXED_STEP);
            highest_feet = highest_feet.max(demo.feet.y);
        }

        assert!(highest_feet < 1.41);
        assert!(demo.grounded);
    }

    #[test]
    fn player_stops_at_a_block() {
        let mut world = World::new();
        let mut demo = GameplayDemo::create(&mut world).unwrap();
        demo.teleport(Vec3::new(5.4, 0.0, 0.0));
        let mut input = Input::new();
        input.process_key(KeyCode::KeyW, true);

        for _ in 0..10 {
            demo.update(&mut world, &input, 0.1);
        }

        assert!(demo.feet.z < 0.0);
        assert!(demo.feet.z > -2.0);
        assert!(!demo.moving);
    }

    #[test]
    fn packaged_training_yard_matches_procedural_layout() {
        let scene_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets")
            .join("scenes")
            .join("training_yard.bse-scene");
        let mut loaded = crate::scene::load_scene(&scene_path).unwrap();

        let mut expected_world = World::new();
        let demo = GameplayDemo::create_procedural(&mut expected_world).unwrap();
        expected_world.remove_object(demo.player).unwrap();
        add_gameplay_character_group(&mut expected_world);
        let mut expected_file =
            crate::scene::SceneFile::from_world(&expected_world, &scene_path).unwrap();
        normalize_asset_paths(&mut expected_file, &scene_path);
        normalize_asset_paths(&mut loaded.file, &scene_path);

        assert_eq!(
            serde_json::to_value(expected_file).unwrap(),
            serde_json::to_value(loaded.file).unwrap()
        );
    }

    #[test]
    fn training_yard_scene_contains_gameplay_character_asset() {
        let scene_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets")
            .join("scenes")
            .join("training_yard.bse-scene");
        let loaded = crate::scene::load_scene(&scene_path).unwrap();
        let player_group_index = loaded
            .file
            .groups
            .iter()
            .position(|group| group.name == GAMEPLAY_PLAYER_GROUP_NAME)
            .expect("training yard contains its gameplay character group");
        let crate::asset::ParsedAsset::Gltf(model) = loaded.assets.values().next().unwrap() else {
            panic!("gameplay character scene reference is a glTF asset");
        };
        let character_objects = loaded
            .file
            .objects
            .iter()
            .filter(|object| object.model_group == Some(player_group_index))
            .count();

        assert_eq!(loaded.assets.len(), 1);
        assert_eq!(character_objects, model.instance_count());
    }

    #[test]
    fn gameplay_controller_uses_the_scene_character_and_spawn_position() {
        let mut world = World::new();
        let spawn = Vec3::new(1.5, 0.0, -0.75);
        let player_group = world.add_empty_node(
            GAMEPLAY_PLAYER_GROUP_NAME,
            Transform::from_translation(spawn),
        );
        world
            .set_model_group_components(
                player_group,
                vec![ObjectComponent::CapsuleCollider {
                    center: [0.0, 1.1, 0.0],
                    radius: 0.45,
                    half_height: 0.65,
                }],
            )
            .unwrap();
        let group = world.model_group_mut(player_group).unwrap();
        group.animation_clips = vec![ModelAnimationClip {
            name: "Idle".to_owned(),
            duration: 1.0,
        }];
        group.animation = Some(ModelAnimationPlayback::default());

        let demo = GameplayDemo::from_loaded_scene(&mut world).unwrap();

        assert_eq!(demo.feet, spawn);
        assert!((demo.player_half_extents - Vec3::new(0.45, 1.1, 0.45)).length() < 1e-5);
        assert_eq!(demo.player_group, Some(player_group));
        assert!(demo.colliders.is_empty());
        assert!(world.get_object(demo.player).is_none());
        let group = world.model_group(player_group).unwrap();
        assert_eq!(group.transform.position, spawn);
        assert!(group.animation.unwrap().playing);
    }

    #[test]
    fn gameplay_controller_requires_a_scene_capsule_collider() {
        let mut world = World::new();
        world.add_empty_node(
            GAMEPLAY_PLAYER_GROUP_NAME,
            Transform::from_translation(Vec3::ZERO),
        );

        let error = GameplayDemo::from_loaded_scene(&mut world)
            .err()
            .expect("scene without a capsule collider is rejected");

        assert!(error.contains("exactly one CapsuleCollider"));
    }

    #[test]
    fn gameplay_yard_has_visible_stairs_and_matching_colliders() {
        let mut world = World::new();
        let demo = GameplayDemo::create(&mut world).unwrap();

        let main_stairs = world
            .objects()
            .iter()
            .filter(|object| {
                object
                    .name
                    .strip_prefix("Main stair ")
                    .is_some_and(|suffix| suffix.parse::<usize>().is_ok())
            })
            .count();
        let lookout_stairs = world
            .objects()
            .iter()
            .filter(|object| {
                object
                    .name
                    .strip_prefix("Lookout stair ")
                    .is_some_and(|suffix| suffix.parse::<usize>().is_ok())
            })
            .count();
        let bunker_mounds = world
            .objects()
            .iter()
            .filter(|object| {
                object.name.starts_with("Bunker mound ") && object.mesh_id == MESH_SPHERE
            })
            .count();

        assert_eq!(main_stairs, 8);
        assert_eq!(lookout_stairs, 8);
        assert_eq!(bunker_mounds, 4);
        let ground = world
            .objects()
            .iter()
            .find(|object| object.name == "Training yard ground")
            .expect("gameplay yard includes its ground plane");
        let ground_half_length = GROUND_PLANE_HALF_SIZE * ground.transform.scale.z;
        assert!(ground.transform.position.z - ground_half_length <= -22.25);
        assert!(ground.transform.position.z + ground_half_length >= 6.0);
        assert!(demo.colliders.iter().any(|collider| {
            collider.center.x == 0.0
                && collider.center.z == -3.4
                && (collider.top() - 0.15).abs() < f32::EPSILON
        }));
        assert!(demo.colliders.iter().any(|collider| {
            collider.center.x == 6.6
                && collider.center.z == -3.4
                && (collider.top() - 0.15).abs() < f32::EPSILON
        }));
    }

    #[test]
    fn gameplay_yard_large_details_have_matching_colliders() {
        let mut world = World::new();
        let demo = GameplayDemo::create(&mut world).unwrap();

        assert!(demo.colliders.iter().any(|collider| {
            collider.center == Vec3::new(4.35, 2.98, -10.0)
                && collider.half_extents == Vec3::splat(0.42)
        }));
        assert!(demo.colliders.iter().any(|collider| {
            collider.center == Vec3::new(-4.35, 2.98, -10.0)
                && collider.half_extents == Vec3::splat(0.42)
        }));
        assert!(demo.colliders.iter().any(|collider| {
            collider.center == Vec3::new(3.2, 3.7, -1.8)
                && collider.half_extents == Vec3::new(0.45, 0.12, 0.45)
        }));
        assert!(demo.colliders.iter().any(|collider| {
            collider.center == Vec3::new(0.0, 2.12, -12.0)
                && collider.half_extents == Vec3::splat(0.84)
                && collider.shape == crate::physics::ColliderShape::Sphere { radius: 0.84 }
        }));
        assert!(demo.colliders.iter().any(|collider| {
            collider.center == Vec3::new(7.4, 2.85, -3.0)
                && collider.half_extents == Vec3::splat(0.42)
                && collider.shape == crate::physics::ColliderShape::Sphere { radius: 0.42 }
        }));
        assert!(crate::physics::blocked(
            Vec3::new(5.0, 1.2, -10.0),
            &demo.colliders,
            PLAYER_HALF_EXTENTS.x,
            PLAYER_HALF_EXTENTS.z,
            PLAYER_HALF_EXTENTS.y * 2.0,
        ));
    }

    #[test]
    fn adjacent_plazas_and_top_stairs_meet_without_overlapping() {
        let mut world = World::new();
        GameplayDemo::create(&mut world).unwrap();
        let object = |name: &str| {
            world
                .objects()
                .iter()
                .find(|object| object.name == name)
                .unwrap()
        };
        let upper_plaza = object("Upper plaza");
        let east_lookout = object("East lookout");
        let upper_plaza_right =
            upper_plaza.transform.position.x + upper_plaza.transform.scale.x * 0.5;
        let east_lookout_left =
            east_lookout.transform.position.x - east_lookout.transform.scale.x * 0.5;
        assert!((upper_plaza_right - east_lookout_left).abs() < 1e-5);

        for (stairs_name, platform_name) in [
            ("Main stair 8", "Upper plaza"),
            ("Lookout stair 8", "East lookout"),
        ] {
            let stairs = object(stairs_name);
            let platform = object(platform_name);
            let stairs_far_edge = stairs.transform.position.z - stairs.transform.scale.z * 0.5;
            let platform_front_edge =
                platform.transform.position.z + platform.transform.scale.z * 0.5;
            assert!((stairs_far_edge - platform_front_edge).abs() < 1e-5);
        }
    }

    #[test]
    fn player_walks_up_the_main_stairs_to_the_upper_plaza() {
        let mut world = World::new();
        let mut demo = GameplayDemo::create(&mut world).unwrap();
        let mut input = Input::new();
        input.process_key(KeyCode::KeyW, true);

        for _ in 0..105 {
            demo.update(&mut world, &input, FIXED_STEP);
        }

        assert!(demo.feet.z < -5.0);
        assert!((demo.feet.y - 1.2).abs() < f32::EPSILON);
        assert!(demo.grounded);
    }

    #[test]
    fn player_can_reach_the_east_lookout_by_its_stairs() {
        let mut world = World::new();
        let mut demo = GameplayDemo::create(&mut world).unwrap();
        demo.teleport(Vec3::new(6.6, 0.0, 0.0));
        let mut input = Input::new();
        input.process_key(KeyCode::KeyW, true);

        for _ in 0..110 {
            demo.update(&mut world, &input, FIXED_STEP);
        }

        assert!(demo.feet.z < -6.5);
        assert!((demo.feet.y - 1.2).abs() < f32::EPSILON);
        assert!(demo.grounded);
    }

    #[test]
    fn player_stays_on_top_of_upper_plaza() {
        let mut world = World::new();
        let mut demo = GameplayDemo::create(&mut world).unwrap();
        demo.teleport(Vec3::new(0.0, 2.0, -10.0));
        demo.grounded = false;

        for _ in 0..120 {
            demo.update(&mut world, &Input::new(), FIXED_STEP);
        }

        assert_eq!(demo.feet.y, 1.2);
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

        demo.handle_action(GameplayAction::Punch);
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
    fn jump_animation_advances_on_the_takeoff_frame() {
        let mut world = World::new();
        let mut demo = GameplayDemo::create(&mut world).unwrap();
        let group = world.add_empty_node("Player", Transform::default());
        let clips = ["Idle", "Jump"]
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

        let mut engine = crate::engine::Engine::new(world, test_camera());
        engine.set_frame_simulation(Box::new(demo));
        engine.handle_frame_action(GameplayAction::Jump);
        engine.enter_play_mode();
        engine.tick_with_input(0.1, &Input::new());

        let playback = engine
            .world()
            .model_group(group)
            .unwrap()
            .animation
            .unwrap();
        assert_eq!(playback.clip_index, 1);
        assert!(playback.time > 0.05);
    }

    #[test]
    fn walking_down_a_stair_does_not_play_the_jump_clip() {
        let mut world = World::new();
        let mut demo = GameplayDemo::create(&mut world).unwrap();
        let group = world.add_empty_node("Player", Transform::default());
        let clips = ["Idle", "Walk", "Jump"]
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
        demo.teleport(Vec3::new(0.0, 0.3, -3.88));
        let mut input = Input::new();
        input.process_key(KeyCode::KeyS, true);

        let mut saw_airborne_frame = false;
        for _ in 0..30 {
            demo.update(&mut world, &input, FIXED_STEP);
            if !demo.grounded {
                saw_airborne_frame = true;
                let playback = world.model_group(group).unwrap().animation.unwrap();
                assert_eq!(playback.clip_index, 1);
            }
        }

        assert!(saw_airborne_frame);
        assert!(demo.grounded);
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
                demo.handle_action(GameplayAction::Punch);
                requested_action_in_air = true;
            }
            if !demo.grounded
                && demo.landing_animation_requested
                && !requested_action_before_landing
            {
                demo.handle_action(GameplayAction::Punch);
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

    #[test]
    fn scitizia_character_asset_imports_with_gameplay_clips() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets")
            .join("models")
            .join("Scitizia")
            .join("lu.glb");
        let parsed = crate::asset::gltf::GltfModelData::load(&path).unwrap();
        assert_eq!(parsed.images.len(), 1);
        assert!(!parsed.primitives.is_empty());
        let mut loaded = parsed.into_loaded(0, 0).unwrap();

        assert_eq!(loaded.animations.len(), 10);
        let clips = loaded
            .animations
            .iter()
            .map(|clip| ModelAnimationClip {
                name: clip.name.clone(),
                duration: clip.duration,
            })
            .collect::<Vec<_>>();
        let animations = CharacterAnimations::from_clips(&clips);
        let jump_duration = clips[animations.jump.unwrap()].duration;
        let physics_flight_duration = 2.0 * JUMP_SPEED / GRAVITY;
        assert!((jump_duration - physics_flight_duration).abs() < 0.02);

        let walk_index = animations.walk.unwrap();
        let bind_pose = loaded
            .instances
            .iter()
            .find(|instance| !instance.skin_matrices.is_empty())
            .unwrap()
            .skin_matrices
            .clone();
        assert_eq!(bind_pose.len(), 19);
        let mut sampled_instances = Vec::new();
        loaded
            .sample_animation_with_nodes_into(
                walk_index,
                clips[walk_index].duration * 0.25,
                &mut sampled_instances,
                &mut Vec::new(),
            )
            .unwrap();
        let sampled_pose = sampled_instances
            .iter()
            .find(|instance| !instance.skin_matrices.is_empty())
            .unwrap();
        assert!(
            sampled_pose
                .skin_matrices
                .iter()
                .zip(&bind_pose)
                .any(|(sampled, bind)| !sampled.abs_diff_eq(*bind, 1e-4))
        );

        for (index, expected_name) in [
            (animations.idle, "parado"),
            (animations.walk, "andar"),
            (animations.run, "correr"),
            (animations.jump, "pular"),
            (animations.wave, "acenar"),
        ] {
            assert_eq!(
                index.map(|index| clips[index].name.as_str()),
                Some(expected_name)
            );
        }
    }
}
