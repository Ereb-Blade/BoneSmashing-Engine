use crate::math::Transform;
use crate::render_settings::RendererSettings;
use crate::scene::serialization::SceneCamera;
use crate::scene::{
    AnimationKeyboardControl, DEFAULT_ANIMATION_CROSSFADE_SECONDS, LocalLight, LocalLightKind,
    ObjectComponent,
};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

fn is_false(value: &bool) -> bool {
    !value
}

fn deserialize_components<'de, D>(deserializer: D) -> Result<Vec<ObjectComponent>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Components {
        List(Vec<ObjectComponent>),
        Single(ObjectComponent),
        Null(()),
    }

    match Components::deserialize(deserializer)? {
        Components::List(components) => Ok(components),
        Components::Single(component) => Ok(vec![component]),
        Components::Null(()) => Ok(Vec::new()),
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneFile {
    pub version: u32,
    #[serde(default)]
    pub groups: Vec<SceneGroup>,
    #[serde(default)]
    pub lights: Vec<SceneLight>,
    pub objects: Vec<SceneObject>,
    #[serde(default)]
    pub camera: Option<SceneCamera>,
    #[serde(default)]
    pub renderer_settings: Option<SceneRendererSettings>,
    #[serde(default)]
    pub environment: Option<SceneEnvironment>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneGroup {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_group: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gltf_node_index: Option<usize>,
    pub position: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub animation: Option<SceneAnimationSettings>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub components: Vec<ObjectComponent>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneLight {
    pub name: String,
    pub kind: LocalLightKind,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub casts_shadows: bool,
    pub position: [f32; 3],
    pub direction: [f32; 3],
    pub color: [f32; 3],
    pub intensity: f32,
    pub range: f32,
    pub inner_cone_degrees: f32,
    pub outer_cone_degrees: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_group: Option<usize>,
}

impl SceneLight {
    pub(super) fn from_local_light(light: &LocalLight, parent_group: Option<usize>) -> Self {
        Self {
            name: light.name.clone(),
            kind: light.kind,
            enabled: light.enabled,
            casts_shadows: light.casts_shadows,
            position: light.position,
            direction: light.direction,
            color: light.color,
            intensity: light.intensity,
            range: light.range,
            inner_cone_degrees: light.inner_cone_degrees,
            outer_cone_degrees: light.outer_cone_degrees,
            parent_group,
        }
    }

    pub(crate) fn to_local_light(&self) -> LocalLight {
        let mut light = match self.kind {
            LocalLightKind::Point => LocalLight::point(self.name.clone(), self.position),
            LocalLightKind::Spot => {
                LocalLight::spot(self.name.clone(), self.position, self.direction)
            }
        };
        light.enabled = self.enabled;
        light.casts_shadows = self.casts_shadows;
        light.color = self.color;
        light.intensity = self.intensity;
        light.range = self.range;
        light.inner_cone_degrees = self.inner_cone_degrees;
        light.outer_cone_degrees = self.outer_cone_degrees;
        light
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneAnimationSettings {
    pub clip_index: usize,
    pub speed: f32,
    pub looping: bool,
    pub playing: bool,
    #[serde(default = "default_animation_crossfade_duration")]
    pub crossfade_duration: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyboard_control: Option<AnimationKeyboardControl>,
}

fn default_animation_crossfade_duration() -> f32 {
    DEFAULT_ANIMATION_CROSSFADE_SECONDS
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneObject {
    pub source: SceneObjectSource,
    #[serde(default)]
    pub model_group: Option<usize>,
    #[serde(default)]
    pub parent_node: Option<usize>,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub occluder: bool,
    pub position: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
    #[serde(default)]
    pub material_override: Option<SceneMaterialOverride>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub morph_weights: Vec<f32>,
    #[serde(
        default,
        alias = "component",
        deserialize_with = "deserialize_components",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub components: Vec<ObjectComponent>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneRendererSettings {
    pub key_light_yaw_degrees: f32,
    pub key_light_elevation_degrees: f32,
    pub key_light_intensity: f32,
    pub fill_light_intensity: f32,
    pub environment_intensity: f32,
    pub exposure_ev: f32,
    pub shadows_enabled: bool,
    #[serde(default = "default_shadow_pcf_samples")]
    pub shadow_pcf_samples: u32,
    pub debug_view: u32,
    pub unlocked_fps: bool,
    pub render_scale: f32,
    #[serde(default = "default_adaptive_render_scale")]
    pub adaptive_render_scale: bool,
    #[serde(default = "default_occlusion_culling")]
    pub occlusion_culling: bool,
    #[serde(default = "default_temporal_upscaling")]
    pub temporal_upscaling: bool,
    pub msaa_samples: u32,
    #[serde(default = "default_bloom_enabled")]
    pub bloom_enabled: bool,
    #[serde(default = "default_bloom_intensity")]
    pub bloom_intensity: f32,
    #[serde(default = "default_bloom_threshold")]
    pub bloom_threshold: f32,
    #[serde(default = "default_bloom_knee")]
    pub bloom_knee: f32,
    #[serde(default = "default_ssao_enabled")]
    pub ssao_enabled: bool,
    #[serde(default = "default_ssao_radius")]
    pub ssao_radius: f32,
    #[serde(default = "default_ssao_strength")]
    pub ssao_strength: f32,
    #[serde(default = "default_auto_exposure_enabled")]
    pub auto_exposure_enabled: bool,
}

fn default_shadow_pcf_samples() -> u32 {
    RendererSettings::default().shadow_pcf_samples
}

fn default_adaptive_render_scale() -> bool {
    RendererSettings::default().adaptive_render_scale
}

fn default_occlusion_culling() -> bool {
    RendererSettings::default().occlusion_culling
}

fn default_temporal_upscaling() -> bool {
    RendererSettings::default().temporal_upscaling
}

fn default_bloom_enabled() -> bool {
    RendererSettings::default().bloom_enabled
}

fn default_bloom_intensity() -> f32 {
    RendererSettings::default().bloom_intensity
}

fn default_bloom_threshold() -> f32 {
    RendererSettings::default().bloom_threshold
}

fn default_bloom_knee() -> f32 {
    RendererSettings::default().bloom_knee
}

fn default_ssao_enabled() -> bool {
    RendererSettings::default().ssao_enabled
}

fn default_ssao_radius() -> f32 {
    RendererSettings::default().ssao_radius
}

fn default_ssao_strength() -> f32 {
    RendererSettings::default().ssao_strength
}

fn default_auto_exposure_enabled() -> bool {
    RendererSettings::default().auto_exposure_enabled
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneEnvironment {
    pub path: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneMaterialOverride {
    pub roughness: f32,
    pub metallic: f32,
}

impl From<RendererSettings> for SceneRendererSettings {
    fn from(settings: RendererSettings) -> Self {
        Self {
            key_light_yaw_degrees: settings.key_light_yaw_degrees,
            key_light_elevation_degrees: settings.key_light_elevation_degrees,
            key_light_intensity: settings.key_light_intensity,
            fill_light_intensity: settings.fill_light_intensity,
            environment_intensity: settings.environment_intensity,
            exposure_ev: settings.exposure_ev,
            shadows_enabled: settings.shadows_enabled,
            shadow_pcf_samples: settings.shadow_pcf_samples,
            debug_view: settings.debug_view,
            unlocked_fps: settings.unlocked_fps,
            render_scale: settings.render_scale,
            adaptive_render_scale: settings.adaptive_render_scale,
            occlusion_culling: settings.occlusion_culling,
            temporal_upscaling: settings.temporal_upscaling,
            msaa_samples: settings.msaa_samples,
            bloom_enabled: settings.bloom_enabled,
            bloom_intensity: settings.bloom_intensity,
            bloom_threshold: settings.bloom_threshold,
            bloom_knee: settings.bloom_knee,
            ssao_enabled: settings.ssao_enabled,
            ssao_radius: settings.ssao_radius,
            ssao_strength: settings.ssao_strength,
            auto_exposure_enabled: settings.auto_exposure_enabled,
        }
    }
}

impl From<SceneRendererSettings> for RendererSettings {
    fn from(settings: SceneRendererSettings) -> Self {
        Self {
            key_light_yaw_degrees: settings.key_light_yaw_degrees,
            key_light_elevation_degrees: settings.key_light_elevation_degrees,
            key_light_intensity: settings.key_light_intensity,
            fill_light_intensity: settings.fill_light_intensity,
            environment_intensity: settings.environment_intensity,
            exposure_ev: settings.exposure_ev,
            shadows_enabled: settings.shadows_enabled,
            shadow_pcf_samples: settings.shadow_pcf_samples,
            debug_view: settings.debug_view,
            unlocked_fps: settings.unlocked_fps,
            render_scale: settings.render_scale,
            adaptive_render_scale: settings.adaptive_render_scale,
            occlusion_culling: settings.occlusion_culling,
            temporal_upscaling: settings.temporal_upscaling,
            msaa_samples: settings.msaa_samples,
            bloom_enabled: settings.bloom_enabled,
            bloom_intensity: settings.bloom_intensity,
            bloom_threshold: settings.bloom_threshold,
            bloom_knee: settings.bloom_knee,
            ssao_enabled: settings.ssao_enabled,
            ssao_radius: settings.ssao_radius,
            ssao_strength: settings.ssao_strength,
            auto_exposure_enabled: settings.auto_exposure_enabled,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum SceneObjectSource {
    BuiltIn { mesh_id: usize, material_id: usize },
    Asset { path: String, instance_index: usize },
}

impl SceneRendererSettings {
    pub(super) fn is_valid(self) -> bool {
        [
            self.key_light_yaw_degrees,
            self.key_light_elevation_degrees,
            self.key_light_intensity,
            self.fill_light_intensity,
            self.environment_intensity,
            self.exposure_ev,
            self.render_scale,
            self.bloom_intensity,
            self.bloom_threshold,
            self.bloom_knee,
            self.ssao_radius,
            self.ssao_strength,
        ]
        .iter()
        .all(|value| value.is_finite())
            && (-180.0..=180.0).contains(&self.key_light_yaw_degrees)
            && (-89.0..=-5.0).contains(&self.key_light_elevation_degrees)
            && (0.0..=8.0).contains(&self.key_light_intensity)
            && (0.0..=4.0).contains(&self.fill_light_intensity)
            && (0.0..=2.0).contains(&self.environment_intensity)
            && (-10.0..=3.0).contains(&self.exposure_ev)
            && (0.5..=1.0).contains(&self.render_scale)
            && [2, 4, 8, 16].contains(&self.shadow_pcf_samples)
            && self.debug_view <= 5
            && [1, 2, 4, 8].contains(&self.msaa_samples)
            && (0.0..=2.0).contains(&self.bloom_intensity)
            && (0.0..=20.0).contains(&self.bloom_threshold)
            && (0.0..=2.0).contains(&self.bloom_knee)
            && (0.05..=5.0).contains(&self.ssao_radius)
            && (0.0..=2.0).contains(&self.ssao_strength)
    }
}

impl SceneObject {
    pub fn transform(&self) -> Transform {
        Transform::new(
            Vec3::from_array(self.position),
            Quat::from_array(self.rotation).normalize(),
            Vec3::from_array(self.scale),
        )
    }
}

impl SceneGroup {
    pub(crate) fn transform(&self) -> Transform {
        Transform::new(
            Vec3::from_array(self.position),
            Quat::from_array(self.rotation).normalize(),
            Vec3::from_array(self.scale),
        )
    }
}
