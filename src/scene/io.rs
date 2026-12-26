use crate::asset::{
    MaterialParams, ParsedAsset, check_cancelled, parse_asset_cancellable, read_bounded_cancellable,
};
use crate::camera::Camera;
use crate::math::Transform;
use crate::render_settings::RendererSettings;
use crate::scene::serialization::{SceneCamera, resolve_asset_path, store_scene_path};
use crate::scene::{
    AnimationKeyboardControl, DEFAULT_ANIMATION_CROSSFADE_SECONDS, LocalLight, LocalLightKind,
    MAX_ANIMATION_CROSSFADE_SECONDS, MAX_COMPONENTS_PER_ENTITY, MAX_LOCAL_LIGHTS,
    MAX_LOCAL_SHADOW_SPOTLIGHTS, ObjectComponent, World,
};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::atomic::{AtomicU64, Ordering};

static SCENE_TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

const SCENE_FORMAT_VERSION: u32 = 13;
const MAX_SCENE_FILE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_SCENE_OBJECTS: usize = 100_000;
const MAX_SCENE_ASSETS: usize = 256;
const MAX_SCENE_GROUPS: usize = 1_000;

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
    fn from_local_light(light: &LocalLight, parent_group: Option<usize>) -> Self {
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
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum SceneObjectSource {
    BuiltIn { mesh_id: usize, material_id: usize },
    Asset { path: String, instance_index: usize },
}

pub struct LoadedScene {
    pub file: SceneFile,
    pub assets: BTreeMap<PathBuf, ParsedAsset>,
}

impl SceneFile {
    pub fn from_world(world: &World, scene_path: &Path) -> Result<Self, String> {
        let scene_directory = scene_path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let scene_directory = fs::canonicalize(scene_directory).map_err(|error| {
            format!(
                "Could not resolve scene directory {}: {error}",
                scene_directory.display()
            )
        })?;
        let mut objects = Vec::with_capacity(world.objects().len());
        let mut groups = Vec::with_capacity(world.model_groups().len());
        let group_indices: HashMap<_, _> = world
            .model_group_ids()
            .iter()
            .copied()
            .enumerate()
            .map(|(index, id)| (id, index))
            .collect();
        let mut stored_asset_paths =
            HashMap::with_capacity(world.objects().len().min(MAX_SCENE_ASSETS));
        for (group_id, group) in world
            .model_group_ids()
            .iter()
            .copied()
            .zip(world.model_groups())
        {
            let stored_path = if let Some(source_path) = &group.source_path {
                if !stored_asset_paths.contains_key(source_path) {
                    let stored_path = store_scene_path(source_path, &scene_directory)?;
                    stored_asset_paths.insert(source_path.clone(), stored_path);
                }
                Some(
                    stored_asset_paths
                        .get(source_path)
                        .ok_or_else(|| "Model path was not prepared for saving".to_owned())?
                        .clone(),
                )
            } else {
                None
            };
            groups.push(SceneGroup {
                name: group.name.clone(),
                path: stored_path,
                parent_group: world
                    .model_group_parent(group_id)
                    .map(|parent| {
                        group_indices.get(&parent).copied().ok_or_else(|| {
                            format!("Model group '{}' references a missing parent", group.name)
                        })
                    })
                    .transpose()?,
                gltf_node_index: world.gltf_node_index(group_id),
                position: group.transform.position.to_array(),
                rotation: group.transform.rotation.to_array(),
                scale: group.transform.scale.to_array(),
                animation: group.animation.map(|animation| SceneAnimationSettings {
                    clip_index: animation.clip_index,
                    speed: animation.speed,
                    looping: animation.looping,
                    playing: animation.playing,
                    crossfade_duration: animation.crossfade_duration,
                    keyboard_control: Some(animation.keyboard_control),
                }),
                components: world
                    .model_group_components(group_id)
                    .unwrap_or_default()
                    .to_vec(),
            });
        }
        for object in world.objects() {
            let source = if let Some(asset) = object.asset_source() {
                if !stored_asset_paths.contains_key(&asset.path) {
                    let stored_path = store_scene_path(&asset.path, &scene_directory)?;
                    stored_asset_paths.insert(asset.path.clone(), stored_path);
                }
                let stored_path = stored_asset_paths
                    .get(&asset.path)
                    .ok_or_else(|| "Model path was not prepared for saving".to_owned())?;
                SceneObjectSource::Asset {
                    path: stored_path.clone(),
                    instance_index: asset.instance_index,
                }
            } else {
                SceneObjectSource::BuiltIn {
                    mesh_id: object.mesh_id.0,
                    material_id: object.material_id.0,
                }
            };
            let model_group = match object.model_group() {
                Some(id) => Some(*group_indices.get(&id).ok_or_else(|| {
                    format!("Object '{}' references a missing model group", object.name)
                })?),
                None => None,
            };
            let parent_node = object
                .parent_node()
                .map(|id| {
                    group_indices.get(&id).copied().ok_or_else(|| {
                        format!("Object '{}' references a missing parent node", object.name)
                    })
                })
                .transpose()?;
            objects.push(SceneObject {
                source,
                model_group,
                parent_node,
                name: object.name.clone(),
                occluder: object.is_occluder(),
                position: object.transform.position.to_array(),
                rotation: object.transform.rotation.to_array(),
                scale: object.transform.scale.to_array(),
                material_override: None,
                morph_weights: object.morph_weights().to_vec(),
                components: object.components().to_vec(),
            });
        }
        let lights = world
            .local_lights()
            .iter()
            .enumerate()
            .map(|(index, light)| {
                let parent_group = world
                    .local_light_parent(index)
                    .map(|parent| {
                        group_indices.get(&parent).copied().ok_or_else(|| {
                            format!("Light '{}' references a missing parent group", light.name)
                        })
                    })
                    .transpose()?;
                Ok(SceneLight::from_local_light(light, parent_group))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let file = Self {
            version: SCENE_FORMAT_VERSION,
            groups,
            lights,
            objects,
            camera: None,
            renderer_settings: None,
            environment: None,
        };
        file.validate()?;
        collect_canonical_model_paths(&file, &scene_directory, None)?;
        Ok(file)
    }

    pub fn capture_editor_state(
        &mut self,
        world: &World,
        scene_path: &Path,
        camera: &Camera,
        renderer_settings: RendererSettings,
        environment_path: Option<&Path>,
        material_params: &[MaterialParams],
    ) -> Result<(), String> {
        if self.objects.len() != world.objects().len()
            || material_params.len() != world.objects().len()
        {
            return Err("Scene objects and material overrides are out of sync".to_owned());
        }
        let scene_directory = scene_path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let scene_directory = fs::canonicalize(scene_directory).map_err(|error| {
            format!(
                "Could not resolve scene directory {}: {error}",
                scene_directory.display()
            )
        })?;
        self.camera = Some(SceneCamera::from_camera(camera));
        self.renderer_settings = Some(renderer_settings.into());
        self.environment = Some(SceneEnvironment {
            path: environment_path
                .map(|path| store_scene_path(path, &scene_directory))
                .transpose()?,
        });
        for ((saved_object, params), world_object) in self
            .objects
            .iter_mut()
            .zip(material_params)
            .zip(world.objects())
        {
            saved_object.material_override = Some(SceneMaterialOverride {
                roughness: params.roughness,
                metallic: params.metallic,
            });
            saved_object.morph_weights = world_object.morph_weights().to_vec();
        }
        self.validate()?;
        Ok(())
    }

    pub fn write(&self, path: &Path) -> Result<(), String> {
        self.validate()?;
        let scene_directory = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        collect_canonical_model_paths(self, scene_directory, None)?;
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|error| format!("Could not encode scene: {error}"))?;
        if bytes.len() as u64 > MAX_SCENE_FILE_BYTES {
            return Err(format!(
                "Scene file exceeds the {} MiB limit",
                MAX_SCENE_FILE_BYTES / (1024 * 1024)
            ));
        }
        write_scene_atomically(path, &bytes)
            .map_err(|error| format!("Could not save scene to {}: {error}", path.display()))
    }

    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.version != SCENE_FORMAT_VERSION {
            return Err(format!(
                "Unsupported scene version {} (supported version: {SCENE_FORMAT_VERSION})",
                self.version
            ));
        }

        if self.objects.len() > MAX_SCENE_OBJECTS {
            return Err(format!(
                "Scene contains too many objects (maximum: {MAX_SCENE_OBJECTS})"
            ));
        }
        if self.groups.len() > MAX_SCENE_GROUPS {
            return Err(format!(
                "Scene contains too many model groups (maximum: {MAX_SCENE_GROUPS})"
            ));
        }
        if self.lights.len() > MAX_LOCAL_LIGHTS {
            return Err(format!(
                "Scene contains too many local lights (maximum: {MAX_LOCAL_LIGHTS})"
            ));
        }
        if self
            .lights
            .iter()
            .filter(|light| light.casts_shadows)
            .count()
            > MAX_LOCAL_SHADOW_SPOTLIGHTS
        {
            return Err(format!(
                "Scene contains more than {MAX_LOCAL_SHADOW_SPOTLIGHTS} shadow-casting spotlights"
            ));
        }
        for (index, light) in self.lights.iter().enumerate() {
            if !light.to_local_light().is_valid() {
                return Err(format!("Local light {index} has invalid settings"));
            }
            if light
                .parent_group
                .is_some_and(|parent| parent >= self.groups.len())
            {
                return Err(format!(
                    "Local light {index} references an unknown parent group"
                ));
            }
        }
        if let Some(camera) = &self.camera {
            let position = Vec3::from_array(camera.position);
            let up = Vec3::from_array(camera.up);
            if !position.is_finite()
                || !camera.yaw.is_finite()
                || !camera.pitch.is_finite()
                || !(-89.0_f32.to_radians()..=89.0_f32.to_radians()).contains(&camera.pitch)
                || !up.is_finite()
                || up.length_squared() <= f32::EPSILON
            {
                return Err("Scene camera has invalid data".to_owned());
            }
        }
        if let Some(settings) = self.renderer_settings
            && !settings.is_valid()
        {
            return Err("Scene render settings have invalid data".to_owned());
        }
        if self.environment.as_ref().is_some_and(|environment| {
            environment
                .path
                .as_ref()
                .is_some_and(|path| path.trim().is_empty())
        }) {
            return Err("Scene environment path is empty".to_owned());
        }
        for (index, object) in self.objects.iter().enumerate() {
            let position = Vec3::from_array(object.position);
            let rotation = Quat::from_array(object.rotation);
            let scale = Vec3::from_array(object.scale);
            let has_physics_body = object
                .components
                .iter()
                .any(|component| matches!(component, ObjectComponent::PhysicsBody { .. }));
            if object.components.len() > MAX_COMPONENTS_PER_ENTITY
                || object
                    .components
                    .iter()
                    .any(|component| component.validate().is_err())
                || crate::scene::entity::validate_component_set(&object.components).is_err()
                || (has_physics_body
                    && (object.model_group.is_some()
                        || object.parent_node.is_some()
                        || crate::scene::world::validate_physics_body_transform(&Transform::new(
                            position, rotation, scale,
                        ))
                        .is_err()))
            {
                return Err(format!("Scene object {index} has invalid components"));
            }
            if !position.is_finite()
                || !rotation.is_finite()
                || !rotation.length_squared().is_finite()
                || rotation.length_squared() <= f32::EPSILON
                || !scale.is_finite()
            {
                return Err(format!("Scene object {index} has an invalid transform"));
            }
            if object.material_override.is_some_and(|material| {
                !material.roughness.is_finite()
                    || !(0.0..=1.0).contains(&material.roughness)
                    || !material.metallic.is_finite()
                    || !(0.0..=1.0).contains(&material.metallic)
            }) {
                return Err(format!(
                    "Scene object {index} has an invalid material override"
                ));
            }
            let object_label = if object.name.trim().is_empty() {
                format!("Scene object {index}")
            } else {
                format!("Scene object {index} ('{}')", object.name)
            };
            if let Some((weight_index, weight)) = object
                .morph_weights
                .iter()
                .enumerate()
                .find(|(_, weight)| !weight.is_finite())
            {
                return Err(format!(
                    "{object_label} has invalid morph target weights: target {weight_index} is {weight}"
                ));
            }
            if let SceneObjectSource::Asset { path, .. } = &object.source {
                let path = Path::new(path);
                if path.as_os_str().is_empty() {
                    return Err(format!("Scene object {index} has an empty model path"));
                }
            }
            if object
                .model_group
                .is_some_and(|group_id| group_id >= self.groups.len())
            {
                return Err(format!(
                    "Scene object {index} references an unknown model group"
                ));
            }
            if object
                .parent_node
                .is_some_and(|parent| parent >= self.groups.len())
            {
                return Err(format!(
                    "Scene object {index} references an unknown parent node"
                ));
            }
            if let Some(group_id) = object.model_group {
                match &object.source {
                    SceneObjectSource::Asset { path, .. }
                        if self.groups[group_id].path.as_deref() == Some(path.as_str()) => {}
                    _ => {
                        return Err(format!(
                            "Scene object {index} model does not match its parent group"
                        ));
                    }
                }
            }
            if let Some(parent_node) = object.parent_node {
                let Some(owner) = object.model_group else {
                    return Err(format!(
                        "Scene object {index} has a parent node but no model group"
                    ));
                };
                let mut current = Some(parent_node);
                let mut belongs_to_model = false;
                let mut visited = 0;
                while let Some(node_index) = current {
                    if node_index == owner {
                        belongs_to_model = true;
                        break;
                    }
                    current = self
                        .groups
                        .get(node_index)
                        .ok_or_else(|| {
                            format!("Scene object {index} references an invalid parent hierarchy")
                        })?
                        .parent_group;
                    visited += 1;
                    if visited > self.groups.len() {
                        return Err("Model group hierarchy contains a cycle".to_owned());
                    }
                }
                if !belongs_to_model {
                    return Err(format!(
                        "Scene object {index} parent is outside its model hierarchy"
                    ));
                }
            }
        }
        for (index, group) in self.groups.iter().enumerate() {
            let position = Vec3::from_array(group.position);
            let rotation = Quat::from_array(group.rotation);
            let scale = Vec3::from_array(group.scale);
            let has_physics_body = group
                .components
                .iter()
                .any(|component| matches!(component, ObjectComponent::PhysicsBody { .. }));
            if group.name.trim().is_empty()
                || group
                    .path
                    .as_ref()
                    .is_some_and(|path| path.trim().is_empty())
                || (group.path.is_none() && group.animation.is_some())
                || (group.path.is_some() && group.gltf_node_index.is_some())
                || group
                    .parent_group
                    .is_some_and(|parent| parent >= self.groups.len() || parent == index)
                || !position.is_finite()
                || !rotation.is_finite()
                || !rotation.length_squared().is_finite()
                || rotation.length_squared() <= f32::EPSILON
                || !scale.is_finite()
                || group.components.len() > MAX_COMPONENTS_PER_ENTITY
                || group
                    .components
                    .iter()
                    .any(|component| component.validate().is_err())
                || crate::scene::entity::validate_component_set(&group.components).is_err()
                || (has_physics_body
                    && (group.parent_group.is_some()
                        || crate::scene::world::validate_physics_body_transform(&Transform::new(
                            position, rotation, scale,
                        ))
                        .is_err()))
                || group.animation.is_some_and(|animation| {
                    !animation.speed.is_finite()
                        || !(0.1..=4.0).contains(&animation.speed)
                        || !animation.crossfade_duration.is_finite()
                        || !(0.0..=MAX_ANIMATION_CROSSFADE_SECONDS)
                            .contains(&animation.crossfade_duration)
                })
            {
                return Err(format!("Model group {index} has invalid data"));
            }
        }
        for start in 0..self.groups.len() {
            let mut visited = HashSet::new();
            let mut current = Some(start);
            while let Some(index) = current {
                if !visited.insert(index) {
                    return Err("Model group hierarchy contains a cycle".to_owned());
                }
                current = self.groups[index].parent_group;
            }
        }
        Ok(())
    }
}

fn collect_canonical_model_paths(
    file: &SceneFile,
    scene_directory: &Path,
    cancellation: Option<&AtomicBool>,
) -> Result<BTreeSet<PathBuf>, String> {
    let mut model_paths = BTreeSet::new();
    for (index, group) in file.groups.iter().enumerate() {
        check_cancelled(cancellation).map_err(|error| error.to_string())?;
        if let Some(path) = &group.path {
            let resolved_path = resolve_asset_path(path, scene_directory).map_err(|error| {
                format!("Model group {index} references an unavailable model: {error}")
            })?;
            model_paths.insert(resolved_path);
        }
    }
    for (index, object) in file.objects.iter().enumerate() {
        check_cancelled(cancellation).map_err(|error| error.to_string())?;
        let SceneObjectSource::Asset { path, .. } = &object.source else {
            continue;
        };
        let resolved_path = resolve_asset_path(path, scene_directory).map_err(|error| {
            format!("Scene object {index} references an unavailable model: {error}")
        })?;
        model_paths.insert(resolved_path);
    }
    if model_paths.len() > MAX_SCENE_ASSETS {
        return Err(format!(
            "Scene references too many model files (maximum: {MAX_SCENE_ASSETS}, found: {})",
            model_paths.len()
        ));
    }
    Ok(model_paths)
}

impl SceneRendererSettings {
    fn is_valid(self) -> bool {
        [
            self.key_light_yaw_degrees,
            self.key_light_elevation_degrees,
            self.key_light_intensity,
            self.fill_light_intensity,
            self.environment_intensity,
            self.exposure_ev,
            self.render_scale,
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

fn write_scene_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let file_name = path.file_name().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "Scene path has no file name")
    })?;
    let temp_path = loop {
        let counter = SCENE_TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp_name = format!(
            ".{}.{}.{}.tmp",
            file_name.to_string_lossy(),
            std::process::id(),
            counter
        );
        let candidate = parent.join(temp_name);
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(mut file) => {
                let write_result = (|| {
                    file.write_all(bytes)?;
                    file.sync_all()
                })();
                drop(file);
                if let Err(error) = write_result {
                    return cleanup_failed_scene_write(&candidate, error);
                }
                break candidate;
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };

    if let Err(error) = replace_scene_file(&temp_path, path) {
        return cleanup_failed_scene_write(&temp_path, error);
    }
    Ok(())
}

fn cleanup_failed_scene_write(temp_path: &Path, write_error: io::Error) -> io::Result<()> {
    match fs::remove_file(temp_path) {
        Ok(()) => Err(write_error),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Err(write_error),
        Err(cleanup_error) => Err(io::Error::new(
            write_error.kind(),
            format!(
                "{write_error}; additionally could not remove temporary scene file {}: {cleanup_error}",
                temp_path.display()
            ),
        )),
    }
}

#[cfg(windows)]
fn replace_scene_file(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };

    let from: Vec<_> = from.as_os_str().encode_wide().chain(Some(0)).collect();
    let to: Vec<_> = to.as_os_str().encode_wide().chain(Some(0)).collect();
    let result = unsafe {
        MoveFileExW(
            from.as_ptr(),
            to.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn replace_scene_file(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to)
}

pub fn load_scene(path: &Path) -> Result<LoadedScene, String> {
    load_scene_cancellable(path, None)
}

pub(crate) fn load_scene_cancellable(
    path: &Path,
    cancellation: Option<&AtomicBool>,
) -> Result<LoadedScene, String> {
    check_cancelled(cancellation).map_err(|error| error.to_string())?;
    let path = fs::canonicalize(path)
        .map_err(|error| format!("Could not open scene {}: {error}", path.display()))?;
    check_cancelled(cancellation).map_err(|error| error.to_string())?;
    let bytes = read_bounded_cancellable(&path, MAX_SCENE_FILE_BYTES, cancellation)
        .map_err(|error| format!("Could not read scene {}: {error}", path.display()))?;
    check_cancelled(cancellation).map_err(|error| error.to_string())?;
    let mut file: SceneFile = serde_json::from_slice(&bytes)
        .map_err(|error| format!("Could not parse scene {}: {error}", path.display()))?;
    check_cancelled(cancellation).map_err(|error| error.to_string())?;
    let legacy_scene = file.version == 1;
    if matches!(file.version, 1..=12) {
        file.version = SCENE_FORMAT_VERSION;
    }
    file.validate()?;
    check_cancelled(cancellation).map_err(|error| error.to_string())?;

    let scene_directory = path
        .parent()
        .ok_or_else(|| format!("Scene path has no parent directory: {}", path.display()))?;
    let referenced_assets = collect_canonical_model_paths(&file, scene_directory, cancellation)?;
    if let Some(environment_path) = file
        .environment
        .as_mut()
        .and_then(|environment| environment.path.as_mut())
    {
        let resolved_path = resolve_asset_path(environment_path, scene_directory)
            .map_err(|error| format!("Scene references an unavailable HDR environment: {error}"))?;
        if !resolved_path.is_file() {
            return Err(format!(
                "Scene HDR environment is not a file: {}",
                resolved_path.display()
            ));
        }
        *environment_path = resolved_path
            .to_str()
            .ok_or_else(|| {
                format!(
                    "HDR environment path is not valid UTF-8: {}",
                    resolved_path.display()
                )
            })?
            .to_owned();
    }
    let mut assets = BTreeMap::new();
    for (index, group) in file.groups.iter_mut().enumerate() {
        check_cancelled(cancellation).map_err(|error| error.to_string())?;
        if let Some(path) = group.path.as_mut() {
            let resolved_path = resolve_asset_path(path, scene_directory).map_err(|error| {
                format!("Model group {index} references an unavailable model: {error}")
            })?;
            *path = resolved_path
                .to_str()
                .ok_or_else(|| {
                    format!("Model path is not valid UTF-8: {}", resolved_path.display())
                })?
                .to_owned();
        }
    }
    for (index, object) in file.objects.iter_mut().enumerate() {
        check_cancelled(cancellation).map_err(|error| error.to_string())?;
        let SceneObjectSource::Asset { path, .. } = &mut object.source else {
            continue;
        };
        let resolved_path = resolve_asset_path(path, scene_directory).map_err(|error| {
            format!("Scene object {index} references an unavailable model: {error}")
        })?;
        *path = resolved_path
            .to_str()
            .ok_or_else(|| format!("Model path is not valid UTF-8: {}", resolved_path.display()))?
            .to_owned();
    }
    if legacy_scene {
        upgrade_legacy_model_groups(&mut file);
        file.validate()?;
    }
    for resolved_path in referenced_assets {
        check_cancelled(cancellation).map_err(|error| error.to_string())?;
        let parsed = parse_asset_cancellable(&resolved_path, cancellation)
            .map_err(|error| format!("Could not load scene model: {error}"))?;
        check_cancelled(cancellation).map_err(|error| error.to_string())?;
        assets.insert(resolved_path, parsed);
    }
    for (index, object) in file.objects.iter().enumerate() {
        let SceneObjectSource::Asset {
            path,
            instance_index,
        } = &object.source
        else {
            continue;
        };
        let resolved_path = PathBuf::from(path);
        let parsed = assets.get(&resolved_path).ok_or_else(|| {
            format!("Scene object {index} references a model that was not loaded")
        })?;
        let count = match parsed {
            ParsedAsset::Gltf(model) => model.instance_count(),
            ParsedAsset::Obj(model) => model.primitive_count(),
        };
        if *instance_index >= count {
            return Err(format!(
                "Scene object {index} references invalid model instance {instance_index}"
            ));
        }
        if let Some(group_id) = object.model_group
            && file.groups[group_id].path.as_deref() != Some(path.as_str())
        {
            return Err(format!(
                "Scene object {index} model does not match its parent group"
            ));
        }
    }

    Ok(LoadedScene { file, assets })
}

fn upgrade_legacy_model_groups(file: &mut SceneFile) {
    let mut paths = Vec::<(String, Vec<usize>)>::new();
    let mut path_indices = HashMap::<String, usize>::new();
    for (object_index, object) in file.objects.iter().enumerate() {
        let SceneObjectSource::Asset { path, .. } = &object.source else {
            continue;
        };
        if object.model_group.is_some() {
            continue;
        }
        let path_index = *path_indices.entry(path.clone()).or_insert_with(|| {
            let index = paths.len();
            paths.push((path.clone(), Vec::new()));
            index
        });
        paths[path_index].1.push(object_index);
    }

    for (path, object_indices) in paths {
        let mut buckets = Vec::<Vec<usize>>::new();
        let mut occurrences = HashMap::<usize, usize>::new();
        for object_index in object_indices {
            let SceneObjectSource::Asset { instance_index, .. } =
                &file.objects[object_index].source
            else {
                continue;
            };
            let occurrence = occurrences.entry(*instance_index).or_default();
            if buckets.len() <= *occurrence {
                buckets.resize_with(*occurrence + 1, Vec::new);
            }
            buckets[*occurrence].push(object_index);
            *occurrence += 1;
        }

        for (occurrence, bucket) in buckets.into_iter().enumerate() {
            let first_object = &file.objects[bucket[0]];
            let root_position = first_object.position;
            let base_name = Path::new(&path)
                .file_stem()
                .and_then(|name| name.to_str())
                .filter(|name| !name.is_empty())
                .unwrap_or("Model");
            let name = if occurrence == 0 {
                base_name.to_owned()
            } else {
                format!("{base_name} ({})", occurrence + 1)
            };
            let group_id = file.groups.len();
            file.groups.push(SceneGroup {
                name,
                path: Some(path.clone()),
                parent_group: None,
                gltf_node_index: None,
                position: root_position,
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0, 1.0, 1.0],
                animation: None,
                components: Vec::new(),
            });
            for object_index in bucket {
                let object = &mut file.objects[object_index];
                object.model_group = Some(group_id);
                object.position = [
                    object.position[0] - root_position[0],
                    object.position[1] - root_position[1],
                    object.position[2] - root_position[2],
                ];
            }
        }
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

#[cfg(test)]
mod tests;
