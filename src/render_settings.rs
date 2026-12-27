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
    pub adaptive_render_scale: bool,
    pub occlusion_culling: bool,
    pub temporal_upscaling: bool,
    pub msaa_samples: u32,
    pub bloom_enabled: bool,
    pub bloom_intensity: f32,
    pub bloom_threshold: f32,
    pub bloom_knee: f32,
    pub ssao_enabled: bool,
    pub ssao_radius: f32,
    pub ssao_strength: f32,
    pub auto_exposure_enabled: bool,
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
            unlocked_fps: true,
            render_scale: 0.75,
            adaptive_render_scale: true,
            occlusion_culling: true,
            temporal_upscaling: true,
            msaa_samples: 1,
            bloom_enabled: true,
            bloom_intensity: 0.12,
            bloom_threshold: 0.5,
            bloom_knee: 0.5,
            ssao_enabled: true,
            ssao_radius: 0.75,
            ssao_strength: 0.85,
            auto_exposure_enabled: true,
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
