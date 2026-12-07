use glam::Vec3;

use crate::core::MaterialId;

#[derive(Clone, Copy, Debug)]
pub struct Collider {
    pub center: Vec3,
    pub half_extents: Vec3,
    pub material: MaterialId,
}

impl Collider {
    pub fn top(&self) -> f32 {
        self.center.y + self.half_extents.y
    }

    pub fn bottom(&self) -> f32 {
        self.center.y - self.half_extents.y
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CharacterPhysicsStep {
    pub feet: Vec3,
    pub velocity: Vec3,
    pub grounded: bool,
    pub moving: bool,
    pub was_grounded: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CharacterPhysicsState {
    pub feet: Vec3,
    pub velocity: Vec3,
    pub grounded: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CharacterPhysicsConfig {
    pub jump_speed: f32,
    pub gravity: f32,
    pub height: f32,
    pub half_width: f32,
    pub half_depth: f32,
    pub head_skin: f32,
}

pub fn overlaps_xz(feet: Vec3, collider: &Collider, half_width: f32, half_depth: f32) -> bool {
    (feet.x - collider.center.x).abs() < half_width + collider.half_extents.x
        && (feet.z - collider.center.z).abs() < half_depth + collider.half_extents.z
}

pub fn blocked(
    feet: Vec3,
    colliders: &[Collider],
    half_width: f32,
    half_depth: f32,
    height: f32,
) -> bool {
    colliders.iter().any(|collider| {
        feet.y < collider.top()
            && feet.y + height > collider.bottom()
            && overlaps_xz(feet, collider, half_width, half_depth)
    })
}

pub fn step_character(
    state: CharacterPhysicsState,
    jump_requested: bool,
    horizontal_velocity: Vec3,
    fixed_step: f32,
    config: CharacterPhysicsConfig,
    colliders: &[Collider],
) -> CharacterPhysicsStep {
    let was_grounded = state.grounded;
    let mut feet = state.feet;
    let mut velocity = state.velocity;
    velocity.x = horizontal_velocity.x;
    velocity.z = horizontal_velocity.z;

    if jump_requested && state.grounded {
        velocity.y = config.jump_speed;
    }
    velocity.y -= config.gravity * fixed_step;

    let try_x = Vec3::new(feet.x + velocity.x * fixed_step, feet.y, feet.z);
    if !blocked(
        try_x,
        colliders,
        config.half_width,
        config.half_depth,
        config.height,
    ) {
        feet.x = try_x.x;
    }
    let try_z = Vec3::new(feet.x, feet.y, feet.z + velocity.z * fixed_step);
    if !blocked(
        try_z,
        colliders,
        config.half_width,
        config.half_depth,
        config.height,
    ) {
        feet.z = try_z.z;
    }

    let next_y = feet.y + velocity.y * fixed_step;
    let grounded = if velocity.y <= 0.0 {
        let floor = colliders
            .iter()
            .filter(|collider| overlaps_xz(feet, collider, config.half_width, config.half_depth))
            .map(Collider::top)
            .filter(|top| *top <= feet.y && *top >= next_y)
            .fold(0.0_f32, f32::max);
        if next_y <= floor {
            feet.y = floor;
            velocity.y = 0.0;
            true
        } else {
            feet.y = next_y;
            false
        }
    } else {
        let head = feet.y + config.height;
        let ceiling = colliders
            .iter()
            .filter(|collider| overlaps_xz(feet, collider, config.half_width, config.half_depth))
            .map(Collider::bottom)
            .filter(|bottom| *bottom >= head && *bottom <= next_y + config.height)
            .fold(f32::INFINITY, f32::min);
        if ceiling.is_finite() {
            feet.y = ceiling - config.height - config.head_skin;
            velocity.y = 0.0;
        } else {
            feet.y = next_y;
        }
        false
    };

    CharacterPhysicsStep {
        feet,
        velocity,
        grounded,
        moving: false,
        was_grounded,
    }
}

pub fn time_to_landing(
    feet: Vec3,
    velocity: Vec3,
    gravity: f32,
    colliders: &[Collider],
    half_width: f32,
    half_depth: f32,
) -> Option<f32> {
    let time_to_height = |height: f32| {
        let distance = feet.y - height;
        if distance < 0.0 {
            return None;
        }
        let discriminant = velocity.y * velocity.y + 2.0 * gravity * distance;
        let time = (velocity.y + discriminant.sqrt()) / gravity;
        (time.is_finite() && time >= 0.0).then_some(time)
    };

    let mut earliest = time_to_height(0.0);
    for collider in colliders {
        let Some(time) = time_to_height(collider.top()) else {
            continue;
        };
        let predicted_feet = feet + Vec3::new(velocity.x, 0.0, velocity.z) * time;
        if overlaps_xz(predicted_feet, collider, half_width, half_depth)
            && earliest.is_none_or(|current| time < current)
        {
            earliest = Some(time);
        }
    }
    earliest
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::MATERIAL_DEFAULT;

    fn block(center: Vec3, half_extents: Vec3) -> Collider {
        Collider {
            center,
            half_extents,
            material: MATERIAL_DEFAULT,
        }
    }

    fn config() -> CharacterPhysicsConfig {
        CharacterPhysicsConfig {
            jump_speed: 7.0,
            gravity: 18.0,
            height: 1.7,
            half_width: 0.35,
            half_depth: 0.35,
            head_skin: 1e-4,
        }
    }

    #[test]
    fn character_walks_and_stops_at_a_wall() {
        let wall = block(Vec3::new(1.0, 0.5, 0.0), Vec3::new(0.5, 0.5, 2.0));
        let mut feet = Vec3::new(0.0, 0.0, 0.0);
        let colliders = [wall];
        for _ in 0..20 {
            let step = step_character(
                CharacterPhysicsState {
                    feet,
                    velocity: Vec3::new(4.0, 0.0, 0.0),
                    grounded: true,
                },
                false,
                Vec3::new(4.0, 0.0, 0.0),
                1.0 / 60.0,
                config(),
                &colliders,
            );
            feet = step.feet;
        }
        assert!(feet.x < 0.5);
    }

    #[test]
    fn character_lands_on_the_highest_surface_below_it() {
        let low = block(Vec3::new(0.0, 0.25, 0.0), Vec3::new(1.0, 0.25, 1.0));
        let high = block(Vec3::new(0.0, 1.23, 0.0), Vec3::new(1.0, 0.75, 1.0));
        let step = step_character(
            CharacterPhysicsState {
                feet: Vec3::new(0.0, 2.0, 0.0),
                velocity: Vec3::new(0.0, -2.0, 0.0),
                grounded: false,
            },
            false,
            Vec3::ZERO,
            1.0 / 60.0,
            config(),
            &[low, high],
        );
        assert!(step.grounded);
        assert_eq!(step.feet.y, 1.98);
    }

    #[test]
    fn jump_resolves_ceiling_collision() {
        let ceiling = block(Vec3::new(0.0, 3.0, 0.0), Vec3::new(2.0, 0.25, 2.0));
        let step = step_character(
            CharacterPhysicsState {
                feet: Vec3::new(0.0, 1.0, 0.0),
                velocity: Vec3::new(0.0, 7.0, 0.0),
                grounded: true,
            },
            true,
            Vec3::ZERO,
            1.0 / 60.0,
            config(),
            &[ceiling],
        );
        assert_eq!(step.feet.y, ceiling.bottom() - 1.7 - 1e-4);
        assert_eq!(step.velocity.y, 0.0);
    }
}
