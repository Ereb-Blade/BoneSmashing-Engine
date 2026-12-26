use super::*;
use crate::app::gameplay_demo::GAMEPLAY_PLAYER_GROUP_NAME;
use crate::editor::{SceneCommand, SceneEdit, SceneSelection};
use crate::scene::{LocalLight, ModelAnimationClip, ModelAnimationPlayback, ObjectId};

#[test]
fn update_timing_excludes_animation_from_world_update() {
    let (world_update_ms, animation_ms) =
        split_update_timings(Duration::from_millis(17), Duration::from_millis(5));

    assert_eq!(world_update_ms, 12.0);
    assert_eq!(animation_ms, 5.0);
}

#[test]
fn sample_assets_builder_selects_sample_startup() {
    let app = App::new().with_sample_assets();

    assert!(should_load_sample_assets(
        app.sample_assets_mode,
        app.benchmark.as_ref(),
        app.gameplay_demo_mode
    ));
}

#[test]
fn ordinary_editor_startup_does_not_select_sample_assets() {
    let app = App::new();

    assert!(!should_load_sample_assets(
        app.sample_assets_mode,
        app.benchmark.as_ref(),
        app.gameplay_demo_mode
    ));
}

#[test]
fn sample_assets_startup_excludes_benchmark_and_gameplay_modes() {
    let gameplay_app = App::new().with_sample_assets().with_gameplay_demo();
    assert!(!should_load_sample_assets(
        gameplay_app.sample_assets_mode,
        gameplay_app.benchmark.as_ref(),
        gameplay_app.gameplay_demo_mode
    ));

    let benchmark = BenchmarkConfig::from_args(["--benchmark".to_owned()].into_iter())
        .unwrap()
        .unwrap();
    let benchmark_app = App::with_benchmark(benchmark).with_sample_assets();
    assert!(!should_load_sample_assets(
        benchmark_app.sample_assets_mode,
        benchmark_app.benchmark.as_ref(),
        benchmark_app.gameplay_demo_mode
    ));
}

#[test]
fn gameplay_demo_builder_selects_startup_without_an_existing_simulation() {
    let app = App::new().with_gameplay_demo();

    assert!(!app.engine.has_frame_simulation());
    assert_eq!(
        app.engine.simulation_mode(),
        crate::engine::SimulationMode::Editing
    );
    assert!(should_load_gameplay_scene(
        app.gameplay_demo_mode,
        &app.engine
    ));
}

#[test]
fn ordinary_editor_startup_does_not_select_gameplay_scene() {
    let app = App::new();

    assert!(!should_load_gameplay_scene(false, &app.engine));
}

#[test]
fn existing_gameplay_simulation_still_selects_gameplay_scene() {
    let mut world = World::new();
    let simulation = GameplayDemo::create(&mut world).unwrap();
    let mut app = App::new();
    app.engine.replace_world(world);
    app.engine.set_frame_simulation(Box::new(simulation));
    app.engine.enter_play_mode();

    assert!(should_load_gameplay_scene(false, &app.engine));
}

