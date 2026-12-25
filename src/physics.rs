use glam::Vec3;

use crate::core::MaterialId;

const CONTACT_EPSILON: f32 = 1e-5;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ColliderShape {
    Aabb,
    Sphere { radius: f32 },
    Capsule { radius: f32, half_height: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Collider {
    pub center: Vec3,
    pub half_extents: Vec3,
    pub material: MaterialId,
    pub shape: ColliderShape,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RaycastHit {
    pub distance: f32,
    pub point: Vec3,
    pub normal: Vec3,
}

impl Collider {
    pub fn overlaps(&self, other: &Collider) -> bool {
        match (self.shape, other.shape) {
            (ColliderShape::Aabb, ColliderShape::Aabb) => (self.center - other.center)
                .abs()
                .cmple(self.half_extents + other.half_extents)
                .all(),
            (ColliderShape::Aabb, ColliderShape::Sphere { radius }) => {
                distance_squared_from_aabb(other.center, self) <= radius * radius
            }
            (ColliderShape::Sphere { radius }, ColliderShape::Aabb) => {
                distance_squared_from_aabb(self.center, other) <= radius * radius
            }
            (ColliderShape::Sphere { radius: a }, ColliderShape::Sphere { radius: b }) => {
                (self.center - other.center).length_squared() <= (a + b) * (a + b)
            }
            (ColliderShape::Capsule { radius: a, .. }, ColliderShape::Sphere { radius: b }) => {
                distance_squared_capsule_sphere(self, other.center)
                    .is_some_and(|d| d <= (a + b).powi(2))
            }
            (ColliderShape::Sphere { radius: a }, ColliderShape::Capsule { radius: b, .. }) => {
                distance_squared_capsule_sphere(other, self.center)
                    .is_some_and(|d| d <= (a + b).powi(2))
            }
            (ColliderShape::Aabb, ColliderShape::Capsule { radius, .. }) => {
                distance_squared_aabb_capsule(self, other)
                    .is_some_and(|distance| distance <= radius * radius)
            }
            (ColliderShape::Capsule { radius, .. }, ColliderShape::Aabb) => {
                distance_squared_aabb_capsule(other, self)
                    .is_some_and(|distance| distance <= radius * radius)
            }
            (
                ColliderShape::Capsule { radius: a, .. },
                ColliderShape::Capsule { radius: b, .. },
            ) => {
                distance_squared_capsule_capsule(self, other).is_some_and(|d| d <= (a + b).powi(2))
            }
        }
    }
    pub fn raycast(&self, origin: Vec3, direction: Vec3, max_distance: f32) -> Option<RaycastHit> {
        if !origin.is_finite()
            || !direction.is_finite()
            || direction.length_squared() <= f32::EPSILON
            || !max_distance.is_finite()
            || max_distance < 0.0
            || !self.is_valid()
        {
            return None;
        }
        let direction = direction.normalize();
        match self.shape {
            ColliderShape::Aabb => raycast_aabb(self, origin, direction, max_distance),
            ColliderShape::Sphere { radius } => {
                raycast_sphere(self.center, radius, origin, direction, max_distance)
            }
            ColliderShape::Capsule {
                radius,
                half_height,
            } => raycast_capsule(
                self.center,
                radius,
                half_height,
                origin,
                direction,
                max_distance,
            ),
        }
    }
    pub fn aabb(center: Vec3, half_extents: Vec3, material: MaterialId) -> Self {
        Self {
            center,
            half_extents,
            material,
            shape: ColliderShape::Aabb,
        }
    }

    pub fn sphere(center: Vec3, radius: f32, material: MaterialId) -> Self {
        Self {
            center,
            half_extents: Vec3::splat(radius),
            material,
            shape: ColliderShape::Sphere { radius },
        }
    }

    pub fn capsule(center: Vec3, radius: f32, half_height: f32, material: MaterialId) -> Self {
        Self {
            center,
            half_extents: Vec3::new(radius, radius + half_height, radius),
            material,
            shape: ColliderShape::Capsule {
                radius,
                half_height,
            },
        }
    }

    pub fn top(&self) -> f32 {
        self.center.y + self.half_extents.y
    }

    pub fn bottom(&self) -> f32 {
        self.center.y - self.half_extents.y
    }

    pub fn is_valid(&self) -> bool {
        let shape_valid = match self.shape {
            ColliderShape::Aabb => {
                self.half_extents.x >= 0.0
                    && self.half_extents.y >= 0.0
                    && self.half_extents.z >= 0.0
            }
            ColliderShape::Sphere { radius } => {
                radius.is_finite()
                    && radius > 0.0
                    && (self.half_extents - Vec3::splat(radius))
                        .abs()
                        .max_element()
                        <= f32::EPSILON
            }
            ColliderShape::Capsule {
                radius,
                half_height,
            } => {
                radius.is_finite()
                    && radius > 0.0
                    && half_height.is_finite()
                    && half_height >= 0.0
                    && (self.half_extents - Vec3::new(radius, radius + half_height, radius))
                        .abs()
                        .max_element()
                        <= f32::EPSILON
            }
        };
        self.center.is_finite() && self.half_extents.is_finite() && shape_valid
    }

    fn horizontal_distance_squared(&self, feet: Vec3, half_width: f32, half_depth: f32) -> f32 {
        let dx = ((self.center.x - feet.x).abs() - half_width).max(0.0);
        let dz = ((self.center.z - feet.z).abs() - half_depth).max(0.0);
        dx * dx + dz * dz
    }

    fn top_surface_at_capsule(&self, feet: Vec3, player_radius: f32) -> Option<f32> {
        let horizontal_distance =
            Vec3::new(self.center.x - feet.x, 0.0, self.center.z - feet.z).length();
        match self.shape {
            ColliderShape::Aabb => {
                let dx = ((feet.x - self.center.x).abs() - self.half_extents.x).max(0.0);
                let dz = ((feet.z - self.center.z).abs() - self.half_extents.z).max(0.0);
                (dx * dx + dz * dz <= player_radius * player_radius).then_some(self.top())
            }
            ColliderShape::Sphere { radius } => {
                let combined_radius = radius + player_radius;
                (horizontal_distance <= combined_radius).then(|| {
                    self.center.y
                        + (combined_radius * combined_radius
                            - horizontal_distance * horizontal_distance)
                            .sqrt()
                        - player_radius
                })
            }
            ColliderShape::Capsule {
                radius,
                half_height,
            } => {
                let combined_radius = radius + player_radius;
                (horizontal_distance <= combined_radius).then(|| {
                    self.center.y
                        + half_height
                        + (combined_radius * combined_radius
                            - horizontal_distance * horizontal_distance)
                            .sqrt()
                        - player_radius
                })
            }
        }
    }

    fn bottom_surface_at_capsule(&self, feet: Vec3, player_radius: f32) -> Option<f32> {
        let horizontal_distance =
            Vec3::new(self.center.x - feet.x, 0.0, self.center.z - feet.z).length();
        match self.shape {
            ColliderShape::Aabb => {
                let dx = ((feet.x - self.center.x).abs() - self.half_extents.x).max(0.0);
                let dz = ((feet.z - self.center.z).abs() - self.half_extents.z).max(0.0);
                (dx * dx + dz * dz <= player_radius * player_radius).then_some(self.bottom())
            }
            ColliderShape::Sphere { radius } => {
                let combined_radius = radius + player_radius;
                (horizontal_distance <= combined_radius).then(|| {
                    self.center.y
                        - (combined_radius * combined_radius
                            - horizontal_distance * horizontal_distance)
                            .sqrt()
                        + player_radius
                })
            }
            ColliderShape::Capsule {
                radius,
                half_height,
            } => {
                let combined_radius = radius + player_radius;
                (horizontal_distance <= combined_radius).then(|| {
                    self.center.y
                        - half_height
                        - (combined_radius * combined_radius
                            - horizontal_distance * horizontal_distance)
                            .sqrt()
                        + player_radius
                })
            }
        }
    }

    fn intersects_character(
        &self,
        feet: Vec3,
        half_width: f32,
        half_depth: f32,
        height: f32,
    ) -> bool {
        match self.shape {
            ColliderShape::Aabb => {
                feet.y < self.top()
                    && feet.y + height > self.bottom()
                    && overlaps_aabb_xz(feet, self, half_width, half_depth)
            }
            ColliderShape::Sphere { radius } => {
                let closest = Vec3::new(
                    self.center
                        .x
                        .clamp(feet.x - half_width, feet.x + half_width),
                    self.center.y.clamp(feet.y, feet.y + height),
                    self.center
                        .z
                        .clamp(feet.z - half_depth, feet.z + half_depth),
                );
                (self.center - closest).length_squared() < radius * radius
            }
            ColliderShape::Capsule {
                radius,
                half_height,
            } => {
                let dx = ((self.center.x - feet.x).abs() - half_width).max(0.0);
                let dz = ((self.center.z - feet.z).abs() - half_depth).max(0.0);
                let segment_bottom = self.center.y - half_height;
                let segment_top = self.center.y + half_height;
                let dy = if feet.y + height < segment_bottom {
                    segment_bottom - (feet.y + height)
                } else if feet.y > segment_top {
                    feet.y - segment_top
                } else {
                    0.0
                };
                dx * dx + dy * dy + dz * dz < radius * radius
            }
        }
    }

    fn intersects_character_capsule(
        &self,
        feet: Vec3,
        player_radius: f32,
        player_height: f32,
    ) -> bool {
        let segment_bottom = feet.y + player_radius;
        let segment_top = feet.y + player_height - player_radius;
        let effective_radius = (player_radius - CONTACT_EPSILON).max(0.0);
        match self.shape {
            ColliderShape::Aabb => {
                let dx = ((feet.x - self.center.x).abs() - self.half_extents.x).max(0.0);
                let dz = ((feet.z - self.center.z).abs() - self.half_extents.z).max(0.0);
                let dy = if segment_top < self.bottom() {
                    self.bottom() - segment_top
                } else if segment_bottom > self.top() {
                    segment_bottom - self.top()
                } else {
                    0.0
                };
                dx * dx + dy * dy + dz * dz < effective_radius * effective_radius
            }
            ColliderShape::Sphere { radius } => {
                let closest_y = self.center.y.clamp(segment_bottom, segment_top);
                let dy = self.center.y - closest_y;
                let dx = self.center.x - feet.x;
                let dz = self.center.z - feet.z;
                let combined_radius = (player_radius + radius - CONTACT_EPSILON).max(0.0);
                dx * dx + dy * dy + dz * dz < combined_radius * combined_radius
            }
            ColliderShape::Capsule {
                radius,
                half_height,
            } => {
                let obstacle_bottom = self.center.y - half_height;
                let obstacle_top = self.center.y + half_height;
                let dy = if segment_top < obstacle_bottom {
                    obstacle_bottom - segment_top
                } else if segment_bottom > obstacle_top {
                    segment_bottom - obstacle_top
                } else {
                    0.0
                };
                let dx = self.center.x - feet.x;
                let dz = self.center.z - feet.z;
                let combined_radius = (player_radius + radius - CONTACT_EPSILON).max(0.0);
                dx * dx + dy * dy + dz * dz < combined_radius * combined_radius
            }
        }
    }
}

fn raycast_aabb(
    collider: &Collider,
    origin: Vec3,
    direction: Vec3,
    max_distance: f32,
) -> Option<RaycastHit> {
    if !origin.is_finite()
        || !direction.is_finite()
        || direction.length_squared() <= f32::EPSILON
        || !max_distance.is_finite()
        || max_distance < 0.0
        || !collider.is_valid()
        || !matches!(collider.shape, ColliderShape::Aabb)
    {
        return None;
    }

    let min = collider.center - collider.half_extents;
    let max = collider.center + collider.half_extents;
    let mut near = f32::NEG_INFINITY;
    let mut far = f32::INFINITY;
    let mut near_normal = Vec3::ZERO;
    let mut far_normal = Vec3::ZERO;

    for axis in 0..3 {
        let origin_axis = origin[axis];
        let direction_axis = direction[axis];
        let min_axis = min[axis];
        let max_axis = max[axis];
        if direction_axis.abs() <= f32::EPSILON {
            if origin_axis < min_axis || origin_axis > max_axis {
                return None;
            }
            continue;
        }
        let mut enter = (min_axis - origin_axis) / direction_axis;
        let mut exit = (max_axis - origin_axis) / direction_axis;
        let mut enter_normal = Vec3::ZERO;
        enter_normal[axis] = -1.0;
        if enter > exit {
            std::mem::swap(&mut enter, &mut exit);
            enter_normal[axis] = 1.0;
        }
        if enter > near {
            near = enter;
            near_normal = enter_normal;
        }
        let exit_normal = -enter_normal;
        if exit < far {
            far = exit;
            far_normal = exit_normal;
        }
        if near > far {
            return None;
        }
    }

    if !near.is_finite() || !far.is_finite() || near > far {
        return None;
    }

    let strictly_inside = (0..3).all(|axis| origin[axis] > min[axis] && origin[axis] < max[axis]);
    let on_boundary = (0..3).all(|axis| origin[axis] >= min[axis] && origin[axis] <= max[axis])
        && !strictly_inside;

    let outward_direction = (0..3).any(|axis| {
        (origin[axis] <= min[axis] && direction[axis] < 0.0)
            || (origin[axis] >= max[axis] && direction[axis] > 0.0)
    });

    if far < 0.0 {
        return None;
    }

    let distance = if strictly_inside || (on_boundary && outward_direction) {
        far
    } else if near >= 0.0 {
        near
    } else {
        0.0
    };
    let mut normal = if strictly_inside || (on_boundary && outward_direction) {
        far_normal
    } else {
        near_normal
    };

    if on_boundary && !strictly_inside && !outward_direction {
        let mut boundary_normal = Vec3::ZERO;
        for axis in 0..3 {
            if origin[axis] <= min[axis] {
                boundary_normal = Vec3::ZERO;
                boundary_normal[axis] = -1.0;
                break;
            }
            if origin[axis] >= max[axis] {
                boundary_normal = Vec3::ZERO;
                boundary_normal[axis] = 1.0;
                break;
            }
        }
        if boundary_normal == Vec3::ZERO {
            for axis in 0..3 {
                if direction[axis].abs() > f32::EPSILON {
                    boundary_normal = Vec3::ZERO;
                    boundary_normal[axis] = if direction[axis] > 0.0 { 1.0 } else { -1.0 };
                    break;
                }
            }
        }
        normal = boundary_normal;
    }

    if distance < 0.0 || distance > max_distance || !distance.is_finite() || !normal.is_finite() {
        return None;
    }
    let point = origin + direction * distance;
    if !point.is_finite() {
        return None;
    }
    Some(RaycastHit {
        distance,
        point,
        normal,
    })
}

fn raycast_sphere(
    center: Vec3,
    radius: f32,
    origin: Vec3,
    direction: Vec3,
    max_distance: f32,
) -> Option<RaycastHit> {
    let offset = origin - center;
    let b = offset.dot(direction);
    let c = offset.length_squared() - radius * radius;
    let discriminant = b * b - c;
    if discriminant < 0.0 {
        return None;
    }
    let root = discriminant.sqrt();
    let mut distance = -b - root;
    if distance < 0.0 {
        distance = -b + root;
    }
    if distance < 0.0 || distance > max_distance {
        return None;
    }
    let point = origin + direction * distance;
    let normal = (point - center).normalize_or_zero();
    Some(RaycastHit {
        distance,
        point,
        normal,
    })
}

fn raycast_capsule(
    center: Vec3,
    radius: f32,
    half_height: f32,
    origin: Vec3,
    direction: Vec3,
    max_distance: f32,
) -> Option<RaycastHit> {
    let mut best: Option<RaycastHit> = None;

    let mut consider = |candidate: Option<RaycastHit>| {
        if let Some(candidate) = candidate
            && candidate.distance <= max_distance
            && best.is_none_or(|current| candidate.distance < current.distance)
        {
            best = Some(candidate);
        }
    };

    let bottom = center - Vec3::Y * half_height;
    let top = center + Vec3::Y * half_height;
    consider(raycast_sphere(
        bottom,
        radius,
        origin,
        direction,
        max_distance,
    ));
    consider(raycast_sphere(top, radius, origin, direction, max_distance));

    let horizontal_a = direction.x * direction.x + direction.z * direction.z;
    if horizontal_a > f32::EPSILON {
        let origin_x = origin.x - center.x;
        let origin_z = origin.z - center.z;
        let b = origin_x * direction.x + origin_z * direction.z;
        let c = origin_x * origin_x + origin_z * origin_z - radius * radius;
        let discriminant = b * b - horizontal_a * c;
        if discriminant >= 0.0 {
            let root = discriminant.sqrt();
            for distance in [(-b - root) / horizontal_a, (-b + root) / horizontal_a] {
                if distance < 0.0 || distance > max_distance {
                    continue;
                }
                let point = origin + direction * distance;
                let y = point.y;
                if y >= bottom.y && y <= top.y {
                    let normal =
                        Vec3::new(point.x - center.x, 0.0, point.z - center.z).normalize_or_zero();
                    let candidate = RaycastHit {
                        distance,
                        point,
                        normal,
                    };
                    consider(Some(candidate));
                }
            }
        }
    }

    best
}

fn distance_squared_from_aabb(point: Vec3, aabb: &Collider) -> f32 {
    let offset = (point - aabb.center).abs() - aabb.half_extents;
    let offset = Vec3::new(offset.x.max(0.0), offset.y.max(0.0), offset.z.max(0.0));
    offset.length_squared()
}

fn distance_squared_aabb_capsule(aabb: &Collider, capsule: &Collider) -> Option<f32> {
    if !aabb.is_valid() || !capsule.is_valid() {
        return None;
    }
    let ColliderShape::Capsule {
        radius: _,
        half_height,
    } = capsule.shape
    else {
        return None;
    };

    let dx = ((capsule.center.x - aabb.center.x).abs() - aabb.half_extents.x).max(0.0);
    let dz = ((capsule.center.z - aabb.center.z).abs() - aabb.half_extents.z).max(0.0);

    let box_bottom = aabb.center.y - aabb.half_extents.y;
    let box_top = aabb.center.y + aabb.half_extents.y;
    let segment_bottom = capsule.center.y - half_height;
    let segment_top = capsule.center.y + half_height;
    let dy = if segment_top < box_bottom {
        box_bottom - segment_top
    } else if segment_bottom > box_top {
        segment_bottom - box_top
    } else {
        0.0
    };

    let distance_squared = dx * dx + dy * dy + dz * dz;
    distance_squared.is_finite().then_some(distance_squared)
}

fn distance_squared_capsule_sphere(capsule: &Collider, point: Vec3) -> Option<f32> {
    let ColliderShape::Capsule {
        radius: _radius,
        half_height,
    } = capsule.shape
    else {
        return None;
    };
    let bottom = capsule.center.y - half_height;
    let top = capsule.center.y + half_height;
    let closest_y = point.y.clamp(bottom, top);
    let closest = Vec3::new(capsule.center.x, closest_y, capsule.center.z);
    Some((point - closest).length_squared())
}

fn distance_squared_capsule_capsule(left: &Collider, right: &Collider) -> Option<f32> {
    let (
        ColliderShape::Capsule {
            half_height: left_height,
            ..
        },
        ColliderShape::Capsule {
            half_height: right_height,
            ..
        },
    ) = (left.shape, right.shape)
    else {
        return None;
    };
    if !left.is_valid() || !right.is_valid() {
        return None;
    }

    // Both capsules are vertical, so their axis segments differ only in Y.
    // The closest distance is the horizontal center distance combined with
    // the gap between the two Y intervals (zero when the intervals overlap).
    let left_top = left.center.y + left_height;
    let left_bottom = left.center.y - left_height;
    let right_top = right.center.y + right_height;
    let right_bottom = right.center.y - right_height;
    let vertical_gap = (right_bottom - left_top)
        .max(left_bottom - right_top)
        .max(0.0);
    let dx = left.center.x - right.center.x;
    let dz = left.center.z - right.center.z;
    Some(dx * dx + vertical_gap * vertical_gap + dz * dz)
}

fn overlaps_aabb_xz(feet: Vec3, collider: &Collider, half_width: f32, half_depth: f32) -> bool {
    (feet.x - collider.center.x).abs() < half_width + collider.half_extents.x
        && (feet.z - collider.center.z).abs() < half_depth + collider.half_extents.z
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
    pub step_height: f32,
    pub head_skin: f32,
}

impl CharacterPhysicsConfig {
    pub fn is_valid(&self) -> bool {
        self.jump_speed.is_finite()
            && self.jump_speed >= 0.0
            && self.gravity.is_finite()
            && self.gravity >= 0.0
            && self.height.is_finite()
            && self.height > 0.0
            && self.half_width.is_finite()
            && self.half_width > 0.0
            && self.half_depth.is_finite()
            && self.half_depth > 0.0
            && self.height >= 2.0 * self.half_width.max(self.half_depth)
            && self.step_height.is_finite()
            && self.step_height >= 0.0
            && self.head_skin.is_finite()
            && self.head_skin >= 0.0
    }
}

pub fn overlaps_xz(feet: Vec3, collider: &Collider, half_width: f32, half_depth: f32) -> bool {
    match collider.shape {
        ColliderShape::Aabb => overlaps_aabb_xz(feet, collider, half_width, half_depth),
        ColliderShape::Sphere { radius } | ColliderShape::Capsule { radius, .. } => {
            collider.horizontal_distance_squared(feet, half_width, half_depth) < radius * radius
        }
    }
}

pub fn blocked(
    feet: Vec3,
    colliders: &[Collider],
    half_width: f32,
    half_depth: f32,
    height: f32,
) -> bool {
    colliders
        .iter()
        .any(|collider| collider.intersects_character(feet, half_width, half_depth, height))
}

fn blocked_capsule(feet: Vec3, colliders: &[Collider], radius: f32, height: f32) -> bool {
    colliders
        .iter()
        .any(|collider| collider.intersects_character_capsule(feet, radius, height))
}

fn move_horizontal(
    feet: Vec3,
    delta: Vec3,
    config: CharacterPhysicsConfig,
    colliders: &[Collider],
    can_step: bool,
) -> Vec3 {
    let candidate = feet + delta;
    let radius = config.half_width.max(config.half_depth);
    if !blocked_capsule(candidate, colliders, radius, config.height) {
        return candidate;
    }
    if !can_step || config.step_height <= 0.0 {
        return feet;
    }

    colliders
        .iter()
        .filter_map(|collider| {
            let top = collider.top_surface_at_capsule(candidate, radius)?;
            (top > feet.y + f32::EPSILON && top <= feet.y + config.step_height).then_some(top)
        })
        .filter_map(|top| {
            let raised = Vec3::new(candidate.x, top, candidate.z);
            (!blocked_capsule(raised, colliders, radius, config.height)).then_some(raised)
        })
        .max_by(|a, b| a.y.total_cmp(&b.y))
        .unwrap_or(feet)
}

pub fn step_character(
    state: CharacterPhysicsState,
    jump_requested: bool,
    horizontal_velocity: Vec3,
    fixed_step: f32,
    config: CharacterPhysicsConfig,
    colliders: &[Collider],
) -> CharacterPhysicsStep {
    if !fixed_step.is_finite()
        || fixed_step <= 0.0
        || fixed_step > 1.0
        || !config.is_valid()
        || !state.feet.is_finite()
        || !state.velocity.is_finite()
        || !horizontal_velocity.is_finite()
        || colliders.iter().any(|collider| !collider.is_valid())
    {
        return CharacterPhysicsStep {
            feet: state.feet,
            velocity: state.velocity,
            grounded: state.grounded,
            moving: false,
            was_grounded: state.grounded,
        };
    }

    let was_grounded = state.grounded;
    let initial_feet = state.feet;
    let mut feet = state.feet;
    let mut velocity = state.velocity;
    velocity.x = horizontal_velocity.x;
    velocity.z = horizontal_velocity.z;

    const MAX_SUBSTEP_SECONDS: f32 = 1.0 / 120.0;
    let player_radius = config.half_width.max(config.half_depth);
    let substep_count = ((fixed_step / MAX_SUBSTEP_SECONDS).ceil() as usize).max(1);
    let substep = fixed_step / substep_count as f32;
    let mut hit_ceiling = false;

    for substep_index in 0..substep_count {
        if jump_requested && substep_index == 0 && state.grounded {
            velocity.y = config.jump_speed;
        }
        if !hit_ceiling {
            velocity.y -= config.gravity * substep;
        }

        let can_step = was_grounded && !jump_requested && velocity.y <= 0.0;
        feet = move_horizontal(
            feet,
            Vec3::new(velocity.x * substep, 0.0, 0.0),
            config,
            colliders,
            can_step,
        );
        feet = move_horizontal(
            feet,
            Vec3::new(0.0, 0.0, velocity.z * substep),
            config,
            colliders,
            can_step,
        );

        let next_y = feet.y + velocity.y * substep;
        if velocity.y <= 0.0 {
            let floor = colliders
                .iter()
                .filter_map(|collider| collider.top_surface_at_capsule(feet, player_radius))
                .filter(|top| *top <= feet.y && *top >= next_y)
                .max_by(f32::total_cmp);
            if let Some(floor) = floor.filter(|floor| next_y <= *floor) {
                feet.y = floor;
                velocity.y = 0.0;
            } else {
                feet.y = next_y;
            }
        } else {
            let head = feet.y + config.height;
            let ceiling = colliders
                .iter()
                .filter_map(|collider| collider.bottom_surface_at_capsule(feet, player_radius))
                .filter(|bottom| *bottom >= head && *bottom <= next_y + config.height)
                .fold(f32::INFINITY, f32::min);
            if ceiling.is_finite() {
                feet.y = ceiling - config.height - config.head_skin;
                velocity.y = 0.0;
                hit_ceiling = true;
            } else {
                feet.y = next_y;
            }
        }
    }

    let dx = feet.x - initial_feet.x;
    let dz = feet.z - initial_feet.z;
    let grounded = velocity.y == 0.0
        && colliders
            .iter()
            .filter_map(|collider| collider.top_surface_at_capsule(feet, player_radius))
            .any(|top| (feet.y - top).abs() <= f32::EPSILON);

    CharacterPhysicsStep {
        feet,
        velocity,
        grounded,
        moving: dx * dx + dz * dz > 1e-8,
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
    if !feet.is_finite()
        || !velocity.is_finite()
        || !gravity.is_finite()
        || gravity <= 0.0
        || !half_width.is_finite()
        || !half_depth.is_finite()
        || half_width <= 0.0
        || half_depth <= 0.0
        || colliders.iter().any(|collider| !collider.is_valid())
    {
        return None;
    }
    let player_radius = half_width.max(half_depth);

    let time_to_height = |height: f32| {
        let distance = feet.y - height;
        if !height.is_finite() || distance < 0.0 {
            return None;
        }
        let discriminant = velocity.y * velocity.y + 2.0 * gravity * distance;
        if !discriminant.is_finite() || discriminant < 0.0 {
            return None;
        }
        let root = discriminant.sqrt();
        let earlier = (velocity.y - root) / gravity;
        let later = (velocity.y + root) / gravity;
        [earlier, later]
            .into_iter()
            .find(|time| time.is_finite() && *time >= 0.0)
    };

    let mut earliest = None;
    for collider in colliders {
        if !matches!(collider.shape, ColliderShape::Aabb) {
            let Some(max_time) = earliest.or_else(|| time_to_height(collider.bottom())) else {
                continue;
            };
            if let Some(time) =
                time_to_shaped_surface(feet, velocity, gravity, collider, player_radius, max_time)
                && earliest.is_none_or(|current| time < current)
            {
                earliest = Some(time);
            }
            continue;
        }
        let Some(time) = time_to_height(collider.top()) else {
            continue;
        };
        let predicted_feet = feet + Vec3::new(velocity.x, 0.0, velocity.z) * time;
        if collider
            .top_surface_at_capsule(predicted_feet, player_radius)
            .is_some()
            && earliest.is_none_or(|current| time < current)
        {
            earliest = Some(time);
        }
    }
    earliest
}

fn time_to_shaped_surface(
    feet: Vec3,
    velocity: Vec3,
    gravity: f32,
    collider: &Collider,
    player_radius: f32,
    max_time: f32,
) -> Option<f32> {
    const SAMPLE_STEP: f32 = 1.0 / 120.0;
    let vertical_position = |time: f32| feet.y + velocity.y * time - 0.5 * gravity * time * time;
    let gap_at = |time: f32| {
        let sample_feet = Vec3::new(
            feet.x + velocity.x * time,
            vertical_position(time),
            feet.z + velocity.z * time,
        );
        collider
            .top_surface_at_capsule(sample_feet, player_radius)
            .map(|surface| sample_feet.y - surface)
    };

    let mut previous = gap_at(0.0).map(|gap| (0.0, gap));
    if previous.is_some_and(|(_, gap)| gap <= 0.0 && velocity.y <= 0.0) {
        return Some(0.0);
    }

    let mut time = SAMPLE_STEP;
    while time < max_time {
        let gap = gap_at(time);
        if let (Some((previous_time, previous_gap)), Some(current_gap)) = (previous, gap)
            && previous_gap > 0.0
            && current_gap <= 0.0
        {
            let mut low = previous_time;
            let mut high = time;
            for _ in 0..16 {
                let middle = (low + high) * 0.5;
                if gap_at(middle).is_some_and(|middle_gap| middle_gap <= 0.0) {
                    high = middle;
                } else {
                    low = middle;
                }
            }
            return Some(high);
        }
        previous = gap.map(|gap| (time, gap));
        time += SAMPLE_STEP;
    }

    if max_time >= 0.0
        && let Some((previous_time, previous_gap)) = previous
        && previous_gap > 0.0
        && let Some(current_gap) = gap_at(max_time)
        && current_gap <= 0.0
    {
        let mut low = previous_time;
        let mut high = max_time;
        for _ in 0..16 {
            let middle = (low + high) * 0.5;
            if gap_at(middle).is_some_and(|middle_gap| middle_gap <= 0.0) {
                high = middle;
            } else {
                low = middle;
            }
        }
        return Some(high);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::MATERIAL_DEFAULT;

    #[test]
    fn raycast_supports_aabb_sphere_and_capsule_shapes() {
        let aabb = Collider::aabb(Vec3::ZERO, Vec3::splat(0.5), MATERIAL_DEFAULT);
        let aabb_hit = aabb
            .raycast(Vec3::new(0.0, 0.0, -3.0), Vec3::Z, 10.0)
            .unwrap();
        assert!((aabb_hit.distance - 2.5).abs() < 1e-5);
        assert_eq!(aabb_hit.normal, Vec3::NEG_Z);

        let sphere = Collider::sphere(Vec3::ZERO, 1.0, MATERIAL_DEFAULT);
        let sphere_hit = sphere
            .raycast(Vec3::new(0.0, 0.0, -3.0), Vec3::Z, 10.0)
            .unwrap();
        assert!((sphere_hit.distance - 2.0).abs() < 1e-5);
        assert_eq!(sphere_hit.normal, Vec3::NEG_Z);

        let capsule = Collider::capsule(Vec3::ZERO, 0.5, 1.0, MATERIAL_DEFAULT);
        let capsule_hit = capsule
            .raycast(Vec3::new(0.0, 0.0, -3.0), Vec3::Z, 10.0)
            .unwrap();
        assert!((capsule_hit.distance - 2.5).abs() < 1e-5);
        assert_eq!(capsule_hit.normal, Vec3::NEG_Z);
    }

    #[test]
    fn raycast_rejects_invalid_queries_and_misses() {
        let sphere = Collider::sphere(Vec3::ZERO, 1.0, MATERIAL_DEFAULT);
        assert!(sphere.raycast(Vec3::ZERO, Vec3::ZERO, 10.0).is_none());
        assert!(
            sphere
                .raycast(Vec3::new(0.0, 0.0, -3.0), Vec3::X, 1.0)
                .is_none()
        );
    }

    #[test]
    fn raycast_aabb_from_inside_returns_exit_distance_and_normal() {
        let aabb = Collider::aabb(Vec3::ZERO, Vec3::splat(0.5), MATERIAL_DEFAULT);

        let hit_x = aabb.raycast(Vec3::ZERO, Vec3::X, 10.0).unwrap();
        assert_eq!(hit_x.distance, 0.5);
        assert_eq!(hit_x.point, Vec3::new(0.5, 0.0, 0.0));
        assert_eq!(hit_x.normal, Vec3::X);

        let hit_z = aabb.raycast(Vec3::ZERO, Vec3::NEG_Z, 10.0).unwrap();
        assert_eq!(hit_z.distance, 0.5);
        assert_eq!(hit_z.point, Vec3::new(0.0, 0.0, -0.5));
        assert_eq!(hit_z.normal, Vec3::NEG_Z);

        let hit_corner = aabb
            .raycast(Vec3::ZERO, Vec3::new(1.0, 1.0, 1.0), 10.0)
            .unwrap();
        assert!((hit_corner.distance - 0.8660254).abs() < 1e-5);
        assert_eq!(hit_corner.normal, Vec3::X);
    }

    #[test]
    fn raycast_aabb_on_boundary_inward_outward_and_tangent() {
        let aabb = Collider::aabb(Vec3::ZERO, Vec3::splat(0.5), MATERIAL_DEFAULT);

        let inward = aabb
            .raycast(Vec3::new(-0.5, 0.0, 0.0), Vec3::X, 10.0)
            .unwrap();
        assert_eq!(inward.distance, 0.0);
        assert_eq!(inward.point, Vec3::new(-0.5, 0.0, 0.0));
        assert_eq!(inward.normal, Vec3::NEG_X);

        let outward = aabb
            .raycast(Vec3::new(-0.5, 0.0, 0.0), Vec3::NEG_X, 10.0)
            .unwrap();
        assert_eq!(outward.distance, 0.0);
        assert_eq!(outward.point, Vec3::new(-0.5, 0.0, 0.0));
        assert_eq!(outward.normal, Vec3::NEG_X);

        let tangent = aabb
            .raycast(Vec3::new(-0.5, 0.5, 0.0), Vec3::Z, 10.0)
            .unwrap();
        assert_eq!(tangent.distance, 0.0);
        assert_eq!(tangent.point, Vec3::new(-0.5, 0.5, 0.0));
        assert_eq!(tangent.normal, Vec3::NEG_X);

        let corner_outward = aabb
            .raycast(Vec3::new(-0.5, -0.5, 0.0), Vec3::new(-1.0, -1.0, 0.0), 10.0)
            .unwrap();
        assert_eq!(corner_outward.distance, 0.0);
        assert_eq!(corner_outward.point, Vec3::new(-0.5, -0.5, 0.0));
        assert_eq!(corner_outward.normal, Vec3::NEG_X);
    }

    #[test]
    fn raycast_aabb_respects_limits_parallel_axes_and_behind_box() {
        let aabb = Collider::aabb(Vec3::ZERO, Vec3::splat(0.5), MATERIAL_DEFAULT);

        let parallel_miss = aabb.raycast(Vec3::new(0.0, 1.0, -1.0), Vec3::Z, 10.0);
        assert!(parallel_miss.is_none());

        let max_limit = aabb.raycast(Vec3::ZERO, Vec3::X, 0.5);
        assert!(max_limit.is_some());
        assert_eq!(max_limit.unwrap().distance, 0.5);

        let over_limit = aabb.raycast(Vec3::ZERO, Vec3::X, 0.499);
        assert!(over_limit.is_none());

        let behind = aabb.raycast(Vec3::new(1.0, 0.0, 0.0), Vec3::X, 10.0);
        assert!(behind.is_none());

        let zero_extent = Collider::aabb(Vec3::ZERO, Vec3::ZERO, MATERIAL_DEFAULT);
        let zero_hit = zero_extent.raycast(Vec3::ZERO, Vec3::Y, 10.0).unwrap();
        assert_eq!(zero_hit.distance, 0.0);
        assert_eq!(zero_hit.normal, Vec3::Y);
    }

    #[test]
    fn raycast_aabb_rejects_nonfinite_and_invalid_inputs() {
        let aabb = Collider::aabb(Vec3::ZERO, Vec3::splat(0.5), MATERIAL_DEFAULT);
        assert!(
            aabb.raycast(Vec3::new(f32::NAN, 0.0, 0.0), Vec3::X, 10.0)
                .is_none()
        );
        assert!(
            aabb.raycast(Vec3::ZERO, Vec3::new(f32::INFINITY, 0.0, 0.0), 10.0)
                .is_none()
        );
        assert!(aabb.raycast(Vec3::ZERO, Vec3::X, f32::NAN).is_none());
        assert!(aabb.raycast(Vec3::ZERO, Vec3::ZERO, 10.0).is_none());

        let invalid = Collider::aabb(Vec3::ZERO, Vec3::new(-1.0, 0.5, 0.5), MATERIAL_DEFAULT);
        assert!(invalid.raycast(Vec3::ZERO, Vec3::X, 10.0).is_none());
    }

    #[test]
    fn aabb_capsule_overlap_is_symmetric_and_exact() {
        let aabb = Collider::aabb(Vec3::ZERO, Vec3::ONE, MATERIAL_DEFAULT);
        let capsule = Collider::capsule(Vec3::new(1.5, 0.0, 0.0), 0.5, 1.0, MATERIAL_DEFAULT);

        assert!(aabb.overlaps(&capsule));
        assert!(capsule.overlaps(&aabb));

        let separated = Collider::capsule(Vec3::new(1.51, 0.0, 0.0), 0.5, 1.0, MATERIAL_DEFAULT);
        assert!(!aabb.overlaps(&separated));
        assert!(!separated.overlaps(&aabb));

        let tangent = Collider::capsule(Vec3::new(2.0, 0.0, 0.0), 1.0, 0.25, MATERIAL_DEFAULT);
        assert!(aabb.overlaps(&tangent));
        assert!(tangent.overlaps(&aabb));

        let inside_box = Collider::capsule(Vec3::new(0.25, 0.0, 0.25), 0.5, 1.5, MATERIAL_DEFAULT);
        assert!(aabb.overlaps(&inside_box));
        assert!(inside_box.overlaps(&aabb));
    }

    #[test]
    fn aabb_capsule_overlap_handles_vertical_distance_and_caps() {
        let aabb = Collider::aabb(Vec3::ZERO, Vec3::ONE, MATERIAL_DEFAULT);
        let above = Collider::capsule(Vec3::new(0.0, 2.5, 0.0), 0.5, 1.0, MATERIAL_DEFAULT);
        assert!(aabb.overlaps(&above));
        assert!(above.overlaps(&aabb));

        let farther_above =
            Collider::capsule(Vec3::new(0.0, 2.51, 0.0), 0.5, 1.0, MATERIAL_DEFAULT);
        assert!(!aabb.overlaps(&farther_above));
        assert!(!farther_above.overlaps(&aabb));

        let below = Collider::capsule(Vec3::new(0.0, -2.5, 0.0), 0.5, 1.0, MATERIAL_DEFAULT);
        assert!(aabb.overlaps(&below));
        assert!(below.overlaps(&aabb));
    }

    #[test]
    fn aabb_capsule_overlap_uses_corner_distance() {
        let aabb = Collider::aabb(Vec3::ZERO, Vec3::ONE, MATERIAL_DEFAULT);
        let corner_touch = Collider::capsule(Vec3::new(1.8, 0.0, 1.6), 1.0, 0.0, MATERIAL_DEFAULT);
        assert!(aabb.overlaps(&corner_touch));
        assert!(corner_touch.overlaps(&aabb));

        let corner_outside =
            Collider::capsule(Vec3::new(1.801, 0.0, 1.601), 1.0, 0.0, MATERIAL_DEFAULT);
        assert!(!aabb.overlaps(&corner_outside));
        assert!(!corner_outside.overlaps(&aabb));
    }

    #[test]
    fn aabb_capsule_overlap_supports_zero_height_and_zero_aabb_extents() {
        let point_aabb = Collider::aabb(Vec3::ZERO, Vec3::ZERO, MATERIAL_DEFAULT);
        let zero_height_capsule =
            Collider::capsule(Vec3::new(0.5, 0.0, 0.0), 0.5, 0.0, MATERIAL_DEFAULT);
        assert!(point_aabb.overlaps(&zero_height_capsule));
        assert!(zero_height_capsule.overlaps(&point_aabb));

        let sphere_like = Collider::capsule(Vec3::new(1.0, 0.0, 0.0), 1.0, 0.0, MATERIAL_DEFAULT);
        assert!(point_aabb.overlaps(&sphere_like));

        let separate = Collider::capsule(Vec3::new(1.01, 0.0, 0.0), 1.0, 0.0, MATERIAL_DEFAULT);
        assert!(!point_aabb.overlaps(&separate));
        assert!(!separate.overlaps(&point_aabb));
    }

    #[test]
    fn aabb_capsule_overlap_rejects_invalid_and_nonfinite_parameters() {
        let aabb = Collider::aabb(Vec3::ZERO, Vec3::ONE, MATERIAL_DEFAULT);
        let invalid_capsule = Collider::capsule(Vec3::ZERO, -0.5, 1.0, MATERIAL_DEFAULT);
        assert!(!aabb.overlaps(&invalid_capsule));
        assert!(!invalid_capsule.overlaps(&aabb));

        let nonfinite_capsule =
            Collider::capsule(Vec3::new(f32::NAN, 0.0, 0.0), 0.5, 1.0, MATERIAL_DEFAULT);
        assert!(!aabb.overlaps(&nonfinite_capsule));
        assert!(!nonfinite_capsule.overlaps(&aabb));

        let nonfinite_aabb = Collider::aabb(
            Vec3::new(f32::INFINITY, 0.0, 0.0),
            Vec3::ONE,
            MATERIAL_DEFAULT,
        );
        assert!(!nonfinite_aabb.overlaps(&Collider::capsule(
            Vec3::ZERO,
            0.5,
            1.0,
            MATERIAL_DEFAULT
        )));

        let negative_aabb = Collider::aabb(Vec3::ZERO, Vec3::new(-1.0, 1.0, 1.0), MATERIAL_DEFAULT);
        assert!(!negative_aabb.overlaps(&Collider::capsule(
            Vec3::ZERO,
            0.5,
            1.0,
            MATERIAL_DEFAULT
        )));
    }

    #[test]
    fn capsule_capsule_overlap_uses_vertical_interval_gap() {
        let lower = Collider::capsule(Vec3::ZERO, 0.15, 1.0, MATERIAL_DEFAULT);
        let far_above = Collider::capsule(Vec3::new(0.0, 100.0, 0.0), 0.15, 0.2, MATERIAL_DEFAULT);
        assert!(!lower.overlaps(&far_above));
        assert!(!far_above.overlaps(&lower));

        let overlapping = Collider::capsule(Vec3::new(0.0, 1.49, 0.0), 0.15, 0.2, MATERIAL_DEFAULT);
        assert!(lower.overlaps(&overlapping));
        assert!(overlapping.overlaps(&lower));

        let separated = Collider::capsule(Vec3::new(0.0, 1.51, 0.0), 0.15, 0.2, MATERIAL_DEFAULT);
        assert!(!lower.overlaps(&separated));
        assert!(!separated.overlaps(&lower));
    }

    #[test]
    fn capsule_capsule_overlap_handles_diagonal_distance() {
        let lower = Collider::capsule(Vec3::ZERO, 0.15, 1.0, MATERIAL_DEFAULT);
        let near = Collider::capsule(Vec3::new(0.1, 1.4, 0.0), 0.15, 0.2, MATERIAL_DEFAULT);
        assert!(lower.overlaps(&near));
        assert!(near.overlaps(&lower));

        let outside = Collider::capsule(Vec3::new(0.25, 1.4, 0.0), 0.15, 0.2, MATERIAL_DEFAULT);
        assert!(!lower.overlaps(&outside));
        assert!(!outside.overlaps(&lower));
    }

    #[test]
    fn zero_height_capsules_overlap_like_spheres() {
        let origin = Collider::capsule(Vec3::ZERO, 0.5, 0.0, MATERIAL_DEFAULT);
        let overlapping = Collider::capsule(Vec3::new(0.0, 0.99, 0.0), 0.5, 0.0, MATERIAL_DEFAULT);
        assert!(origin.overlaps(&overlapping));
        assert!(overlapping.overlaps(&origin));

        let separated = Collider::capsule(Vec3::new(0.0, 1.01, 0.0), 0.5, 0.0, MATERIAL_DEFAULT);
        assert!(!origin.overlaps(&separated));
        assert!(!separated.overlaps(&origin));
    }

    #[test]
    fn capsule_capsule_overlap_rejects_invalid_capsules() {
        let valid = Collider::capsule(Vec3::ZERO, 0.5, 1.0, MATERIAL_DEFAULT);
        let invalid = Collider::capsule(Vec3::new(0.0, 0.25, 0.0), -0.5, 1.0, MATERIAL_DEFAULT);
        assert!(!valid.overlaps(&invalid));
        assert!(!invalid.overlaps(&valid));
    }

    fn block(center: Vec3, half_extents: Vec3) -> Collider {
        Collider::aabb(center, half_extents, MATERIAL_DEFAULT)
    }

    fn config() -> CharacterPhysicsConfig {
        CharacterPhysicsConfig {
            jump_speed: 7.0,
            gravity: 18.0,
            height: 1.7,
            half_width: 0.35,
            half_depth: 0.35,
            step_height: 0.4,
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
    fn capsule_player_uses_round_cross_section_at_box_corners() {
        let corner = block(Vec3::new(0.45, 0.5, 0.45), Vec3::splat(0.2));

        assert!(blocked(
            Vec3::ZERO,
            &[corner],
            config().half_width,
            config().half_depth,
            config().height,
        ));
        assert!(!blocked_capsule(
            Vec3::ZERO,
            &[corner],
            0.35,
            config().height
        ));

        let closer_corner = block(Vec3::new(0.4, 0.5, 0.4), Vec3::splat(0.2));
        assert!(blocked_capsule(
            Vec3::ZERO,
            &[closer_corner],
            0.35,
            config().height,
        ));
    }

    #[test]
    fn capsule_player_tests_sphere_and_capsule_obstacles_by_segment_distance() {
        let sphere = Collider::sphere(Vec3::new(0.69, 1.0, 0.0), 0.35, MATERIAL_DEFAULT);
        assert!(blocked_capsule(
            Vec3::ZERO,
            &[sphere],
            0.35,
            config().height
        ));
        let outside_sphere = Collider::sphere(Vec3::new(0.71, 1.0, 0.0), 0.35, MATERIAL_DEFAULT);
        assert!(!blocked_capsule(
            Vec3::ZERO,
            &[outside_sphere],
            0.35,
            config().height,
        ));

        let capsule = Collider::capsule(Vec3::new(0.69, 1.0, 0.0), 0.35, 0.5, MATERIAL_DEFAULT);
        assert!(blocked_capsule(
            Vec3::ZERO,
            &[capsule],
            0.35,
            config().height,
        ));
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
    fn character_falls_past_world_origin_without_a_floor_collider() {
        let mut state = CharacterPhysicsState {
            feet: Vec3::new(0.0, 0.1, 0.0),
            velocity: Vec3::ZERO,
            grounded: false,
        };
        for _ in 0..30 {
            let step = step_character(state, false, Vec3::ZERO, 1.0 / 60.0, config(), &[]);
            state = CharacterPhysicsState {
                feet: step.feet,
                velocity: step.velocity,
                grounded: step.grounded,
            };
        }
        assert!(state.feet.y < 0.0);
        assert!(!state.grounded);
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

    #[test]
    fn character_reports_horizontal_movement() {
        let step = step_character(
            CharacterPhysicsState {
                feet: Vec3::ZERO,
                velocity: Vec3::ZERO,
                grounded: true,
            },
            false,
            Vec3::new(4.0, 0.0, 0.0),
            1.0 / 60.0,
            config(),
            &[],
        );
        assert!(step.moving);
        assert_eq!(step.feet.x, 4.0 / 60.0);

        let stopped = step_character(
            CharacterPhysicsState {
                feet: step.feet,
                velocity: Vec3::ZERO,
                grounded: true,
            },
            false,
            Vec3::ZERO,
            1.0 / 60.0,
            config(),
            &[],
        );
        assert!(!stopped.moving);
    }

    #[test]
    fn grounded_character_can_step_up_within_configured_height() {
        let ground = block(Vec3::new(0.0, -0.01, 0.0), Vec3::new(5.0, 0.01, 5.0));
        let step = block(Vec3::new(0.6, 0.15, 0.0), Vec3::new(0.2, 0.15, 1.0));
        let result = step_character(
            CharacterPhysicsState {
                feet: Vec3::ZERO,
                velocity: Vec3::ZERO,
                grounded: true,
            },
            false,
            Vec3::new(4.0, 0.0, 0.0),
            1.0 / 60.0,
            config(),
            &[ground, step],
        );
        assert!(result.feet.x > 0.0);
        assert_eq!(result.feet.y, step.top());
        assert!(result.grounded);
    }

    #[test]
    fn character_cannot_step_above_limit_or_into_a_low_ceiling() {
        let ground = block(Vec3::new(0.0, -0.01, 0.0), Vec3::new(5.0, 0.01, 5.0));
        let tall_step = block(Vec3::new(0.6, 0.4, 0.0), Vec3::new(0.2, 0.4, 1.0));
        let blocked_by_height = step_character(
            CharacterPhysicsState {
                feet: Vec3::ZERO,
                velocity: Vec3::ZERO,
                grounded: true,
            },
            false,
            Vec3::new(4.0, 0.0, 0.0),
            1.0 / 60.0,
            config(),
            &[ground, tall_step],
        );
        assert!(blocked_by_height.feet.x < 0.05);
        assert_eq!(blocked_by_height.feet.y, 0.0);

        let low_step = block(Vec3::new(0.6, 0.15, 0.0), Vec3::new(0.2, 0.15, 1.0));
        let ceiling = block(Vec3::new(0.0, 1.95, 0.0), Vec3::new(2.0, 0.15, 2.0));
        let blocked_by_ceiling = step_character(
            CharacterPhysicsState {
                feet: Vec3::ZERO,
                velocity: Vec3::ZERO,
                grounded: true,
            },
            false,
            Vec3::new(4.0, 0.0, 0.0),
            1.0 / 60.0,
            config(),
            &[ground, low_step, ceiling],
        );
        assert!(blocked_by_ceiling.feet.x < 0.05);
        assert_eq!(blocked_by_ceiling.feet.y, 0.0);
    }

    #[test]
    fn invalid_physics_input_preserves_state() {
        let state = CharacterPhysicsState {
            feet: Vec3::new(1.0, 2.0, 3.0),
            velocity: Vec3::new(0.0, -1.0, 0.0),
            grounded: false,
        };
        let mut invalid = config();
        invalid.gravity = f32::NAN;
        let step = step_character(state, false, Vec3::ZERO, 1.0 / 60.0, invalid, &[]);
        assert_eq!(step.feet, state.feet);
        assert_eq!(step.velocity, state.velocity);
        assert_eq!(step.grounded, state.grounded);
        assert!(!step.moving);
    }

    #[test]
    fn time_to_landing_uses_the_earlier_positive_root() {
        let floor = block(Vec3::new(0.0, -0.5, 0.0), Vec3::new(5.0, 0.5, 5.0));
        let time = time_to_landing(
            Vec3::new(0.0, 2.0, 0.0),
            Vec3::new(0.0, -2.0, 0.0),
            18.0,
            &[floor],
            0.35,
            0.35,
        )
        .unwrap();
        assert!((time - 6.7177973 / 18.0).abs() < 1e-5);
    }

    #[test]
    fn sphere_collider_blocks_sides_and_supports_its_curved_surface() {
        let sphere = Collider::sphere(Vec3::new(0.0, 1.0, 0.0), 1.0, MATERIAL_DEFAULT);
        assert!(blocked(
            Vec3::new(0.0, 0.0, 0.0),
            &[sphere],
            config().half_width,
            config().half_depth,
            config().height,
        ));
        assert!(!blocked(
            Vec3::new(2.5, 0.0, 0.0),
            &[sphere],
            config().half_width,
            config().half_depth,
            config().height,
        ));
        let offset_feet = Vec3::new(1.0, 0.0, 0.0);
        let surface = sphere
            .top_surface_at_capsule(offset_feet, config().half_width)
            .unwrap();
        let combined_radius: f32 = 1.35;
        let expected = 1.0 + (combined_radius.powi(2) - 1.0).sqrt() - 0.35;
        assert!((surface - expected).abs() < 1e-5);

        let step = step_character(
            CharacterPhysicsState {
                feet: Vec3::new(0.0, 2.01, 0.0),
                velocity: Vec3::new(0.0, -2.0, 0.0),
                grounded: false,
            },
            false,
            Vec3::ZERO,
            1.0 / 60.0,
            config(),
            &[sphere],
        );
        assert!(step.grounded);
        assert!((step.feet.y - 2.0).abs() < 1e-5);
    }

    #[test]
    fn sphere_collider_stops_upward_movement_at_its_lower_surface() {
        let sphere = Collider::sphere(Vec3::new(0.0, 3.0, 0.0), 1.0, MATERIAL_DEFAULT);
        let mut state = CharacterPhysicsState {
            feet: Vec3::ZERO,
            velocity: Vec3::ZERO,
            grounded: true,
        };
        let mut hit_sphere = false;
        for frame in 0..30 {
            let step = step_character(
                state,
                frame == 0,
                Vec3::ZERO,
                1.0 / 60.0,
                config(),
                &[sphere],
            );
            state = CharacterPhysicsState {
                feet: step.feet,
                velocity: step.velocity,
                grounded: step.grounded,
            };
            if frame > 0 && step.velocity.y == 0.0 && step.feet.y > 0.0 {
                hit_sphere = true;
                break;
            }
        }
        assert!(hit_sphere);
        assert!((state.feet.y - (2.0 - config().height)).abs() < 1e-3);
    }

    #[test]
    fn capsule_collider_blocks_sides_and_supports_its_cap() {
        let capsule = Collider::capsule(Vec3::new(0.0, 2.0, 0.0), 0.5, 1.0, MATERIAL_DEFAULT);
        assert!(blocked(
            Vec3::new(0.7, 0.5, 0.0),
            &[capsule],
            config().half_width,
            config().half_depth,
            config().height,
        ));
        assert!(!blocked(
            Vec3::new(1.0, 0.5, 0.0),
            &[capsule],
            config().half_width,
            config().half_depth,
            config().height,
        ));
        assert_eq!(
            capsule.top_surface_at_capsule(Vec3::ZERO, config().half_width),
            Some(3.5)
        );
    }

    #[test]
    fn time_to_landing_uses_sphere_surface_at_predicted_position() {
        let sphere = Collider::sphere(Vec3::new(0.0, 1.0, 0.0), 1.0, MATERIAL_DEFAULT);
        let time = time_to_landing(
            Vec3::new(1.0, 3.0, 0.0),
            Vec3::new(0.0, -2.0, 0.0),
            18.0,
            &[sphere],
            0.35,
            0.35,
        )
        .unwrap();
        let combined_radius: f32 = 1.35;
        let surface = 1.0 + (combined_radius.powi(2) - 1.0).sqrt() - 0.35;
        let distance = 3.0 - surface;
        let expected = (-2.0 + (4.0 + 2.0 * 18.0 * distance).sqrt()) / 18.0;
        assert!((time - expected).abs() < 1e-4);
    }
}
