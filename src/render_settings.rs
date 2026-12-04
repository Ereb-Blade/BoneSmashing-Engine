use glam::Vec3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RendererSettings {
    pub key_light_yaw_degrees: f32,
    pub key_light_elevation_degrees: f32,
    pub key_light_intensity: f32,
    pub fill_light_intensity: f32,
    pub environment_intensity: f32,
    pub exposure_ev: f32,
    pub shadows_enabled: bool,
    pub shadow_pcf_samples: u32,
    pub debug_view: u32,
    pub unlocked_fps: bool,
    pub render_scale: f32,
    pub msaa_samples: u32,
}

impl Default for RendererSettings {
    fn default() -> Self {
        Self {
            key_light_yaw_degrees: -142.0,
            key_light_elevation_degrees: -53.0,
            key_light_intensity: 2.0,
            fill_light_intensity: 0.25,
            environment_intensity: 0.85,
            exposure_ev: -0.5,
            shadows_enabled: true,
            shadow_pcf_samples: 8,
            debug_view: 0,
            unlocked_fps: false,
            render_scale: 0.75,
            msaa_samples: 1,
        }
    }
}

impl RendererSettings {
    pub(crate) fn key_light_direction(self) -> Vec3 {
        let yaw = self.key_light_yaw_degrees.to_radians();
        let elevation = self.key_light_elevation_degrees.to_radians();
        Vec3::new(
            yaw.cos() * elevation.cos(),
            elevation.sin(),
            yaw.sin() * elevation.cos(),
        )
    }
}