#[test]
fn initializing_gameplay_scene_starts_simulation_and_enters_play_mode() {
    let mut world = World::new();
    let player_group = world.add_empty_node(
        GAMEPLAY_PLAYER_GROUP_NAME,
        Transform::from_translation(Vec3::new(1.5, 0.0, -0.75)),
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
    let file = SceneFile {
        version: 1,
        groups: Vec::new(),
        lights: Vec::new(),
        objects: Vec::new(),
        camera: None,
        renderer_settings: None,
        environment: None,
    };
    let mut app = App::new();

    app.start_gameplay_demo(world, file, HashMap::new())
        .unwrap();

    assert!(app.engine.has_frame_simulation());
    assert_eq!(
        app.engine.simulation_mode(),
        crate::engine::SimulationMode::Playing
    );
}

#[test]
fn scene_commands_add_duplicate_and_delete_scene_objects() {
    let mut world = World::new();
    let added = apply_scene_command(
        &mut world,
        SceneCommand::AddObject(
            RenderObject::new(Transform::default(), MESH_CUBE, MATERIAL_DEFAULT).with_name("Cube"),
        ),
    );
    let Ok(SceneCommandOutcome::Applied(Some(SceneSelection::Object(object_id)))) = added else {
        panic!("adding an object should return its selection");
    };
    assert_eq!(world.objects().len(), 1);

    let duplicate = apply_scene_command(
        &mut world,
        SceneCommand::DuplicateSceneItem(SceneSelection::Object(object_id)),
    );
    let Ok(SceneCommandOutcome::Applied(Some(SceneSelection::Object(duplicate_id)))) = duplicate
    else {
        panic!("duplicating an object should return its selection");
    };
    assert_ne!(duplicate_id, object_id);
    assert_eq!(world.objects().len(), 2);

    assert!(matches!(
        apply_scene_command(
            &mut world,
            SceneCommand::DeleteSceneItem(SceneSelection::Object(duplicate_id)),
        ),
        Ok(SceneCommandOutcome::Applied(None))
    ));
    assert_eq!(world.objects().len(), 1);
    assert!(
        apply_scene_command(
            &mut world,
            SceneCommand::DeleteSceneItem(SceneSelection::Object(duplicate_id)),
        )
        .is_ok_and(|outcome| matches!(outcome, SceneCommandOutcome::NoChange))
    );
}

#[test]
fn scene_commands_add_duplicate_and_delete_model_groups() {
    let mut world = World::new();
    let added = apply_scene_command(
        &mut world,
        SceneCommand::AddEmptyNode {
            name: "Empty node".to_owned(),
            transform: Transform::default(),
        },
    );
    let Ok(SceneCommandOutcome::Applied(Some(SceneSelection::Model(group_id)))) = added else {
        panic!("adding a model group should return its selection");
    };
    assert_eq!(world.model_groups().len(), 1);

    let duplicate = apply_scene_command(
        &mut world,
        SceneCommand::DuplicateSceneItem(SceneSelection::Model(group_id)),
    );
    let Ok(SceneCommandOutcome::Applied(Some(SceneSelection::Model(duplicate_id)))) = duplicate
    else {
        panic!("duplicating a model group should return its selection");
    };
    assert_ne!(duplicate_id, group_id);
    assert_eq!(world.model_groups().len(), 2);

    assert!(matches!(
        apply_scene_command(
            &mut world,
            SceneCommand::DeleteSceneItem(SceneSelection::Model(duplicate_id)),
        ),
        Ok(SceneCommandOutcome::Applied(None))
    ));
    assert_eq!(world.model_groups().len(), 1);
}

#[test]
fn deleting_all_marquee_selected_model_parts_removes_the_model_subtree() {
    let mut world = World::new();
    let model_path = PathBuf::from("animated.glb");
    let root = world.add_model_group("Animated", model_path, Transform::default());
    let node = world.add_empty_node("Animated node", Transform::default());
    world.set_model_group_parent(node, Some(root)).unwrap();
    let group = world.model_group_mut(root).unwrap();
    group.animation_clips = vec![ModelAnimationClip {
        name: "Walk".to_owned(),
        duration: 1.0,
    }];
    group.animation = Some(ModelAnimationPlayback {
        playing: true,
        ..ModelAnimationPlayback::default()
    });
    let first = world
        .add_group_object(
            root,
            RenderObject::new(Transform::default(), MESH_CUBE, MATERIAL_DEFAULT),
        )
        .unwrap();
    let second = world
        .add_group_object(
            root,
            RenderObject::new(
                Transform::from_translation(Vec3::X),
                MESH_CUBE,
                MATERIAL_DEFAULT,
            ),
        )
        .unwrap();

    let multi_selection = [first, second];
    let delete_command = SceneCommand::DeleteSceneItems(
        multi_selection
            .iter()
            .copied()
            .map(SceneSelection::Part)
            .collect(),
    );
    apply_scene_command(&mut world, delete_command).unwrap();

    assert!(world.get_object(first).is_none());
    assert!(
        world.get_object(second).is_none(),
        "deleting a marquee-selected model must remove every selected part"
    );
    assert!(world.model_group(root).is_none());
    assert!(world.model_group(node).is_none());
}

#[test]
fn deleting_multiple_standalone_objects_is_atomic() {
    let mut world = World::new();
    let first = world.add_object(RenderObject::new(
        Transform::default(),
        MESH_CUBE,
        MATERIAL_DEFAULT,
    ));
    let second = world.add_object(RenderObject::new(
        Transform::from_translation(Vec3::X),
        MESH_CUBE,
        MATERIAL_DEFAULT,
    ));
    let missing = ObjectId(usize::MAX);

    assert!(matches!(
        apply_scene_command(
            &mut world,
            SceneCommand::DeleteSceneItems(vec![
                SceneSelection::Object(first),
                SceneSelection::Object(second),
                SceneSelection::Object(missing),
            ]),
        ),
        Ok(SceneCommandOutcome::NoChange)
    ));
    assert_eq!(world.objects().len(), 2);

    assert!(matches!(
        apply_scene_command(
            &mut world,
            SceneCommand::DeleteSceneItems(vec![
                SceneSelection::Object(first),
                SceneSelection::Object(second),
            ]),
        ),
        Ok(SceneCommandOutcome::Applied(None))
    ));
    assert!(world.objects().is_empty());
}

#[test]
fn deleting_one_model_part_keeps_the_rest_of_its_subtree() {
    let mut world = World::new();
    let root = world.add_model_group("Model", PathBuf::from("model.glb"), Transform::default());
    let node = world.add_empty_node("Node", Transform::default());
    world.set_model_group_parent(node, Some(root)).unwrap();
    let selected = world
        .add_group_object(
            root,
            RenderObject::new(Transform::default(), MESH_CUBE, MATERIAL_DEFAULT),
        )
        .unwrap();
    let remaining = world
        .add_group_object(
            root,
            RenderObject::new(
                Transform::from_translation(Vec3::X),
                MESH_CUBE,
                MATERIAL_DEFAULT,
            ),
        )
        .unwrap();

    assert!(matches!(
        apply_scene_command(
            &mut world,
            SceneCommand::DeleteSceneItems(vec![SceneSelection::Part(selected)]),
        ),
        Ok(SceneCommandOutcome::Applied(None))
    ));
    assert!(world.get_object(selected).is_none());
    assert!(world.get_object(remaining).is_some());
    assert!(world.model_group(root).is_some());
    assert!(world.model_group(node).is_some());
}

#[test]
fn deleting_a_part_during_gltf_animation_does_not_restore_it() {
    use crate::camera::Camera;
    use crate::engine::Engine;

    let model_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("models")
        .join("Verity.glb");
    let animation_model = crate::asset::gltf::GltfModelData::load(&model_path)
        .unwrap()
        .into_loaded(0, 0)
        .unwrap();
    let animation = animation_model.animations[0].clone();
    let node_hierarchy = animation_model.node_hierarchy.clone();
    let instance = animation_model.instances.first().unwrap();
    let node_index = instance.node_index;
    let object_name = instance.name.clone();
    let mesh_id = instance.mesh_id;
    let material_id = instance.material_id;
    let skin_matrices = instance.skin_matrices.clone();
    let morph_weights = instance.morph_weights.clone();
    let morph_target_names = instance.morph_target_names.clone();

    let mut world = World::new();
    let root = world.add_model_group("Animated", model_path.clone(), Transform::default());
    let node_ids = create_gltf_node_groups(&mut world, root, &node_hierarchy).unwrap();
    let object_id = world
        .add_group_object(
            root,
            RenderObject::new(node_hierarchy[node_index].transform, mesh_id, material_id)
                .with_name(object_name)
                .with_skin_matrices(skin_matrices)
                .with_morph_weights(morph_weights)
                .with_morph_target_names(morph_target_names)
                .with_asset_source(model_path.clone(), 0),
        )
        .unwrap();
    world
        .set_object_parent_node(object_id, Some(node_ids[node_index]))
        .unwrap();
    let second_object = world
        .add_group_object(root, world.get_object(object_id).unwrap().clone())
        .unwrap();
    world
        .set_object_parent_node(second_object, Some(node_ids[node_index]))
        .unwrap();
    let group = world.model_group_mut(root).unwrap();
    group.animation_clips = vec![ModelAnimationClip {
        name: animation.name,
        duration: animation.duration,
    }];
    group.animation = Some(ModelAnimationPlayback {
        playing: true,
        ..ModelAnimationPlayback::default()
    });

    let mut engine = Engine::new(
        world,
        Camera {
            eye: Vec3::new(0.0, 2.0, 6.0),
            yaw: -90.0_f32.to_radians(),
            pitch: 0.0,
            up: Vec3::Y,
            aspect: 16.0 / 9.0,
        },
    );
    engine.register_animation_model(model_path, animation_model);
    let dt = animation.duration * 0.25;
    engine.advance_animations(dt);
    engine.update_gltf_animations();
    let time_before_delete = engine
        .world()
        .model_group(root)
        .unwrap()
        .animation
        .unwrap()
        .time;

    assert!(matches!(
        apply_scene_command(
            engine.world_mut(),
            SceneCommand::DeleteSceneItems(vec![SceneSelection::Part(object_id)]),
        ),
        Ok(SceneCommandOutcome::Applied(None))
    ));
    engine.advance_animations(dt);
    engine.update_gltf_animations();

    assert!(engine.world().get_object(object_id).is_none());
    assert!(engine.world().get_object(second_object).is_some());
    assert!(engine.world().model_group(root).is_some());
    let playback = engine.world().model_group(root).unwrap().animation.unwrap();
    assert!(playback.playing);
    assert!(playback.time > time_before_delete);
}

#[test]
fn deleting_a_playing_model_preserves_animation_in_undo_and_redo_snapshots() {
    use crate::camera::Camera;
    use crate::engine::Engine;

    let mut world = World::new();
    let root = world.add_model_group(
        "Animated",
        PathBuf::from("animated.glb"),
        Transform::default(),
    );
    let node = world.add_empty_node("Animated node", Transform::default());
    world.set_model_group_parent(node, Some(root)).unwrap();
    let group = world.model_group_mut(root).unwrap();
    group.animation_clips = vec![ModelAnimationClip {
        name: "Walk".to_owned(),
        duration: 1.0,
    }];
    group.animation = Some(ModelAnimationPlayback {
        playing: true,
        ..ModelAnimationPlayback::default()
    });
    let first = world
        .add_group_object(
            root,
            RenderObject::new(Transform::default(), MESH_CUBE, MATERIAL_DEFAULT),
        )
        .unwrap();
    let second = world
        .add_group_object(
            root,
            RenderObject::new(
                Transform::from_translation(Vec3::X),
                MESH_CUBE,
                MATERIAL_DEFAULT,
            ),
        )
        .unwrap();
    let camera = Camera {
        eye: Vec3::new(0.0, 0.0, 5.0),
        yaw: -90.0_f32.to_radians(),
        pitch: 0.0,
        up: Vec3::Y,
        aspect: 16.0 / 9.0,
    };
    let mut engine = Engine::new(world, camera);
    engine.advance_animations(0.25);
    assert_eq!(
        engine
            .world()
            .model_group(root)
            .unwrap()
            .animation
            .unwrap()
            .time,
        0.25
    );
    let undo_snapshot = engine.world().clone();

    assert!(matches!(
        apply_scene_command(
            engine.world_mut(),
            SceneCommand::DeleteSceneItems(vec![
                SceneSelection::Part(first),
                SceneSelection::Part(second),
            ]),
        ),
        Ok(SceneCommandOutcome::Applied(None))
    ));
    let redo_snapshot = engine.world().clone();
    engine.update_gltf_animations();
    engine.advance_animations(0.25);
    assert!(engine.world().model_group(root).is_none());
    assert!(engine.world().model_group(node).is_none());
    assert!(engine.world().get_object(first).is_none());
    assert!(engine.world().get_object(second).is_none());

    assert!(matches!(
        apply_scene_command(
            engine.world_mut(),
            SceneCommand::RestoreWorld(Box::new(undo_snapshot)),
        ),
        Ok(SceneCommandOutcome::AppliedWithoutUndo)
    ));
    let playback = engine.world().model_group(root).unwrap().animation.unwrap();
    assert!(playback.playing);
    assert_eq!(playback.time, 0.25);
    assert!(engine.world().get_object(first).is_some());
    assert!(engine.world().get_object(second).is_some());

    assert!(matches!(
        apply_scene_command(
            engine.world_mut(),
            SceneCommand::RestoreWorld(Box::new(redo_snapshot)),
        ),
        Ok(SceneCommandOutcome::AppliedWithoutUndo)
    ));
    engine.advance_animations(0.25);
    engine.update_gltf_animations();
    assert!(engine.world().model_group(root).is_none());
    assert!(engine.world().get_object(first).is_none());
    assert!(engine.world().get_object(second).is_none());
}

#[test]
fn scene_edit_commands_apply_as_one_selection_preserving_batch() {
    let mut world = World::new();
    let object_id = world.add_object(
        RenderObject::new(Transform::default(), MESH_CUBE, MATERIAL_DEFAULT)
            .with_name("Before")
            .with_morph_weights(vec![0.0]),
    );
    let group_id = world.add_empty_node("Animated", Transform::default());
    world.model_group_mut(group_id).unwrap().animation = Some(ModelAnimationPlayback::default());
    let playback = ModelAnimationPlayback {
        playing: true,
        ..ModelAnimationPlayback::default()
    };

    assert!(matches!(
        apply_scene_command(
            &mut world,
            SceneCommand::Edit(vec![
                SceneEdit::SetName(SceneSelection::Object(object_id), "After".to_owned()),
                SceneEdit::SetTransform(
                    SceneSelection::Object(object_id),
                    Transform::from_translation(Vec3::X),
                ),
                SceneEdit::SetMorphWeights(object_id, vec![0.75]),
                SceneEdit::SetAnimationPlayback(group_id, playback),
            ]),
        ),
        Ok(SceneCommandOutcome::AppliedPreservingSelection)
    ));
    let object = world.get_object(object_id).unwrap();
    assert_eq!(object.name, "After");
    assert_eq!(object.transform.position, Vec3::X);
    assert_eq!(object.morph_weights(), &[0.75]);
    assert_eq!(
        world.model_group(group_id).unwrap().animation,
        Some(playback)
    );
}

#[test]
fn failed_scene_edit_batch_does_not_apply_partial_changes() {
    let mut world = World::new();
    let object_id = world.add_object(
        RenderObject::new(Transform::default(), MESH_CUBE, MATERIAL_DEFAULT).with_name("Before"),
    );
    let group_id = world.add_empty_node("Group", Transform::default());

    assert!(
        apply_scene_command(
            &mut world,
            SceneCommand::Edit(vec![
                SceneEdit::SetName(SceneSelection::Object(object_id), "After".to_owned()),
                SceneEdit::ReparentModelGroup(group_id, Some(ModelGroupId(usize::MAX))),
            ]),
        )
        .is_err()
    );
    assert_eq!(world.get_object(object_id).unwrap().name, "Before");
    assert_eq!(world.model_group_parent(group_id), None);
}

#[test]
fn failed_non_structural_scene_edit_batch_is_atomic() {
    let mut world = World::new();
    let object_id = world.add_object(
        RenderObject::new(Transform::default(), MESH_CUBE, MATERIAL_DEFAULT).with_name("Before"),
    );
    let missing_id = ObjectId(usize::MAX);

    assert_eq!(
        apply_scene_command(
            &mut world,
            SceneCommand::Edit(vec![
                SceneEdit::SetName(SceneSelection::Object(object_id), "After".to_owned(),),
                SceneEdit::SetTransform(
                    SceneSelection::Object(missing_id),
                    Transform::from_translation(Vec3::X),
                ),
            ]),
        )
        .err()
        .unwrap(),
        "Scene object no longer exists"
    );
    assert_eq!(world.get_object(object_id).unwrap().name, "Before");
    let transform = &world.get_object(object_id).unwrap().transform;
    assert_eq!(transform.position, Vec3::ZERO);
    assert_eq!(transform.rotation, Transform::default().rotation);
    assert_eq!(transform.scale, Transform::default().scale);
}

#[test]
fn multiple_transform_edit_batch_matches_clone_based_application() {
    let mut world = World::new();
    let first = world.add_object(
        RenderObject::new(Transform::default(), MESH_CUBE, MATERIAL_DEFAULT).with_name("First"),
    );
    let second = world.add_object(
        RenderObject::new(
            Transform::from_translation(Vec3::X),
            MESH_CUBE,
            MATERIAL_DEFAULT,
        )
        .with_name("Second"),
    );
    let edits = vec![SceneEdit::SetMultipleTransforms(vec![
        (first, Transform::from_translation(Vec3::new(0.0, 1.0, 0.0))),
        (
            second,
            Transform::from_translation(Vec3::new(1.0, 1.0, 0.0)),
        ),
    ])];

    let mut expected = world.clone();
    for edit in &edits {
        edit.apply(&mut expected).unwrap();
    }

    assert!(matches!(
        apply_scene_command(&mut world, SceneCommand::Edit(edits)),
        Ok(SceneCommandOutcome::AppliedPreservingSelection)
    ));
    for object_id in [first, second] {
        let actual = &world.get_object(object_id).unwrap().transform;
        let expected = &expected.get_object(object_id).unwrap().transform;
        assert_eq!(actual.position, expected.position);
        assert_eq!(actual.rotation, expected.rotation);
        assert_eq!(actual.scale, expected.scale);
    }
}

#[test]
fn scene_edit_batch_with_reparent_preserves_existing_behavior() {
    let mut world = World::new();
    let object_id = world.add_object(
        RenderObject::new(Transform::default(), MESH_CUBE, MATERIAL_DEFAULT).with_name("Before"),
    );
    let parent = world.add_empty_node(
        "Parent",
        Transform::from_translation(Vec3::new(2.0, 0.0, 0.0)),
    );
    let child = world.add_empty_node(
        "Child",
        Transform::from_translation(Vec3::new(0.0, 1.0, 0.0)),
    );
    let edits = vec![
        SceneEdit::SetName(SceneSelection::Object(object_id), "After".to_owned()),
        SceneEdit::ReparentModelGroup(child, Some(parent)),
    ];
    let original_child_world = world.model_group_world_matrix(child);

    let mut expected = world.clone();
    for edit in &edits {
        edit.apply(&mut expected).unwrap();
    }

    assert!(matches!(
        apply_scene_command(&mut world, SceneCommand::Edit(edits)),
        Ok(SceneCommandOutcome::AppliedPreservingSelection)
    ));
    assert_eq!(world.get_object(object_id).unwrap().name, "After");
    assert_eq!(world.model_group_parent(child), Some(parent));
    assert_eq!(
        world.model_group(child).unwrap().transform.position,
        expected.model_group(child).unwrap().transform.position
    );
    assert_eq!(world.model_group_world_matrix(child), original_child_world);
}

#[test]
fn morph_weight_edit_rejects_a_mismatched_target_count() {
    let mut world = World::new();
    let object_id = world.add_object(
        RenderObject::new(Transform::default(), MESH_CUBE, MATERIAL_DEFAULT)
            .with_morph_weights(vec![0.0]),
    );
    let edit = SceneEdit::SetMorphWeights(object_id, vec![0.25, 0.75]);

    assert_eq!(
        edit.validate(&world).unwrap_err(),
        "Scene object morph weight count does not match its morph targets"
    );
    assert_eq!(
        edit.apply(&mut world).unwrap_err(),
        "Scene object morph weight count does not match its morph targets"
    );
    assert_eq!(world.get_object(object_id).unwrap().morph_weights(), &[0.0]);
}

#[test]
fn animation_time_command_is_runtime_only() {
    let mut world = World::new();
    let group_id = world.add_empty_node("Animated", Transform::default());
    world.model_group_mut(group_id).unwrap().animation = Some(ModelAnimationPlayback::default());

    assert!(matches!(
        apply_scene_command(&mut world, SceneCommand::SetAnimationTime(group_id, 0.5)),
        Ok(SceneCommandOutcome::AppliedRuntimeOnly)
    ));
    assert_eq!(
        world.model_group(group_id).unwrap().animation.unwrap().time,
        0.5
    );
}

#[test]
fn restore_world_command_replaces_scene_without_recording_another_edit() {
    let mut world = World::new();
    world.add_object(RenderObject::new(
        Transform::default(),
        MESH_CUBE,
        MATERIAL_DEFAULT,
    ));
    let mut restored = World::new();
    let restored_id = restored.add_object(
        RenderObject::new(
            Transform::from_translation(Vec3::X),
            MESH_CUBE,
            MATERIAL_DEFAULT,
        )
        .with_name("Restored"),
    );

    assert!(matches!(
        apply_scene_command(&mut world, SceneCommand::RestoreWorld(Box::new(restored))),
        Ok(SceneCommandOutcome::AppliedWithoutUndo)
    ));
    assert_eq!(world.objects().len(), 1);
    assert_eq!(world.get_object(restored_id).unwrap().name, "Restored");
    assert_eq!(
        world.get_object(restored_id).unwrap().transform.position,
        Vec3::X
    );
}

#[test]
fn set_local_lights_scene_command_applies_panel_changes() {
    let mut world = World::new();
    let lights = vec![LocalLight::point("Point Light 1", [0.0, 0.0, 0.0])];
    let result = apply_scene_command(&mut world, SceneCommand::SetLocalLights(lights.clone()));

    assert!(matches!(
        result,
        Ok(SceneCommandOutcome::AppliedWithoutUndo)
    ));
    assert_eq!(world.local_lights(), lights);
}

#[test]
fn benchmark_arguments_accept_scene_and_fixed_window_size() {
    let config = BenchmarkConfig::from_args(
        [
            "--benchmark-scene".to_owned(),
            "assets/scenes/test.bse-scene".to_owned(),
            "--benchmark-size".to_owned(),
            "1920x1080".to_owned(),
            "--benchmark-render-scale".to_owned(),
            "0.5".to_owned(),
            "--benchmark-shadows".to_owned(),
            "--benchmark-shadow-pcf-samples".to_owned(),
            "4".to_owned(),
            "--benchmark-msaa-samples".to_owned(),
            "4".to_owned(),
            "--benchmark-fullscreen".to_owned(),
        ]
        .into_iter(),
    )
    .unwrap()
    .unwrap();

    assert_eq!(
        config.scene_path,
        PathBuf::from("assets/scenes/test.bse-scene")
    );
    assert_eq!(config.object_count, None);
    assert_eq!(config.runs, 1);
    assert_eq!(config.width, 1920);
    assert_eq!(config.height, 1080);
    assert_eq!(config.render_scale, Some(0.5));
    assert_eq!(config.shadows_enabled, Some(true));
    assert_eq!(config.shadow_pcf_samples, Some(4));
    assert_eq!(config.msaa_samples, Some(4));
    assert!(config.fullscreen);
}

#[test]
fn benchmark_arguments_can_disable_shadows() {
    let config = BenchmarkConfig::from_args(["--benchmark-no-shadows".to_owned()].into_iter())
        .unwrap()
        .unwrap();

    assert_eq!(config.shadows_enabled, Some(false));
}

#[test]
fn benchmark_arguments_accept_default_scene() {
    let config = BenchmarkConfig::from_args(["--benchmark".to_owned()].into_iter())
        .unwrap()
        .unwrap();

    assert_eq!(config.width, 1280);
    assert_eq!(config.height, 720);
    assert_eq!(config.object_count, None);
    assert_eq!(config.runs, 1);
    assert_eq!(config.render_scale, None);
    assert_eq!(config.shadows_enabled, None);
    assert_eq!(config.shadow_pcf_samples, None);
    assert_eq!(config.msaa_samples, None);
    assert!(!config.fullscreen);
    assert_eq!(
        config.scene_path.file_name().and_then(|name| name.to_str()),
        Some("benchmark.bse-scene")
    );
}

#[test]
fn adaptive_render_scale_uses_hysteresis_and_clamps_at_supported_limits() {
    assert_eq!(adaptive_render_scale_step(0.75, 48.0), 0.70);
    assert_eq!(adaptive_render_scale_step(0.75, 55.0), 0.75);
    assert_eq!(adaptive_render_scale_step(0.75, 65.0), 0.75);
    assert_eq!(adaptive_render_scale_step(0.75, 66.0), 0.80);
    assert_eq!(adaptive_render_scale_step(0.5, 48.0), 0.5);
    assert_eq!(adaptive_render_scale_step(1.0, 66.0), 1.0);
}

#[test]
fn benchmark_arguments_reject_out_of_range_render_scale() {
    let result = BenchmarkConfig::from_args(
        ["--benchmark-render-scale".to_owned(), "0.25".to_owned()].into_iter(),
    );

    assert!(result.is_err());
}

#[test]
fn benchmark_arguments_accept_fixed_object_counts_and_multiple_runs() {
    let config = BenchmarkConfig::from_args(
        [
            "--benchmark-objects".to_owned(),
            "10000".to_owned(),
            "--benchmark-runs".to_owned(),
            "3".to_owned(),
        ]
        .into_iter(),
    )
    .unwrap()
    .unwrap();

    assert_eq!(config.object_count, Some(10_000));
    assert_eq!(config.runs, 3);
}

#[test]
fn benchmark_arguments_reject_unsupported_object_counts_and_run_counts() {
    for arguments in [
        vec!["--benchmark-objects".to_owned(), "5000".to_owned()],
        vec!["--benchmark-runs".to_owned(), "0".to_owned()],
        vec!["--benchmark-runs".to_owned(), "11".to_owned()],
        vec![
            "--benchmark-objects".to_owned(),
            "1000".to_owned(),
            "--benchmark-scene".to_owned(),
            "scene.bse-scene".to_owned(),
        ],
    ] {
        assert!(BenchmarkConfig::from_args(arguments.into_iter()).is_err());
    }
}

#[test]
fn synthetic_benchmark_worlds_have_the_requested_population() {
    for object_count in [1_000, 10_000, 100_000] {
        let world = build_object_benchmark_world(object_count);
        assert_eq!(world.objects().len(), object_count);
    }
}

#[test]
fn benchmark_arguments_reject_unsupported_shadow_pcf_samples() {
    let result = BenchmarkConfig::from_args(
        ["--benchmark-shadow-pcf-samples".to_owned(), "6".to_owned()].into_iter(),
    );

    assert!(result.is_err());
}

#[test]
fn benchmark_arguments_reject_unsupported_msaa_samples() {
    let result = BenchmarkConfig::from_args(
        ["--benchmark-msaa-samples".to_owned(), "3".to_owned()].into_iter(),
    );

    assert!(result.is_err());
}

#[test]
fn keyboard_controller_maps_keys_and_release_to_configured_clips() {
    let settings = AnimationKeyboardControl {
        enabled: true,
        idle_clip_index: 2,
        walk_clip_index: 1,
        run_clip_index: 0,
    };

    assert_eq!(
        animation_controller_target_clip(settings, false, false, false),
        None
    );
    assert_eq!(
        animation_controller_target_clip(settings, true, false, false),
        Some(1)
    );
    assert_eq!(
        animation_controller_target_clip(settings, false, true, false),
        Some(0)
    );
    assert_eq!(
        animation_controller_target_clip(settings, false, false, true),
        Some(2)
    );
    assert_eq!(
        animation_controller_target_clip(settings, true, true, false),
        Some(0)
    );
}

#[test]
fn animation_updates_imported_node_transforms() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("models")
        .join("Verity.glb");
    let mut model = crate::asset::gltf::GltfModelData::load(&path)
        .unwrap()
        .into_loaded(0, 0)
        .unwrap();
    let animation = model.animations[0].clone();
    let node_hierarchy = model.node_hierarchy.clone();
    let mut world = World::new();
    let model_group = world.add_model_group("Model", path.clone(), Transform::default());
    let node_ids = create_gltf_node_groups(&mut world, model_group, &node_hierarchy).unwrap();

    let animation_time = animation.duration * 0.5;
    if let Some(group) = world.model_group_mut(model_group) {
        group.animation_clips = vec![ModelAnimationClip {
            name: animation.name,
            duration: animation.duration,
        }];
        group.animation = Some(ModelAnimationPlayback {
            time: animation_time,
            playing: false,
            ..ModelAnimationPlayback::default()
        });
    }

    let mut expected = Vec::new();
    model
        .sample_animation_with_nodes_into(0, animation_time, &mut Vec::new(), &mut expected)
        .unwrap();
    assert!(expected.iter().any(|(index, transform)| {
        let base = node_hierarchy[*index].transform.to_matrix();
        !base.abs_diff_eq(transform.to_matrix(), 1e-5)
    }));

    let mut engine = crate::engine::Engine::new(
        world.clone(),
        crate::camera::Camera {
            eye: Vec3::new(0.0, 2.0, 6.0),
            yaw: -90.0_f32.to_radians(),
            pitch: 0.0,
            up: Vec3::Y,
            aspect: 16.0 / 9.0,
        },
    );
    engine.register_animation_model(path, model);
    engine.update_gltf_animations();
    world = engine.world().clone();

    for &(node_index, expected_transform) in &expected {
        let actual = world.model_group(node_ids[node_index]).unwrap();
        assert!(
            actual
                .transform
                .to_matrix()
                .abs_diff_eq(expected_transform.to_matrix(), 1e-5)
        );
    }

    let edited_node = expected[0].0;
    let edited_transform = Transform::from_translation(Vec3::splat(3.0));
    engine
        .world_mut()
        .model_group_mut(node_ids[edited_node])
        .unwrap()
        .transform = edited_transform;
    engine.update_gltf_animations();
    world = engine.world().clone();
    assert!(
        world
            .model_group(node_ids[edited_node])
            .unwrap()
            .transform
            .to_matrix()
            .abs_diff_eq(edited_transform.to_matrix(), 1e-5)
    );
}
