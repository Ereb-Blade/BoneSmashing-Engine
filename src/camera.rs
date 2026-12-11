use glam::{Mat4, Vec3};
use winit::keyboard::KeyCode;

use crate::config::{Z_FAR, Z_NEAR};
use crate::input::Input;
use crate::math::{look_at_rh, perspective_rh};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub eye: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub up: Vec3,
    pub aspect: f32,
}

impl Camera {
    pub fn build_view_projection_matrix(&self) -> Mat4 {
        let forward = Vec3::new(
            self.yaw.cos() * self.pitch.cos(),
            self.pitch.sin(),
            self.yaw.sin() * self.pitch.cos(),
        )
        .normalize();

        let view = look_at_rh(self.eye, self.eye + forward, self.up);
        let proj = perspective_rh(45_f32.to_radians(), self.aspect, Z_NEAR, Z_FAR);
        proj * view
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct CameraUniform {
    pub mvp: [[f32; 4]; 4],
    pub inverse_mvp: [[f32; 4]; 4],
    pub view_pos: [f32; 4], // Позиция камеры в мире для расчета бликов
    pub previous_mvp: [[f32; 4]; 4],
}

impl CameraUniform {
    pub fn new() -> Self {
        Self {
            mvp: Mat4::IDENTITY.to_cols_array_2d(),
            inverse_mvp: Mat4::IDENTITY.to_cols_array_2d(),
            view_pos: [0.0; 4],
            previous_mvp: Mat4::IDENTITY.to_cols_array_2d(),
        }
    }

    pub fn update_view_proj(&mut self, camera: &Camera) {
        let view_projection = camera.build_view_projection_matrix();
        self.update_view_proj_with_previous(camera, view_projection, false);
    }

    pub fn update_view_proj_with_previous(
        &mut self,
        camera: &Camera,
        previous_view_projection: Mat4,
        history_valid: bool,
    ) {
        let view_projection = camera.build_view_projection_matrix();
        self.mvp = view_projection.to_cols_array_2d();
        self.inverse_mvp = view_projection.inverse().to_cols_array_2d();
        self.view_pos = [
            camera.eye.x,
            camera.eye.y,
            camera.eye.z,
            if history_valid { 1.0 } else { 0.0 },
        ];
        self.previous_mvp = previous_view_projection.to_cols_array_2d();
    }
}

impl Default for CameraUniform {
    fn default() -> Self {
        Self::new()
    }
}

pub struct CameraController {
    speed: f32,
    sensitivity: f32,
}

impl CameraController {
    pub fn new(speed: f32, sensitivity: f32) -> Self {
        Self { speed, sensitivity }
    }

    pub fn update_camera(&self, camera: &mut Camera, input: &Input, dt: f32) {
        if input.is_key_pressed(KeyCode::ControlLeft) || input.is_key_pressed(KeyCode::ControlRight)
        {
            return;
        }

        if input.cursor_locked {
            camera.yaw += input.mouse_delta.0 as f32 * self.sensitivity;
            camera.pitch -= input.mouse_delta.1 as f32 * self.sensitivity;

            let max_pitch = 89.0_f32.to_radians();
            camera.pitch = camera.pitch.clamp(-max_pitch, max_pitch);
        }

        let forward = Vec3::new(
            camera.yaw.cos() * camera.pitch.cos(),
            camera.pitch.sin(),
            camera.yaw.sin() * camera.pitch.cos(),
        )
        .normalize();
        let right = forward.cross(camera.up).normalize();

        let mut movement = Vec3::ZERO;
        if input.is_key_pressed(KeyCode::KeyW) || input.is_key_pressed(KeyCode::ArrowUp) {
            movement += forward;
        }
        if input.is_key_pressed(KeyCode::KeyS) || input.is_key_pressed(KeyCode::ArrowDown) {
            movement -= forward;
        }
        if input.is_key_pressed(KeyCode::KeyD) || input.is_key_pressed(KeyCode::ArrowRight) {
            movement += right;
        }
        if input.is_key_pressed(KeyCode::KeyA) || input.is_key_pressed(KeyCode::ArrowLeft) {
            movement -= right;
        }
        if input.is_key_pressed(KeyCode::Space) {
            movement += camera.up;
        }
        if input.is_key_pressed(KeyCode::ShiftLeft) {
            movement -= camera.up;
        }

        camera.eye += movement.normalize_or_zero() * self.speed * dt;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_camera() -> Camera {
        Camera {
            eye: Vec3::ZERO,
            yaw: 0.0,
            pitch: 0.0,
            up: Vec3::Y,
            aspect: 1.0,
        }
    }

    #[test]
    fn control_shortcuts_do_not_move_the_camera() {
        let controller = CameraController::new(5.0, 0.1);
        let mut camera = test_camera();
        let mut input = Input::new();
        input.process_key(KeyCode::ControlLeft, true);
        input.process_key(KeyCode::KeyS, true);

        controller.update_camera(&mut camera, &input, 1.0);

        assert_eq!(camera.eye, Vec3::ZERO);
    }

    #[test]
    fn s_still_moves_the_camera_without_control() {
        let controller = CameraController::new(5.0, 0.1);
        let mut camera = test_camera();
        let mut input = Input::new();
        input.process_key(KeyCode::KeyS, true);

        controller.update_camera(&mut camera, &input, 1.0);

        assert_ne!(camera.eye, Vec3::ZERO);
    }

    #[test]
    fn temporal_camera_uniform_tracks_previous_matrix_and_history_validity() {
        let camera = test_camera();
        let previous = Mat4::from_translation(Vec3::X);
        let mut uniform = CameraUniform::new();

        uniform.update_view_proj_with_previous(&camera, previous, true);

        assert_eq!(uniform.previous_mvp, previous.to_cols_array_2d());
        assert_eq!(uniform.view_pos[3], 1.0);
        uniform.update_view_proj_with_previous(&camera, previous, false);
        assert_eq!(uniform.view_pos[3], 0.0);
    }

    #[test]
    fn distant_geometry_remains_inside_the_camera_far_plane() {
        let camera = test_camera();
        let clip = camera.build_view_projection_matrix() * Vec3::new(500.0, 0.0, 0.0).extend(1.0);
        let depth = clip.z / clip.w;

        assert!((0.0..1.0).contains(&depth));
    }
}
