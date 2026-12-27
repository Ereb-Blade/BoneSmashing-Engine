use super::save::{collect_canonical_model_paths, write_scene_atomically};
use super::*;
use crate::asset::{MaterialParams, ParsedAsset};
use crate::camera::Camera;
use crate::core::{MATERIAL_DEFAULT, MESH_CUBE, MaterialId, MeshId};
use crate::math::Transform;
use crate::render_settings::RendererSettings;
use crate::scene::build_world;
use crate::scene::{
    AnimationKeyboardControl, DEFAULT_ANIMATION_CROSSFADE_SECONDS, LocalLight, LocalLightKind,
    MAX_ANIMATION_CROSSFADE_SECONDS, MAX_LOCAL_LIGHTS, MAX_LOCAL_SHADOW_SPOTLIGHTS,
    ModelAnimationPlayback, ModelGroupId, ObjectComponent, RenderObject, World,
};
use glam::{Quat, Vec3};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

fn test_scene_with_asset_paths(paths: impl IntoIterator<Item = String>) -> SceneFile {
    SceneFile {
        version: SCENE_FORMAT_VERSION,
        groups: Vec::new(),
        lights: Vec::new(),
        objects: paths
            .into_iter()
            .map(|path| SceneObject {
                source: SceneObjectSource::Asset {
                    path,
                    instance_index: 0,
                },
                model_group: None,
                parent_node: None,
                name: "Model".to_owned(),
                occluder: false,
                position: [0.0; 3],
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0; 3],
                material_override: None,
                morph_weights: Vec::new(),
                components: Vec::new(),
            })
            .collect(),
        camera: None,
        renderer_settings: None,
        environment: None,
    }
}

fn test_scene_directory(label: &str) -> PathBuf {
    let directory = std::env::temp_dir().join(format!(
        "bone_smashing_{label}_{}_{}",
        std::process::id(),
        SCENE_TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&directory).unwrap();
    directory
}

fn create_empty_models(directory: &Path, count: usize) -> Vec<String> {
    (0..count)
        .map(|index| {
            let name = format!("model-{index}.obj");
            fs::write(directory.join(&name), b"").unwrap();
            name
        })
        .collect()
}

#[test]
fn save_and_load_share_the_distinct_model_asset_limit() {
    let scene_directory = test_scene_directory("asset_limit");
    let paths = create_empty_models(&scene_directory, MAX_SCENE_ASSETS + 1);
    let at_limit = test_scene_with_asset_paths(paths[..MAX_SCENE_ASSETS].iter().cloned());
    let at_limit_path = scene_directory.join("at-limit.scene");
    at_limit.write(&at_limit_path).unwrap();
    assert_eq!(
        collect_canonical_model_paths(&at_limit, &scene_directory, None)
            .unwrap()
            .len(),
        MAX_SCENE_ASSETS
    );

    let over_limit = test_scene_with_asset_paths(paths);
    let save_error = over_limit
        .write(&scene_directory.join("over-limit.scene"))
        .unwrap_err();
    assert!(save_error.contains("maximum: 256"));
    assert!(save_error.contains("found: 257"));

    let load_path = scene_directory.join("load-over-limit.scene");
    fs::write(&load_path, serde_json::to_vec(&over_limit).unwrap()).unwrap();
    let load_error = load_scene(&load_path).err().unwrap();
    assert_eq!(load_error, save_error);
    fs::remove_dir_all(scene_directory).unwrap();
}

#[test]
fn canonical_model_paths_deduplicate_repeated_group_and_object_references() {
    let scene_directory = test_scene_directory("asset_aliases");
    fs::create_dir(scene_directory.join("sub")).unwrap();
    fs::write(scene_directory.join("model.obj"), b"").unwrap();
    let mut scene =
        test_scene_with_asset_paths(["model.obj".to_owned(), "sub/../model.obj".to_owned()]);
    scene.groups.push(SceneGroup {
        name: "Shared model".to_owned(),
        path: Some("./model.obj".to_owned()),
        parent_group: None,
        gltf_node_index: None,
        position: [0.0; 3],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0; 3],
        animation: None,
        components: Vec::new(),
    });

    let paths = collect_canonical_model_paths(&scene, &scene_directory, None).unwrap();
    assert_eq!(paths.len(), 1);
    fs::remove_dir_all(scene_directory).unwrap();
}

#[test]
fn builtins_and_environment_do_not_consume_model_asset_slots() {
    let mut scene = test_scene_with_asset_paths(std::iter::empty());
    scene.objects = (0..=MAX_SCENE_ASSETS)
        .map(|index| SceneObject {
            source: SceneObjectSource::BuiltIn {
                mesh_id: index,
                material_id: index,
            },
            model_group: None,
            parent_node: None,
            name: "Built-in".to_owned(),
            occluder: false,
            position: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            material_override: None,
            morph_weights: Vec::new(),
            components: Vec::new(),
        })
        .collect();
    scene.environment = Some(SceneEnvironment {
        path: Some("studio.hdr".to_owned()),
    });

    assert!(
        collect_canonical_model_paths(&scene, Path::new("."), None)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn gltf_external_buffers_and_textures_are_not_scene_model_assets() {
    let scene_directory = test_scene_directory("gltf_dependencies");
    fs::write(
        scene_directory.join("model.gltf"),
        br#"{"buffers":[{"uri":"model.bin"}],"images":[{"uri":"texture.png"}]}"#,
    )
    .unwrap();
    fs::write(scene_directory.join("model.bin"), b"").unwrap();
    fs::write(scene_directory.join("texture.png"), b"").unwrap();
    let scene = test_scene_with_asset_paths(["model.gltf".to_owned()]);

    let paths = collect_canonical_model_paths(&scene, &scene_directory, None).unwrap();
    assert_eq!(paths.len(), 1);
    assert!(paths.iter().all(|path| path.ends_with("model.gltf")));
    fs::remove_dir_all(scene_directory).unwrap();
}

#[test]
fn older_renderer_settings_default_to_eight_shadow_pcf_taps() {
    let settings: SceneRendererSettings = serde_json::from_value(serde_json::json!({
        "key_light_yaw_degrees": -142.0,
        "key_light_elevation_degrees": -53.0,
        "key_light_intensity": 2.0,
        "fill_light_intensity": 0.25,
        "environment_intensity": 0.85,
        "exposure_ev": -0.5,
        "shadows_enabled": true,
        "debug_view": 0,
        "unlocked_fps": false,
        "render_scale": 0.75,
        "msaa_samples": 1
    }))
    .unwrap();

    assert_eq!(settings.shadow_pcf_samples, 8);
    assert!(settings.adaptive_render_scale);
    assert!(settings.temporal_upscaling);
    assert!(settings.occlusion_culling);
    assert!(settings.bloom_enabled);
    assert!(settings.ssao_enabled);
    assert!(settings.auto_exposure_enabled);
    assert_eq!(settings.bloom_intensity, 0.12);
    assert_eq!(settings.bloom_threshold, 0.5);
    assert_eq!(settings.bloom_knee, 0.5);
    assert_eq!(settings.ssao_radius, 0.75);
    assert_eq!(settings.ssao_strength, 0.85);
    assert!(settings.is_valid());
    for sample_count in [2, 4, 8, 16] {
        assert!(
            SceneRendererSettings {
                shadow_pcf_samples: sample_count,
                ..settings
            }
            .is_valid()
        );
    }
    assert!(
        !SceneRendererSettings {
            shadow_pcf_samples: 3,
            ..settings
        }
        .is_valid()
    );
}

#[test]
fn saves_loads_and_validates_local_lights() {
    let mut world = World::new();
    let point = LocalLight::point("Key", [1.0, 2.0, 3.0]);
    let mut spot = LocalLight::spot("Rim", [-1.0, 2.0, 0.0], [0.0, -1.0, 0.0]);
    spot.casts_shadows = true;
    let parent = world.add_empty_node(
        "Lamp stand",
        Transform::from_translation(Vec3::new(1.0, 0.0, 0.0)),
    );
    world.add_local_light(point.clone()).unwrap();
    let spot_index = world.add_local_light(spot).unwrap();
    world
        .set_local_light_parent(spot_index, Some(parent))
        .unwrap();

    let scene_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("local_lights_test.bse-scene");
    let file = SceneFile::from_world(&world, &scene_path).unwrap();
    let encoded = serde_json::to_vec(&file).unwrap();
    let decoded: SceneFile = serde_json::from_slice(&encoded).unwrap();
    assert_eq!(decoded.lights[0].name, "Key");
    assert_eq!(decoded.lights[0].parent_group, None);
    assert_eq!(decoded.lights[1].name, "Rim");
    assert_eq!(decoded.lights[1].parent_group, Some(0));
    assert!(decoded.lights[1].casts_shadows);

    let restored = build_world(&decoded, 0, 0, HashMap::new()).unwrap();
    assert_eq!(restored.local_lights(), world.local_lights());
    assert_eq!(restored.local_light_parent(1), Some(ModelGroupId(0)));

    let older_scene: SceneFile = serde_json::from_value(serde_json::json!({
        "version": SCENE_FORMAT_VERSION,
        "objects": []
    }))
    .unwrap();
    assert!(older_scene.lights.is_empty());

    let mut invalid = decoded.clone();
    invalid.lights[0].range = 0.0;
    assert!(
        invalid
            .validate()
            .unwrap_err()
            .contains("Local light 0 has invalid settings")
    );

    let mut invalid_parent = decoded.clone();
    invalid_parent.lights[1].parent_group = Some(2);
    assert!(
        invalid_parent
            .validate()
            .unwrap_err()
            .contains("references an unknown parent group")
    );

    let mut multiple_shadow_casters = decoded;
    let shadow_caster_template = multiple_shadow_casters.lights[1].clone();
    for index in 0..=MAX_LOCAL_SHADOW_SPOTLIGHTS {
        let mut shadow_caster = shadow_caster_template.clone();
        shadow_caster.name = format!("Shadow caster {index}");
        multiple_shadow_casters.lights.push(shadow_caster);
    }
    assert!(
        multiple_shadow_casters
            .validate()
            .unwrap_err()
            .contains("shadow-casting spotlights")
    );
}

#[test]
fn saves_and_validates_model_animation_settings() {
    let scene_directory = std::env::temp_dir().join(format!(
        "bone-smashing-animation-scene-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&scene_directory).unwrap();
    let model_path = scene_directory.join("animated.glb");
    fs::write(&model_path, b"test model path").unwrap();
    let scene_path = scene_directory.join("scene.bse-scene");
    let mut world = World::new();
    let group = world.add_model_group("Animated", model_path, Transform::default());
    world.model_group_mut(group).unwrap().animation = Some(ModelAnimationPlayback {
        clip_index: 2,
        time: 1.25,
        speed: 1.5,
        looping: false,
        playing: true,
        crossfade_duration: 0.8,
        keyboard_control: AnimationKeyboardControl {
            enabled: true,
            idle_clip_index: 1,
            walk_clip_index: 0,
            run_clip_index: 2,
        },
        ..ModelAnimationPlayback::default()
    });

    let file = SceneFile::from_world(&world, &scene_path).unwrap();
    let encoded = serde_json::to_vec(&file).unwrap();
    let decoded: SceneFile = serde_json::from_slice(&encoded).unwrap();
    assert_eq!(
        decoded.groups[0].animation,
        Some(SceneAnimationSettings {
            clip_index: 2,
            speed: 1.5,
            looping: false,
            playing: true,
            crossfade_duration: 0.8,
            keyboard_control: Some(AnimationKeyboardControl {
                enabled: true,
                idle_clip_index: 1,
                walk_clip_index: 0,
                run_clip_index: 2,
            }),
        })
    );
    let legacy_animation: SceneAnimationSettings = serde_json::from_value(serde_json::json!({
        "clip_index": 0,
        "speed": 1.0,
        "looping": true,
        "playing": false
    }))
    .unwrap();
    assert_eq!(
        legacy_animation.crossfade_duration,
        DEFAULT_ANIMATION_CROSSFADE_SECONDS
    );
    assert_eq!(legacy_animation.keyboard_control, None);

    let mut invalid = decoded;
    invalid.groups[0]
        .animation
        .as_mut()
        .unwrap()
        .crossfade_duration = MAX_ANIMATION_CROSSFADE_SECONDS + 0.1;
    assert!(
        invalid
            .validate()
            .unwrap_err()
            .contains("Model group 0 has invalid data")
    );
    fs::remove_dir_all(scene_directory).unwrap();
}

#[test]
fn saves_nested_model_group_hierarchy_and_rejects_cycles() {
    let scene_directory = std::env::temp_dir().join(format!(
        "bone-smashing-nested-scene-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&scene_directory).unwrap();
    let model_path = scene_directory.join("model.glb");
    fs::write(&model_path, b"model placeholder").unwrap();
    let mut world = World::new();
    let parent = world.add_empty_node("Parent", Transform::default());
    let child = world.add_model_group("Child", model_path.clone(), Transform::default());
    world.set_model_group_parent(child, Some(parent)).unwrap();
    let gltf_node = world.add_empty_node("glTF node", Transform::default());
    world.set_gltf_node_index(gltf_node, Some(4)).unwrap();
    world
        .set_model_group_parent(gltf_node, Some(child))
        .unwrap();
    let object_id = world
        .add_group_object(
            child,
            RenderObject::new(Transform::default(), MeshId(0), MaterialId(0))
                .with_asset_source(model_path, 0),
        )
        .unwrap();
    world
        .set_object_parent_node(object_id, Some(gltf_node))
        .unwrap();

    let file = SceneFile::from_world(&world, &scene_directory.join("scene.bse-scene")).unwrap();
    assert_eq!(file.version, SCENE_FORMAT_VERSION);
    assert_eq!(file.groups[0].parent_group, None);
    assert_eq!(file.groups[0].path, None);
    assert_eq!(file.groups[1].parent_group, Some(0));
    assert!(file.groups[1].path.is_some());
    assert_eq!(file.groups[2].parent_group, Some(1));
    assert_eq!(file.groups[2].gltf_node_index, Some(4));
    assert_eq!(file.objects[0].parent_node, Some(2));
    let encoded = serde_json::to_vec(&file).unwrap();
    let decoded: SceneFile = serde_json::from_slice(&encoded).unwrap();
    decoded.validate().unwrap();
    let assets = decoded
        .groups
        .iter()
        .filter_map(|group| {
            group.path.as_ref().map(|path| {
                let path = PathBuf::from(path);
                (
                    path.clone(),
                    vec![
                        RenderObject::new(Transform::default(), MeshId(0), MaterialId(0))
                            .with_asset_source(path, 0),
                    ],
                )
            })
        })
        .collect();
    let rebuilt = build_world(&decoded, 1, 1, assets).unwrap();
    let rebuilt_parent = rebuilt.model_group_ids()[0];
    let rebuilt_child = rebuilt.model_group_ids()[1];
    let rebuilt_gltf_node = rebuilt.model_group_ids()[2];
    assert!(
        rebuilt
            .model_group(rebuilt_parent)
            .unwrap()
            .source_path
            .is_none()
    );
    assert_eq!(
        rebuilt.model_group_parent(rebuilt_child),
        Some(rebuilt_parent)
    );
    assert_eq!(rebuilt.gltf_node_index(rebuilt_gltf_node), Some(4));
    assert_eq!(
        rebuilt.model_group_parent(rebuilt_gltf_node),
        Some(rebuilt_child)
    );
    assert_eq!(rebuilt.objects()[0].parent_node(), Some(rebuilt_gltf_node));

    let mut cyclic = decoded;
    cyclic.groups[0].parent_group = Some(1);
    assert!(
        cyclic
            .validate()
            .unwrap_err()
            .contains("hierarchy contains a cycle")
    );
    fs::remove_dir_all(scene_directory).unwrap();
}

#[test]
fn migrates_version_four_scenes_without_parent_fields() {
    let scene_directory = std::env::temp_dir().join(format!(
        "bone-smashing-v4-scene-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&scene_directory).unwrap();
    let scene_path = scene_directory.join("legacy.bse-scene");
    fs::write(&scene_path, br#"{"version":4,"objects":[]}"#).unwrap();

    let loaded = load_scene(&scene_path).unwrap();

    assert_eq!(loaded.file.version, SCENE_FORMAT_VERSION);
    assert!(loaded.file.groups.is_empty());
    fs::remove_dir_all(scene_directory).unwrap();
}

#[test]
fn migrates_version_seven_scenes_to_current_format() {
    let scene_directory = std::env::temp_dir().join(format!(
        "bone-smashing-v7-scene-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&scene_directory).unwrap();
    let scene_path = scene_directory.join("legacy.bse-scene");
    fs::write(&scene_path, br#"{"version":7,"objects":[]}"#).unwrap();

    let loaded = load_scene(&scene_path).unwrap();

    assert_eq!(loaded.file.version, SCENE_FORMAT_VERSION);
    assert!(loaded.file.groups.is_empty());
    fs::remove_dir_all(scene_directory).unwrap();
}

#[test]
fn migrates_version_eight_scenes_to_current_format() {
    let scene_directory = std::env::temp_dir().join(format!(
        "bone-smashing-v8-scene-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&scene_directory).unwrap();
    let scene_path = scene_directory.join("legacy.bse-scene");
    fs::write(&scene_path, br#"{"version":8,"objects":[]}"#).unwrap();

    let loaded = load_scene(&scene_path).unwrap();

    assert_eq!(loaded.file.version, SCENE_FORMAT_VERSION);
    assert!(loaded.file.groups.is_empty());
    fs::remove_dir_all(scene_directory).unwrap();
}

#[test]
fn migrates_version_five_scenes_with_model_paths() {
    let scene_directory = std::env::temp_dir().join(format!(
        "bone-smashing-v5-scene-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&scene_directory).unwrap();
    let model_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("models")
        .join("sample.obj");
    fs::copy(model_path, scene_directory.join("sample.obj")).unwrap();
    let scene_path = scene_directory.join("legacy.bse-scene");
    fs::write(
        &scene_path,
        br#"{"version":5,"groups":[{"name":"Model","path":"sample.obj","parent_group":null,"position":[0,0,0],"rotation":[0,0,0,1],"scale":[1,1,1]}],"objects":[]}"#,
    )
    .unwrap();

    let loaded = load_scene(&scene_path).unwrap();

    assert_eq!(loaded.file.version, SCENE_FORMAT_VERSION);
    assert!(
        loaded.file.groups[0]
            .path
            .as_deref()
            .unwrap()
            .ends_with("sample.obj")
    );
    fs::remove_dir_all(scene_directory).unwrap();
}

#[test]
fn saves_and_loads_scene_with_referenced_obj() {
    let model_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("models")
        .join("sample.obj");
    let scene_directory = std::env::temp_dir().join(format!(
        "bone-smashing-scene-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&scene_directory).unwrap();
    let copied_model_path = scene_directory.join("sample.obj");
    fs::copy(model_path, &copied_model_path).unwrap();
    let scene_path = scene_directory.join("test.bse-scene");
    let mut world = World::new();
    let group = world.add_model_group(
        "Vehicle",
        copied_model_path.clone(),
        Transform::from_translation(Vec3::new(4.0, 0.0, 0.0)),
    );
    world
        .add_group_object(
            group,
            RenderObject::new(
                Transform::new(
                    Vec3::new(1.0, 2.0, 3.0),
                    Quat::from_rotation_y(0.5),
                    Vec3::splat(2.0),
                ),
                MeshId(7),
                MaterialId(9),
            )
            .with_asset_source(copied_model_path, 0),
        )
        .unwrap();

    let file = SceneFile::from_world(&world, &scene_path).unwrap();
    assert!(matches!(
        &file.objects[0].source,
        SceneObjectSource::Asset { path, .. } if path == "sample.obj"
    ));
    file.write(&scene_path).unwrap();
    let loaded = load_scene(&scene_path).unwrap();
    let resolved_model_path = match &loaded.file.objects[0].source {
        SceneObjectSource::Asset { path, .. } => PathBuf::from(path),
        SceneObjectSource::BuiltIn { .. } => unreachable!(),
    };
    let mut instances = HashMap::new();
    instances.insert(
        resolved_model_path.clone(),
        vec![
            RenderObject::new(Transform::default(), MeshId(20), MaterialId(8))
                .with_asset_source(resolved_model_path, 0),
        ],
    );
    let rebuilt = build_world(&loaded.file, 3, 6, instances).unwrap();
    let rebuilt_object = &rebuilt.objects()[0];
    let world_position = rebuilt
        .group_model_matrix(rebuilt_object)
        .transform_point3(Vec3::ZERO);
    fs::remove_file(&scene_path).unwrap();
    fs::remove_file(scene_directory.join("sample.obj")).unwrap();
    fs::remove_dir(scene_directory).unwrap();
    assert_eq!(loaded.assets.len(), 1);
    assert_eq!(loaded.file.objects.len(), 1);
    assert_eq!(loaded.file.groups.len(), 1);
    assert_eq!(loaded.file.groups[0].name, "Vehicle");
    assert_eq!(loaded.file.groups[0].position, [4.0, 0.0, 0.0]);
    assert_eq!(loaded.file.objects[0].position, [1.0, 2.0, 3.0]);
    assert_eq!(
        loaded.file.objects[0].model_group,
        Some(0),
        "The part must stay attached to its model group"
    );
    assert_eq!(rebuilt.objects()[0].mesh_id, MeshId(20));
    assert_eq!(rebuilt.objects()[0].material_id, MaterialId(8));
    assert_eq!(
        rebuilt.objects()[0].transform.position,
        Vec3::new(1.0, 2.0, 3.0)
    );
    assert_eq!(world_position, Vec3::new(5.0, 2.0, 3.0));
    assert!(matches!(
        &loaded.file.objects[0].source,
        SceneObjectSource::Asset {
            instance_index: 0,
            path,
        } if Path::new(path).is_absolute()
    ));
}

#[test]
fn saved_group_indices_remain_valid_after_a_group_is_deleted() {
    let scene_directory = std::env::temp_dir().join(format!(
        "bone-smashing-group-ids-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&scene_directory).unwrap();
    let model_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("models")
        .join("sample.obj");
    let copied_model_path = scene_directory.join("sample.obj");
    fs::copy(model_path, &copied_model_path).unwrap();

    let mut world = World::new();
    let removed = world.add_model_group("Removed", copied_model_path.clone(), Transform::default());
    world.remove_model_group(removed).unwrap();
    let surviving =
        world.add_model_group("Surviving", copied_model_path.clone(), Transform::default());
    world
        .add_group_object(
            surviving,
            RenderObject::new(Transform::default(), MeshId(0), MaterialId(0))
                .with_asset_source(copied_model_path, 0),
        )
        .unwrap();

    let file = SceneFile::from_world(&world, &scene_directory.join("test.bse-scene")).unwrap();

    assert_eq!(file.groups.len(), 1);
    assert_eq!(file.objects[0].model_group, Some(0));
    fs::remove_dir_all(scene_directory).unwrap();
}

#[test]
fn saves_and_loads_camera_render_material_and_environment_settings() {
    let scene_directory = std::env::temp_dir().join(format!(
        "bone-smashing-editor-state-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&scene_directory).unwrap();
    let environment_path = scene_directory.join("studio.hdr");
    fs::write(&environment_path, b"test environment path").unwrap();
    let scene_path = scene_directory.join("scene.bse-scene");
    let camera = Camera {
        eye: Vec3::new(1.0, 3.0, 5.0),
        yaw: -1.2,
        pitch: -0.25,
        up: Vec3::Y,
        aspect: 16.0 / 9.0,
    };
    let settings = RendererSettings {
        exposure_ev: 1.25,
        render_scale: 0.75,
        adaptive_render_scale: false,
        occlusion_culling: false,
        shadow_pcf_samples: 8,
        ..RendererSettings::default()
    };
    let params = MaterialParams {
        roughness: 0.37,
        metallic: 0.62,
        ..MaterialParams::default()
    };
    let mut world = World::new();
    world.add_object(
        RenderObject::new(Transform::default(), MeshId(0), MaterialId(0)).with_occluder(true),
    );

    let mut file = SceneFile::from_world(&world, &scene_path).unwrap();
    file.capture_editor_state(
        &world,
        &scene_path,
        &camera,
        settings,
        Some(&environment_path),
        &[params],
    )
    .unwrap();
    assert_eq!(
        file.environment.as_ref().unwrap().path.as_deref(),
        Some("studio.hdr")
    );
    file.write(&scene_path).unwrap();

    let loaded = load_scene(&scene_path).unwrap();
    let saved_camera = loaded.file.camera.as_ref().unwrap();
    assert_eq!(saved_camera.position, camera.eye.to_array());
    assert_eq!(saved_camera.yaw, camera.yaw);
    assert_eq!(saved_camera.pitch, camera.pitch);
    assert_eq!(
        loaded.file.renderer_settings.unwrap(),
        SceneRendererSettings::from(settings)
    );
    assert_eq!(
        loaded.file.objects[0].material_override.unwrap().roughness,
        0.37
    );
    assert_eq!(
        loaded.file.objects[0].material_override.unwrap().metallic,
        0.62
    );
    assert!(loaded.file.objects[0].occluder);
    assert_eq!(
        loaded.file.environment.unwrap().path.as_deref(),
        Some(
            fs::canonicalize(environment_path)
                .unwrap()
                .to_str()
                .unwrap()
        )
    );
    fs::remove_dir_all(scene_directory).unwrap();
}

#[test]
fn multiple_components_round_trip_for_objects_and_groups() {
    let mut world = World::new();
    let group_id = world.add_empty_node("Root", Transform::default());
    world
        .set_model_group_components(
            group_id,
            vec![
                ObjectComponent::CapsuleCollider {
                    center: [0.0; 3],
                    radius: 0.25,
                    half_height: 0.5,
                },
                ObjectComponent::PhysicsBody {
                    velocity: [0.0; 3],
                    gravity: 9.81,
                    grounded: false,
                },
            ],
        )
        .unwrap();
    let object_id = world.add_object(
        RenderObject::new(Transform::default(), MeshId(0), MaterialId(0)).with_name("Spinner"),
    );
    world.add_object(
        RenderObject::new(
            Transform::from_translation(Vec3::new(3.0, 0.0, 0.0)),
            MeshId(0),
            MaterialId(0),
        )
        .with_name("Door"),
    );
    world
        .set_object_components(
            object_id,
            vec![
                ObjectComponent::Spin {
                    axis: [0.0, 1.0, 0.0],
                    degrees_per_second: 45.0,
                },
                ObjectComponent::MoveTo {
                    target_position: [1.0, 0.0, 0.0],
                    speed: 2.5,
                },
                ObjectComponent::BoxCollider {
                    center: [0.0, 0.25, 0.0],
                    half_extents: [0.5, 0.75, 0.5],
                },
                ObjectComponent::SphereCollider {
                    center: [0.0, 1.0, 0.0],
                    radius: 0.25,
                },
                ObjectComponent::CapsuleCollider {
                    center: [1.0, 0.0, 0.0],
                    radius: 0.25,
                    half_height: 0.5,
                },
                ObjectComponent::TriggerObjectAction {
                    target_index: 1,
                    target_name: "Door".to_owned(),
                    target_is_model_group: false,
                    active_on_start: true,
                    active_on_enter: false,
                    active_on_exit: true,
                },
            ],
        )
        .unwrap();
    let scene_path = std::env::temp_dir().join("bone_smashing_spin_component.bse-scene");
    let file = SceneFile::from_world(&world, &scene_path).unwrap();
    let rebuilt = crate::scene::build::build_world(&file, 1, 1, HashMap::new()).unwrap();
    assert_eq!(
        rebuilt.objects()[0].components(),
        &[
            ObjectComponent::Spin {
                axis: [0.0, 1.0, 0.0],
                degrees_per_second: 45.0,
            },
            ObjectComponent::MoveTo {
                target_position: [1.0, 0.0, 0.0],
                speed: 2.5,
            },
            ObjectComponent::BoxCollider {
                center: [0.0, 0.25, 0.0],
                half_extents: [0.5, 0.75, 0.5],
            },
            ObjectComponent::SphereCollider {
                center: [0.0, 1.0, 0.0],
                radius: 0.25,
            },
            ObjectComponent::CapsuleCollider {
                center: [1.0, 0.0, 0.0],
                radius: 0.25,
                half_height: 0.5,
            },
            ObjectComponent::TriggerObjectAction {
                target_index: 1,
                target_name: "Door".to_owned(),
                target_is_model_group: false,
                active_on_start: true,
                active_on_enter: false,
                active_on_exit: true,
            },
        ]
    );
    let colliders = rebuilt.physics_colliders().unwrap();
    assert_eq!(colliders.len(), 4);
    assert_eq!(colliders[0].center, Vec3::ZERO);
    assert_eq!(
        colliders[0].shape,
        crate::physics::ColliderShape::Capsule {
            radius: 0.25,
            half_height: 0.5,
        }
    );
    assert_eq!(colliders[1].center, Vec3::new(0.0, 0.25, 0.0));
    assert_eq!(colliders[1].half_extents, Vec3::new(0.5, 0.75, 0.5));
    assert_eq!(
        colliders[2].shape,
        crate::physics::ColliderShape::Sphere { radius: 0.25 }
    );
    assert_eq!(
        colliders[3].shape,
        crate::physics::ColliderShape::Capsule {
            radius: 0.25,
            half_height: 0.5
        }
    );
    assert_eq!(
        rebuilt.model_group_components(ModelGroupId(0)),
        Some(
            &[
                ObjectComponent::CapsuleCollider {
                    center: [0.0; 3],
                    radius: 0.25,
                    half_height: 0.5,
                },
                ObjectComponent::PhysicsBody {
                    velocity: [0.0; 3],
                    gravity: 9.81,
                    grounded: false,
                },
            ][..]
        )
    );
}

#[test]
fn version_eleven_single_component_scene_remains_loadable() {
    let mut world = World::new();
    let id = world.add_object(RenderObject::new(
        Transform::default(),
        MeshId(0),
        MaterialId(0),
    ));
    world
        .set_object_components(
            id,
            vec![ObjectComponent::Spin {
                axis: [0.0, 1.0, 0.0],
                degrees_per_second: 30.0,
            }],
        )
        .unwrap();
    let mut value = serde_json::to_value(
        SceneFile::from_world(
            &world,
            &std::env::temp_dir().join("legacy_component_scene.bse-scene"),
        )
        .unwrap(),
    )
    .unwrap();
    value["version"] = serde_json::json!(11);
    let object = value["objects"][0].as_object_mut().unwrap();
    let components = object.remove("components").unwrap();
    object.insert("component".to_owned(), components[0].clone());

    let mut loaded: SceneFile = serde_json::from_value(value).unwrap();
    assert_eq!(loaded.version, 11);
    loaded.version = SCENE_FORMAT_VERSION;
    loaded.validate().unwrap();
    assert_eq!(loaded.objects[0].components.len(), 1);
    assert!(matches!(
        loaded.objects[0].components[0],
        ObjectComponent::Spin { .. }
    ));
}

#[test]
fn rebuilds_builtin_objects_from_scene_data() {
    let file = SceneFile {
        version: SCENE_FORMAT_VERSION,
        groups: Vec::new(),
        lights: Vec::new(),
        objects: vec![SceneObject {
            source: SceneObjectSource::BuiltIn {
                mesh_id: 2,
                material_id: 5,
            },
            model_group: None,
            parent_node: None,
            name: String::new(),
            occluder: true,
            position: [1.0, 2.0, 3.0],
            rotation: Quat::IDENTITY.to_array(),
            scale: [2.0, 2.0, 2.0],
            material_override: None,
            morph_weights: Vec::new(),
            components: Vec::new(),
        }],
        camera: None,
        renderer_settings: None,
        environment: None,
    };
    let world = build_world(&file, 3, 6, HashMap::new()).unwrap();

    assert_eq!(world.objects().len(), 1);
    assert_eq!(world.objects()[0].mesh_id, MeshId(2));
    assert_eq!(world.objects()[0].material_id, MaterialId(5));
    assert!(world.objects()[0].is_occluder());
    assert_eq!(
        world.objects()[0].transform.position,
        Vec3::new(1.0, 2.0, 3.0)
    );
}

#[test]
fn local_lights_test_scene_loads_model_lights_and_night_environment() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("scenes")
        .join("local_lights_test.bse-scene");
    let loaded = load_scene(&path).unwrap();

    assert_eq!(loaded.assets.len(), 1);
    assert_eq!(loaded.file.groups.len(), 1);
    assert_eq!(loaded.file.lights.len(), 3);
    assert_eq!(
        loaded.file.lights[0].kind,
        crate::scene::LocalLightKind::Point
    );
    assert_eq!(
        loaded.file.lights[1].kind,
        crate::scene::LocalLightKind::Spot
    );
    assert!(loaded.file.lights.iter().all(|light| !light.casts_shadows));
    assert_eq!(loaded.file.version, SCENE_FORMAT_VERSION);
    let environment_path = loaded
        .file
        .environment
        .as_ref()
        .and_then(|environment| environment.path.as_deref())
        .unwrap();
    assert_eq!(
        Path::new(environment_path)
            .file_name()
            .and_then(|name| name.to_str()),
        Some("dikhololo_night_2k.hdr")
    );
    assert_eq!(loaded.file.objects.len(), 11);

    let hdr = image::ImageReader::open(Path::new(environment_path))
        .unwrap()
        .decode()
        .unwrap()
        .into_rgb32f();
    assert_eq!(hdr.width(), hdr.height() * 2);
}

#[test]
fn evening_cafe_scene_loads_polyhaven_assets() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("scenes")
        .join("evening_cafe.bse-scene");
    let loaded = load_scene(&path).unwrap();

    assert_eq!(loaded.file.version, SCENE_FORMAT_VERSION);
    assert_eq!(loaded.file.groups.len(), 8);
    assert_eq!(loaded.file.objects.len(), 21);
    assert_eq!(loaded.file.lights.len(), 4);
    assert_eq!(loaded.assets.len(), 8);
    assert!(loaded.file.camera.is_some());
    assert_eq!(
        loaded.file.groups[7]
            .animation
            .as_ref()
            .map(|animation| animation.clip_index),
        Some(0)
    );
    assert_eq!(
        loaded
            .file
            .groups
            .iter()
            .filter(|group| group
                .path
                .as_deref()
                .is_some_and(|path| path.contains("PolyHaven")))
            .count(),
        7
    );
    let settings = loaded.file.renderer_settings.unwrap();
    assert!(settings.shadows_enabled);
    assert!(!settings.adaptive_render_scale);
    let shadow_casters: Vec<_> = loaded
        .file
        .lights
        .iter()
        .filter(|light| light.casts_shadows)
        .collect();
    assert_eq!(shadow_casters.len(), 2);
    assert!(
        shadow_casters
            .iter()
            .all(|light| light.kind == crate::scene::LocalLightKind::Spot)
    );
    assert!(
        loaded
            .file
            .environment
            .as_ref()
            .and_then(|environment| environment.path.as_deref())
            .is_some_and(|path| path.ends_with("dikhololo_night_2k.hdr"))
    );
}

#[test]
fn city_at_sunset_scene_references_available_assets_and_valid_hdr() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("scenes")
        .join("city_at_sunset.bse-scene");
    let bytes = fs::read(&path).unwrap();
    let mut file: SceneFile = serde_json::from_slice(&bytes).unwrap();
    if matches!(file.version, 1..=12) {
        file.version = SCENE_FORMAT_VERSION;
    }
    file.validate().unwrap();

    assert_eq!(file.groups.len(), 3);
    assert_eq!(file.lights.len(), 4);
    assert_eq!(file.objects.len(), 758);
    assert_eq!(file.version, SCENE_FORMAT_VERSION);
    let m4_parts: Vec<_> = file
        .objects
        .iter()
        .filter_map(|object| match &object.source {
            SceneObjectSource::Asset {
                path,
                instance_index,
            } if path.ends_with("M4Weapon.glb") => Some(*instance_index),
            _ => None,
        })
        .collect();
    assert_eq!(m4_parts, (0..9).collect::<Vec<_>>());
    let asphalt = file
        .objects
        .iter()
        .find(|object| object.name == "Asphalt street apron")
        .unwrap();
    assert!(matches!(
        &asphalt.source,
        SceneObjectSource::BuiltIn {
            mesh_id: 1,
            material_id: 0
        }
    ));
    let shadow_casters: Vec<_> = file
        .lights
        .iter()
        .filter(|light| light.casts_shadows)
        .collect();
    assert_eq!(shadow_casters.len(), 2);
    assert!(
        shadow_casters
            .iter()
            .all(|light| light.kind == crate::scene::LocalLightKind::Spot)
    );
    assert!(file.renderer_settings.unwrap().shadows_enabled);

    let scene_directory = path.parent().unwrap();
    for group in &file.groups {
        let model_path = group.path.as_deref().unwrap();
        assert!(
            scene_directory.join(model_path).is_file(),
            "Scene model does not exist: {model_path}"
        );
    }

    let environment_path = file
        .environment
        .as_ref()
        .and_then(|environment| environment.path.as_deref())
        .unwrap();
    let hdr_path = scene_directory.join(environment_path);
    let hdr = image::ImageReader::open(&hdr_path)
        .unwrap()
        .decode()
        .unwrap()
        .into_rgb32f();
    assert_eq!(hdr.width(), hdr.height() * 2);
}

#[test]
fn spotlight_shadow_gallery_scene_loads_with_two_shadow_casting_spotlights() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("scenes")
        .join("spotlight_shadow_gallery.bse-scene");
    let loaded = load_scene(&path).unwrap();
    let shadow_casters: Vec<_> = loaded
        .file
        .lights
        .iter()
        .filter(|light| light.casts_shadows)
        .collect();

    assert_eq!(loaded.assets.len(), 1);
    assert_eq!(shadow_casters.len(), 2);
    assert_eq!(shadow_casters[0].kind, crate::scene::LocalLightKind::Spot);
    assert!(loaded.file.renderer_settings.unwrap().shadows_enabled);
}

#[test]
fn renderer_feature_test_scene_loads_integrated_rendering_features() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("scenes")
        .join("renderer_feature_test.bse-scene");
    let loaded = load_scene(&path).unwrap();

    assert_eq!(loaded.assets.len(), 3);
    assert_eq!(loaded.file.groups.len(), 3);
    assert_eq!(loaded.file.lights.len(), 4);
    assert_eq!(loaded.file.objects.len(), 14);
    assert!(
        loaded
            .file
            .lights
            .iter()
            .any(|light| { light.kind == crate::scene::LocalLightKind::Point })
    );
    assert!(
        loaded
            .file
            .lights
            .iter()
            .any(|light| { light.kind == crate::scene::LocalLightKind::Spot })
    );

    let built_in_materials = loaded
        .file
        .objects
        .iter()
        .filter_map(|object| match &object.source {
            SceneObjectSource::BuiltIn { material_id, .. } => Some(*material_id),
            SceneObjectSource::Asset { .. } => None,
        })
        .collect::<Vec<_>>();
    for material_id in 1..=5 {
        assert!(built_in_materials.contains(&material_id));
    }

    assert_eq!(
        loaded.file.groups[1]
            .animation
            .as_ref()
            .map(|animation| animation.clip_index),
        Some(2)
    );
    assert!(
        loaded.file.groups[1]
            .animation
            .as_ref()
            .is_some_and(|animation| animation.playing && animation.looping)
    );

    let boombox = loaded
        .assets
        .iter()
        .find_map(|(asset_path, asset)| {
            asset_path
                .ends_with(Path::new("BoomBox").join("BoomBox.glb"))
                .then_some(asset)
        })
        .unwrap();
    let ParsedAsset::Gltf(boombox) = boombox else {
        panic!("Boom Box fixture must load as glTF");
    };
    assert!(boombox.instance_count() > 0);
    assert!(boombox.materials.iter().any(|material| {
        material.emissive_image.is_some() || material.emissive_factor != [0.0; 3]
    }));

    let environment_path = loaded
        .file
        .environment
        .as_ref()
        .and_then(|environment| environment.path.as_deref())
        .unwrap();
    assert_eq!(
        Path::new(environment_path)
            .file_name()
            .and_then(|name| name.to_str()),
        Some("dikhololo_night_2k.hdr")
    );

    let settings = loaded.file.renderer_settings.unwrap();
    assert!(settings.shadows_enabled);
    assert_eq!(settings.shadow_pcf_samples, 8);
    assert_eq!(settings.render_scale, 1.0);
    assert_eq!(settings.msaa_samples, 4);
    assert!(settings.unlocked_fps);
}

#[test]
fn test_scene_loads_boom_box_and_lights() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("scenes")
        .join("test.bse-scene");
    let loaded = load_scene(&path).unwrap();

    assert_eq!(loaded.assets.len(), 1);
    assert_eq!(loaded.file.groups.len(), 1);
    assert_eq!(loaded.file.lights.len(), 7);
    assert_eq!(loaded.file.objects.len(), 15);
    assert_eq!(
        Path::new(loaded.file.groups[0].path.as_deref().unwrap())
            .file_name()
            .and_then(|name| name.to_str()),
        Some("BoomBox.glb")
    );
    let ParsedAsset::Gltf(model) = loaded.assets.values().next().unwrap() else {
        panic!("Boom Box test scene must load as glTF");
    };
    assert!(model.instance_count() > 0);
    assert!(model.materials.iter().any(|material| {
        material.emissive_image.is_some() || material.emissive_factor != [0.0; 3]
    }));
}

#[test]
fn mesa_relay_stress_scene_loads_dense_assets_lights_and_environment() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("scenes")
        .join("mesa_relay_stress.bse-scene");
    let loaded = load_scene(&path).unwrap();

    assert_eq!(loaded.file.objects.len(), 1167);
    assert_eq!(loaded.file.groups.len(), 13);
    assert_eq!(loaded.file.lights.len(), MAX_LOCAL_LIGHTS);
    assert_eq!(loaded.assets.len(), 3);
    assert_eq!(
        loaded
            .file
            .groups
            .iter()
            .filter(|group| group.animation.is_some())
            .count(),
        12
    );
    assert!(
        loaded
            .file
            .objects
            .iter()
            .filter(|object| {
                matches!(
                    object.source,
                    SceneObjectSource::BuiltIn { material_id: 5, .. }
                )
            })
            .count()
            >= 100
    );

    let settings = loaded.file.renderer_settings.unwrap();
    assert_eq!(settings.msaa_samples, 1);
    assert_eq!(settings.shadow_pcf_samples, 8);
    assert_eq!(settings.render_scale, 1.0);
    assert!(settings.shadows_enabled);

    let environment_path = loaded
        .file
        .environment
        .as_ref()
        .and_then(|environment| environment.path.as_deref())
        .unwrap();
    assert_eq!(
        Path::new(environment_path)
            .file_name()
            .and_then(|name| name.to_str()),
        Some("dikhololo_night_2k.hdr")
    );
}

#[test]
fn benchmark_scene_fixture_has_fixed_scene_camera_and_render_settings() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("scenes")
        .join("benchmark.bse-scene");
    let loaded = load_scene(&path).unwrap();

    assert!(loaded.assets.is_empty());
    assert_eq!(loaded.file.objects.len(), 4);
    let camera = loaded.file.camera.as_ref().unwrap();
    assert_eq!(camera.position, [0.0, 2.0, 6.0]);
    assert_eq!(camera.yaw, -std::f32::consts::FRAC_PI_2);
    assert_eq!(camera.pitch, -15.0_f32.to_radians());
    let settings = loaded.file.renderer_settings.unwrap();
    assert!(settings.shadows_enabled);
    assert_eq!(settings.shadow_pcf_samples, 8);
    assert_eq!(settings.render_scale, 1.0);
    assert_eq!(settings.msaa_samples, 1);
    assert!(settings.unlocked_fps);
    assert_eq!(settings.key_light_yaw_degrees, -142.0);
    assert_eq!(settings.key_light_elevation_degrees, -53.0);
    assert_eq!(settings.exposure_ev, -0.5);

    let world = build_world(
        &loaded.file,
        crate::core::MESH_SPHERE.0 + 1,
        crate::core::MATERIAL_GLASS.0 + 1,
        HashMap::new(),
    )
    .unwrap();
    assert_eq!(world.objects()[0].mesh_id, crate::core::MESH_PLANE);
    assert_eq!(world.objects()[1].mesh_id, crate::core::MESH_SPHERE);
    assert_eq!(world.objects()[1].material_id, crate::core::MATERIAL_GOLD);
    assert_eq!(world.objects()[2].material_id, crate::core::MATERIAL_SILVER);
    assert_eq!(world.objects()[3].material_id, crate::core::MATERIAL_GLASS);
    assert_eq!(
        world.objects()[1].transform.position,
        Vec3::new(-2.0, -0.32, 0.0)
    );
    assert_eq!(world.objects()[1].transform.scale, Vec3::splat(0.68));
}

#[test]
fn occlusion_culling_showcase_loads_its_wall_and_hidden_model_grid() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("scenes")
        .join("occlusion_culling_showcase.bse-scene");
    let loaded = load_scene(&path).unwrap();

    assert_eq!(loaded.file.groups.len(), 4);
    assert_eq!(loaded.file.objects.len(), 31);
    assert_eq!(
        loaded
            .file
            .objects
            .iter()
            .filter(|object| object.model_group == Some(1))
            .count(),
        15
    );
    assert_eq!(
        loaded
            .file
            .objects
            .iter()
            .filter(|object| object.occluder)
            .count(),
        1
    );
    assert!(
        loaded
            .file
            .objects
            .iter()
            .filter(|object| matches!(
                &object.source,
                SceneObjectSource::BuiltIn {
                    mesh_id,
                    material_id,
                }
                if *mesh_id == MESH_CUBE.0 && *material_id == MATERIAL_DEFAULT.0
            ))
            .count()
            >= 1
    );
}

#[test]
fn renderer_smoke_scene_is_self_contained_and_loads_hdr_environment() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("scenes")
        .join("renderer_smoke.bse-scene");
    let loaded = load_scene(&path).unwrap();

    assert!(loaded.assets.is_empty());
    assert_eq!(loaded.file.objects.len(), 6);
    assert_eq!(loaded.file.lights.len(), 2);
    assert!(
        loaded
            .file
            .lights
            .iter()
            .any(|light| light.kind == LocalLightKind::Spot && light.casts_shadows)
    );
    let material_ids: HashSet<_> = loaded
        .file
        .objects
        .iter()
        .filter_map(|object| match &object.source {
            SceneObjectSource::BuiltIn { material_id, .. } => Some(*material_id),
            SceneObjectSource::Asset { .. } => None,
        })
        .collect();
    assert_eq!(material_ids, HashSet::from([0, 1, 2, 3, 4, 5]));
    let environment_path = loaded
        .file
        .environment
        .as_ref()
        .and_then(|environment| environment.path.as_deref())
        .unwrap();
    assert!(Path::new(environment_path).ends_with("assets/environments/dikhololo_night_2k.hdr"));
    assert!(Path::new(environment_path).is_file());
}

#[test]
fn flight_helmet_test_scene_loads_all_pbr_parts_and_textures() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("scenes")
        .join("flight_helmet_test.bse-scene");
    let loaded = load_scene(&path).unwrap();

    assert_eq!(loaded.file.groups.len(), 1);
    assert_eq!(loaded.file.objects.len(), 7);
    assert_eq!(loaded.assets.len(), 1);
    let SceneObjectSource::Asset {
        path: object_path, ..
    } = &loaded.file.objects[1].source
    else {
        panic!("Flight Helmet model part must reference the imported asset");
    };
    assert_eq!(
        loaded.file.groups[0].path.as_deref().unwrap(),
        object_path.as_str()
    );
    let ParsedAsset::Gltf(model) = loaded.assets.values().next().unwrap() else {
        panic!("Flight Helmet fixture must load as glTF");
    };
    assert_eq!(model.instance_count(), 6);
    assert_eq!(model.primitives.len(), 6);
    assert_eq!(model.materials.len(), 7);
    assert_eq!(model.images.len(), 15);

    let settings = loaded.file.renderer_settings.unwrap();
    assert!(settings.shadows_enabled);
    assert_eq!(settings.shadow_pcf_samples, 8);
    assert_eq!(settings.render_scale, 1.0);
    assert_eq!(settings.msaa_samples, 1);
}

#[test]
fn animation_crossfade_scene_loads_fox_and_rigged_figure() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("scenes")
        .join("animation_crossfade_test.bse-scene");
    let loaded = load_scene(&path).unwrap();

    assert_eq!(loaded.file.groups.len(), 4);
    assert_eq!(loaded.file.objects.len(), 5);
    assert_eq!(loaded.assets.len(), 2);
    assert_eq!(
        loaded
            .file
            .groups
            .iter()
            .map(|group| group.animation.unwrap().clip_index)
            .collect::<Vec<_>>(),
        [0, 1, 2, 0]
    );
    assert!(loaded.file.groups.iter().all(|group| {
        let animation = group.animation.unwrap();
        animation.playing && animation.looping && animation.crossfade_duration == 0.45
    }));
    assert!(loaded.file.groups[..3].iter().all(|group| {
        group
            .path
            .as_deref()
            .is_some_and(|path| Path::new(path).ends_with(Path::new("Fox").join("Fox.glb")))
    }));
    assert!(loaded.file.groups[3].path.as_deref().is_some_and(|path| {
        Path::new(path).ends_with(Path::new("RiggedFigure").join("RiggedFigure.glb"))
    }));
    let fox_model = loaded
        .assets
        .iter()
        .find_map(|(path, asset)| {
            path.ends_with(Path::new("Fox").join("Fox.glb"))
                .then_some(asset)
        })
        .unwrap();
    let ParsedAsset::Gltf(fox_model) = fox_model else {
        panic!("Fox fixture must load as glTF");
    };
    assert!(fox_model.instance_count() > 0);
    let rigged_figure = loaded
        .assets
        .iter()
        .find_map(|(path, asset)| {
            path.ends_with(Path::new("RiggedFigure").join("RiggedFigure.glb"))
                .then_some(asset)
        })
        .unwrap();
    let ParsedAsset::Gltf(rigged_figure) = rigged_figure else {
        panic!("Rigged Figure fixture must load as glTF");
    };
    assert!(rigged_figure.instance_count() > 0);
    assert!(
        loaded
            .file
            .objects
            .iter()
            .skip(1)
            .enumerate()
            .all(|(index, object)| object.model_group == Some(index))
    );
}

#[test]
fn rejects_unsupported_versions_and_non_finite_transforms() {
    let mut file = SceneFile {
        version: SCENE_FORMAT_VERSION + 1,
        groups: Vec::new(),
        lights: Vec::new(),
        objects: Vec::new(),
        camera: None,
        renderer_settings: None,
        environment: None,
    };
    assert!(
        file.validate()
            .unwrap_err()
            .contains("Unsupported scene version")
    );

    file.version = SCENE_FORMAT_VERSION;
    file.objects.push(SceneObject {
        source: SceneObjectSource::BuiltIn {
            mesh_id: 0,
            material_id: 0,
        },
        model_group: None,
        parent_node: None,
        name: String::new(),
        occluder: false,
        position: [f32::NAN, 0.0, 0.0],
        rotation: Quat::IDENTITY.to_array(),
        scale: Vec3::ONE.to_array(),
        material_override: None,
        morph_weights: Vec::new(),
        components: Vec::new(),
    });
    assert!(file.validate().unwrap_err().contains("invalid transform"));
}

#[test]
fn rejects_non_finite_morph_weights_and_accepts_large_valid_arrays() {
    let mut file = SceneFile {
        version: SCENE_FORMAT_VERSION,
        groups: Vec::new(),
        lights: Vec::new(),
        objects: vec![SceneObject {
            source: SceneObjectSource::BuiltIn {
                mesh_id: 0,
                material_id: 0,
            },
            model_group: None,
            parent_node: None,
            name: String::new(),
            occluder: false,
            position: Vec3::ZERO.to_array(),
            rotation: Quat::IDENTITY.to_array(),
            scale: Vec3::ONE.to_array(),
            material_override: None,
            morph_weights: vec![f32::NAN],
            components: Vec::new(),
        }],
        camera: None,
        renderer_settings: None,
        environment: None,
    };
    assert!(
        file.validate()
            .unwrap_err()
            .contains("invalid morph target weights")
    );

    file.objects[0].morph_weights = vec![0.0; 301];
    assert!(file.validate().is_ok());
}

#[test]
fn rejects_object_with_missing_parent_group() {
    let file = SceneFile {
        version: SCENE_FORMAT_VERSION,
        groups: Vec::new(),
        lights: Vec::new(),
        objects: vec![SceneObject {
            source: SceneObjectSource::BuiltIn {
                mesh_id: 0,
                material_id: 0,
            },
            model_group: Some(0),
            parent_node: None,
            name: String::new(),
            occluder: false,
            position: Vec3::ZERO.to_array(),
            rotation: Quat::IDENTITY.to_array(),
            scale: Vec3::ONE.to_array(),
            material_override: None,
            morph_weights: Vec::new(),
            components: Vec::new(),
        }],
        camera: None,
        renderer_settings: None,
        environment: None,
    };
    assert!(file.validate().unwrap_err().contains("unknown model group"));
}

#[test]
fn loads_legacy_scene_without_model_groups() {
    let scene_directory = std::env::temp_dir().join(format!(
        "bone-smashing-legacy-scene-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&scene_directory).unwrap();
    let scene_path = scene_directory.join("legacy.bse-scene");
    fs::write(
        &scene_path,
        r#"{
            "version": 1,
            "objects": [{
                "source": {"type": "built_in", "mesh_id": 0, "material_id": 0},
                "position": [1.0, 2.0, 3.0],
                "rotation": [0.0, 0.0, 0.0, 1.0],
                "scale": [1.0, 1.0, 1.0]
            }]
        }"#,
    )
    .unwrap();

    let loaded = load_scene(&scene_path).unwrap();
    fs::remove_file(&scene_path).unwrap();
    fs::remove_dir(&scene_directory).unwrap();

    assert_eq!(loaded.file.version, SCENE_FORMAT_VERSION);
    assert!(loaded.file.groups.is_empty());
    assert_eq!(loaded.file.objects.len(), 1);
    assert_eq!(loaded.file.objects[0].model_group, None);
}

#[test]
fn migrates_version_two_scene_without_editor_state() {
    let scene_directory = std::env::temp_dir().join(format!(
        "bone-smashing-v2-scene-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&scene_directory).unwrap();
    let scene_path = scene_directory.join("version-2.bse-scene");
    fs::write(&scene_path, r#"{"version":2,"groups":[],"objects":[]}"#).unwrap();

    let loaded = load_scene(&scene_path).unwrap();

    assert_eq!(loaded.file.version, SCENE_FORMAT_VERSION);
    assert!(loaded.file.camera.is_none());
    assert!(loaded.file.renderer_settings.is_none());
    assert!(loaded.file.environment.is_none());
    fs::remove_dir_all(scene_directory).unwrap();
}

#[test]
fn migrates_version_three_groups_without_animation_settings() {
    let scene_directory = std::env::temp_dir().join(format!(
        "bone-smashing-v3-scene-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&scene_directory).unwrap();
    let model_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("models")
        .join("sample.obj");
    fs::copy(model_path, scene_directory.join("sample.obj")).unwrap();
    let scene_path = scene_directory.join("version-3.bse-scene");
    fs::write(
        &scene_path,
        r#"{
            "version": 3,
            "groups": [{
                "name": "Sample",
                "path": "sample.obj",
                "position": [0.0, 0.0, 0.0],
                "rotation": [0.0, 0.0, 0.0, 1.0],
                "scale": [1.0, 1.0, 1.0]
            }],
            "objects": []
        }"#,
    )
    .unwrap();

    let loaded = load_scene(&scene_path).unwrap();

    assert_eq!(loaded.file.version, SCENE_FORMAT_VERSION);
    assert_eq!(loaded.file.groups[0].animation, None);
    fs::remove_dir_all(scene_directory).unwrap();
}

#[test]
fn groups_legacy_asset_parts_and_separates_repeated_imports() {
    let scene_directory = std::env::temp_dir().join(format!(
        "bone-smashing-legacy-model-scene-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&scene_directory).unwrap();
    let scene_path = scene_directory.join("legacy.bse-scene");
    let model_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("models")
        .join("sample.gltf");
    let objects = [
        (0, [4.0, 1.0, 2.0]),
        (1, [4.0, 3.0, 2.0]),
        (0, [10.0, 1.0, 2.0]),
        (1, [10.0, 3.0, 2.0]),
    ]
    .into_iter()
    .map(|(instance_index, position)| {
        serde_json::json!({
            "source": {
                "type": "asset",
                "path": model_path,
                "instance_index": instance_index
            },
            "position": position,
            "rotation": [0.0, 0.0, 0.0, 1.0],
            "scale": [1.0, 1.0, 1.0]
        })
    })
    .collect::<Vec<_>>();
    let legacy_scene = serde_json::json!({
        "version": 1,
        "objects": objects
    });
    fs::write(&scene_path, serde_json::to_vec(&legacy_scene).unwrap()).unwrap();

    let loaded = load_scene(&scene_path).unwrap();
    fs::remove_file(&scene_path).unwrap();
    fs::remove_dir(&scene_directory).unwrap();

    assert_eq!(loaded.file.groups.len(), 2);
    assert_eq!(loaded.file.groups[0].name, "sample");
    assert_eq!(loaded.file.groups[1].name, "sample (2)");
    assert_eq!(loaded.file.groups[0].position, [4.0, 1.0, 2.0]);
    assert_eq!(loaded.file.groups[1].position, [10.0, 1.0, 2.0]);
    assert_eq!(
        loaded
            .file
            .objects
            .iter()
            .map(|object| object.model_group)
            .collect::<Vec<_>>(),
        vec![Some(0), Some(0), Some(1), Some(1)]
    );
    assert_eq!(loaded.file.objects[1].position, [0.0, 2.0, 0.0]);
    assert_eq!(loaded.file.objects[3].position, [0.0, 2.0, 0.0]);
}

#[test]
fn restores_saved_morph_target_weights() {
    let file = SceneFile {
        version: SCENE_FORMAT_VERSION,
        groups: Vec::new(),
        lights: Vec::new(),
        objects: vec![SceneObject {
            source: SceneObjectSource::Asset {
                path: "model.glb".to_owned(),
                instance_index: 0,
            },
            model_group: None,
            parent_node: None,
            name: "Morph".to_owned(),
            occluder: false,
            position: Vec3::ZERO.to_array(),
            rotation: Quat::IDENTITY.to_array(),
            scale: Vec3::ONE.to_array(),
            material_override: None,
            morph_weights: vec![0.25, 0.75],
            components: Vec::new(),
        }],
        camera: None,
        renderer_settings: None,
        environment: None,
    };
    let instance = RenderObject::new(Transform::default(), MeshId(0), MaterialId(0))
        .with_name("Morph")
        .with_morph_weights(vec![0.0, 0.0]);
    let mut assets = HashMap::new();
    assets.insert(PathBuf::from("model.glb"), vec![instance]);

    let world = build_world(&file, 1, 1, assets).unwrap();
    assert_eq!(world.objects()[0].morph_weights(), &[0.25, 0.75]);
}

#[test]
fn scene_write_atomically_replaces_existing_file() {
    let directory = std::env::temp_dir().join(format!(
        "bone_smashing_atomic_scene_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&directory).unwrap();
    let target = directory.join("scene.bse-scene");
    fs::write(&target, b"old scene").unwrap();

    write_scene_atomically(&target, b"new scene").unwrap();

    assert_eq!(fs::read(&target).unwrap(), b"new scene");
    assert!(fs::read_dir(&directory).unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".tmp")
    }));
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn scene_write_failure_preserves_existing_file() {
    let directory = std::env::temp_dir().join(format!(
        "bone_smashing_scene_write_failure_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&directory).unwrap();
    let target = directory.join("scene.bse-scene");
    fs::write(&target, b"old scene").unwrap();
    let invalid = SceneFile {
        version: SCENE_FORMAT_VERSION + 1,
        groups: Vec::new(),
        lights: Vec::new(),
        objects: Vec::new(),
        camera: None,
        renderer_settings: None,
        environment: None,
    };

    assert!(invalid.write(&target).is_err());
    assert_eq!(fs::read(&target).unwrap(), b"old scene");

    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn failed_scene_replace_cleans_up_temporary_file() {
    let directory = std::env::temp_dir().join(format!(
        "bone_smashing_failed_scene_replace_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&directory).unwrap();
    let target = directory.join("target");
    fs::create_dir(&target).unwrap();

    assert!(write_scene_atomically(&target, b"scene").is_err());
    assert!(target.is_dir());
    assert!(fs::read_dir(&directory).unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".tmp")
    }));

    fs::remove_dir_all(directory).unwrap();
}
