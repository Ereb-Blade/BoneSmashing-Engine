use super::*;
use crate::core::{MaterialId, MeshId};
use crate::scene::{ModelAnimationClip, ModelAnimationPlayback, RenderObject};

#[test]
fn trigger_stay_events_do_not_duplicate_or_push_out_enter_events() {
    let mut log = Vec::new();
    insert_trigger_event_log(&mut log, "TRIGGER ENTER: Cube 1 <- Cube 2".to_owned());
    insert_trigger_event_log(&mut log, "TRIGGER STAY: Cube 1 <- Cube 2".to_owned());
    insert_trigger_event_log(&mut log, "TRIGGER STAY: Cube 1 <- Cube 2".to_owned());

    assert_eq!(log.len(), 2);
    assert!(log.iter().any(|entry| entry.contains("ENTER")));
    assert_eq!(log.iter().filter(|entry| entry.contains("STAY")).count(), 1);
}

fn test_render_state() -> RenderSnapshot {
    RenderSnapshot {
        settings: RendererSettings::default(),
        materials: vec![MaterialParams::default()],
    }
}

#[test]
fn multi_selected_model_deletion_is_one_undo_redo_step() {
    let mut world = World::new();
    let model = world.add_model_group(
        "Animated",
        PathBuf::from("animated.glb"),
        Transform::default(),
    );
    let node = world.add_empty_node("Node", Transform::default());
    world.set_model_group_parent(node, Some(model)).unwrap();
    let group = world.model_group_mut(model).unwrap();
    group.animation_clips = vec![ModelAnimationClip {
        name: "Walk".to_owned(),
        duration: 1.0,
    }];
    group.animation = Some(ModelAnimationPlayback {
        playing: true,
        time: 0.4,
        ..ModelAnimationPlayback::default()
    });
    let first = world
        .add_group_object(
            model,
            RenderObject::new(Transform::default(), MESH_CUBE, MATERIAL_DEFAULT),
        )
        .unwrap();
    let second = world
        .add_group_object(
            model,
            RenderObject::new(
                Transform::from_translation(Vec3::X),
                MESH_CUBE,
                MATERIAL_DEFAULT,
            ),
        )
        .unwrap();
    let selection = Some(SceneSelection::Part(first));
    let mut history = UndoHistory::default();
    history.record(&world, selection, &test_render_state());

    world.remove_model_group(model).unwrap();
    let mut current_selection = None;
    let mut render_state = test_render_state();
    assert!(history.undo(&mut world, &mut current_selection, &mut render_state));
    assert!(current_selection == selection);
    assert!(world.get_object(first).is_some());
    assert!(world.get_object(second).is_some());
    assert!(world.model_group(node).is_some());
    let playback = world.model_group(model).unwrap().animation.unwrap();
    assert!(playback.playing);
    assert_eq!(playback.time, 0.4);
    assert!(!history.undo(&mut world, &mut current_selection, &mut render_state));

    assert!(history.redo(&mut world, &mut current_selection, &mut render_state));
    assert!(current_selection.is_none());
    assert!(world.model_group(model).is_none());
    assert!(world.get_object(first).is_none());
    assert!(world.get_object(second).is_none());
    assert!(!history.redo(&mut world, &mut current_selection, &mut render_state));
}

#[test]
fn undo_redo_restores_local_light_edits() {
    let mut world = World::new();
    world
        .add_local_light(LocalLight::point("Key", [0.0, 1.0, 0.0]))
        .unwrap();
    let mut history = UndoHistory::default();
    history.record(&world, None, &test_render_state());

    world.local_light_mut(0).unwrap().intensity = 24.0;
    let mut selection = None;
    let mut render_state = test_render_state();
    assert!(history.undo(&mut world, &mut selection, &mut render_state));
    assert_eq!(world.local_lights()[0].intensity, 12.0);
    assert!(history.redo(&mut world, &mut selection, &mut render_state));
    assert_eq!(world.local_lights()[0].intensity, 24.0);
}

#[test]
fn pending_local_light_edits_survive_transform_undo_and_can_be_redone() {
    let mut world = World::new();
    let object_id = world.add_object(RenderObject::new(
        Transform::default(),
        MESH_CUBE,
        MATERIAL_DEFAULT,
    ));
    world
        .add_local_light(LocalLight::point("Key", [0.0, 1.0, 0.0]))
        .unwrap();
    let mut pending_lights = world.local_lights().to_vec();
    pending_lights[0].intensity = 24.0;
    let mut history = UndoHistory::default();
    let selection = Some(SceneSelection::Object(object_id));
    let render_state = test_render_state();
    history.record_local_light(
        &world,
        Some(SceneSelection::Light(0)),
        0,
        false,
        &render_state,
    );
    history.record_transform_with_local_lights(
        &world,
        selection,
        SceneSelection::Object(object_id),
        false,
        &render_state,
        Some(&pending_lights),
    );
    world.get_object_mut(object_id).unwrap().transform.position = Vec3::X;

    let mut selected = selection;
    let mut render_state = test_render_state();
    assert!(history.undo_with_local_lights(
        &mut world,
        &mut selected,
        &mut render_state,
        Some(&pending_lights),
    ));
    assert_eq!(
        world.get_object(object_id).unwrap().transform.position,
        Vec3::ZERO
    );
    assert_eq!(world.local_lights()[0].intensity, 24.0);
    assert!(history.undo(&mut world, &mut selected, &mut render_state));
    assert_eq!(world.local_lights()[0].intensity, 12.0);
    assert!(history.redo(&mut world, &mut selected, &mut render_state));
    assert_eq!(world.local_lights()[0].intensity, 24.0);
}

#[test]
fn local_light_drag_is_one_undoable_change() {
    let mut world = World::new();
    world
        .add_local_light(LocalLight::point("Key", [0.0, 1.0, 0.0]))
        .unwrap();
    let mut history = UndoHistory::default();
    let render_state = test_render_state();
    let selection = Some(SceneSelection::Light(0));

    history.record_local_light(&world, selection, 0, true, &render_state);
    world.local_light_mut(0).unwrap().position[0] = 1.0;
    history.record_local_light(&world, selection, 0, true, &render_state);
    world.local_light_mut(0).unwrap().position[0] = 2.0;

    let mut selected = selection;
    let mut render_state = test_render_state();
    assert!(history.undo(&mut world, &mut selected, &mut render_state));
    assert_eq!(world.local_lights()[0].position, [0.0, 1.0, 0.0]);
    assert!(history.redo(&mut world, &mut selected, &mut render_state));
    assert_eq!(world.local_lights()[0].position, [2.0, 1.0, 0.0]);
}

#[test]
fn local_light_gizmo_drag_adds_only_one_undo_step() {
    let mut world = World::new();
    world
        .add_local_light(LocalLight::point("Key", [0.0, 1.0, 0.0]))
        .unwrap();
    let mut history = UndoHistory::default();
    let render_state = test_render_state();
    let selection = Some(SceneSelection::Light(0));
    history.record_gizmo_start(&world, selection, &render_state);

    world.local_light_mut(0).unwrap().position[0] = 1.0;
    history.record_local_light(&world, selection, 0, true, &render_state);
    world.local_light_mut(0).unwrap().position[0] = 2.0;
    history.record_local_light(&world, selection, 0, true, &render_state);

    let mut selected = selection;
    let mut render_state = test_render_state();
    assert!(history.undo(&mut world, &mut selected, &mut render_state));
    assert_eq!(world.local_lights()[0].position, [0.0, 1.0, 0.0]);
    assert!(!history.can_undo());
    assert!(history.redo(&mut world, &mut selected, &mut render_state));
    assert_eq!(world.local_lights()[0].position, [2.0, 1.0, 0.0]);
}

#[test]
fn gizmo_light_drag_updates_draft_without_mutating_world() {
    let mut world = World::new();
    world
        .add_local_light(LocalLight::point("Key", [0.0, 1.0, 0.0]))
        .unwrap();
    let before = world.local_lights()[0].clone();
    let mut draft = world.local_lights().to_vec();

    assert!(drag_local_light(
        &world,
        &mut draft,
        0,
        GizmoMode::Move,
        0,
        1.5
    ));
    assert_eq!(draft[0].position, [1.5, 1.0, 0.0]);
    assert_eq!(world.local_lights()[0], before);
}

#[test]
fn gizmo_axis_increments_accumulate_across_frames() {
    let direction = egui::vec2(0.0, -1.0);
    let mut previous = egui::pos2(100.0, 100.0);
    let mut total = 0.0;

    for pointer in [
        egui::pos2(100.0, 90.0),
        egui::pos2(100.0, 80.0),
        egui::pos2(100.0, 70.0),
    ] {
        total += gizmo_axis_increment(previous, pointer, direction, 0.5);
        previous = pointer;
    }

    assert!((total - 15.0).abs() < 1e-5);
}

#[test]
fn multi_selection_rotation_orbits_objects_around_shared_pivot() {
    let mut world = World::new();
    let first = world.add_object(RenderObject::new(
        Transform::from_translation(Vec3::NEG_X),
        MeshId(1),
        MaterialId(0),
    ));
    let second = world.add_object(RenderObject::new(
        Transform::from_translation(Vec3::X),
        MeshId(1),
        MaterialId(0),
    ));
    let rotation = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);

    let first_transform = rotate_object_transform_around_pivot(
        &world,
        first,
        world.get_object(first).unwrap().transform,
        Vec3::ZERO,
        rotation,
    )
    .unwrap();
    let second_transform = rotate_object_transform_around_pivot(
        &world,
        second,
        world.get_object(second).unwrap().transform,
        Vec3::ZERO,
        rotation,
    )
    .unwrap();

    assert!(first_transform.position.abs_diff_eq(Vec3::NEG_Y, 1e-5));
    assert!(second_transform.position.abs_diff_eq(Vec3::Y, 1e-5));
    assert!(first_transform.rotation.abs_diff_eq(rotation, 1e-5));
    assert!(second_transform.rotation.abs_diff_eq(rotation, 1e-5));
}

#[test]
fn multi_selection_rotation_respects_combined_model_parent_transform() {
    let mut world = World::new();
    let owner = world.add_model_group(
        "Assembly",
        PathBuf::from("assembly.glb"),
        Transform::default(),
    );
    let parent = world.add_empty_node(
        "Parts",
        Transform::new(
            Vec3::new(3.0, 1.0, 0.0),
            Quat::from_rotation_z(0.35),
            Vec3::ONE,
        ),
    );
    world.set_model_group_parent(parent, Some(owner)).unwrap();
    let first = world
        .add_group_object(
            owner,
            RenderObject::new(
                Transform::from_translation(Vec3::NEG_X),
                MeshId(1),
                MaterialId(0),
            ),
        )
        .unwrap();
    let second = world
        .add_group_object(
            owner,
            RenderObject::new(
                Transform::from_translation(Vec3::X),
                MeshId(1),
                MaterialId(0),
            ),
        )
        .unwrap();
    world.set_object_parent_node(first, Some(parent)).unwrap();
    world.set_object_parent_node(second, Some(parent)).unwrap();

    let pivot = world
        .model_group_world_matrix(parent)
        .transform_point3(Vec3::ZERO);
    let rotation = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
    for object_id in [first, second] {
        let initial = world.get_object(object_id).unwrap().transform;
        let initial_world = world
            .group_model_matrix_for_id(object_id)
            .unwrap()
            .transform_point3(Vec3::ZERO);
        let rotated =
            rotate_object_transform_around_pivot(&world, object_id, initial, pivot, rotation)
                .unwrap();
        let rotated_world = world
            .model_group_world_matrix(parent)
            .transform_point3(rotated.position);
        let expected_world = pivot + rotation * (initial_world - pivot);

        assert!(rotated_world.abs_diff_eq(expected_world, 1e-5));
    }
}

#[test]
fn rotation_drag_uses_linear_pointer_motion() {
    let start = egui::pos2(100.0, 100.0);
    let end = egui::pos2(150.0, 100.0);
    let angle = gizmo_axis_increment(start, end, egui::vec2(1.0, 0.0), 0.01);

    assert!((angle - 0.5).abs() < 1e-5);
}

#[test]
fn world_space_gizmo_move_respects_mirrored_parent_transforms() {
    let mut world = World::new();
    let parent = world.add_empty_node(
        "Mirrored parent",
        Transform::new(Vec3::ZERO, Quat::IDENTITY, Vec3::new(-1.0, 1.0, 1.0)),
    );
    let child = world.add_empty_node("Child", Transform::default());
    world.set_model_group_parent(child, Some(parent)).unwrap();

    let parent_matrix = selected_parent_world_matrix(&world, Some(SceneSelection::Model(child)));
    let local_delta = parent_matrix.inverse().transform_vector3(Vec3::X);
    world.model_group_mut(child).unwrap().transform.position += local_delta;

    let world_position = world
        .model_group_world_matrix(child)
        .transform_point3(Vec3::ZERO);
    assert!(world_position.abs_diff_eq(Vec3::X, 1e-5));
}

#[test]
fn rotation_ring_orientation_matches_its_axis() {
    for axis in 0..3 {
        let (u, v) = rotation_ring_basis(axis);
        assert!(u.cross(v).dot(axis_vector(axis)) > 0.999);
    }
}

#[test]
fn multi_selection_pivot_is_the_average_object_world_position() {
    let mut world = World::new();
    let first = world.add_object(RenderObject::new(
        Transform::from_translation(Vec3::new(-2.0, 0.0, 0.0)),
        MeshId(1),
        MaterialId(0),
    ));
    let second = world.add_object(RenderObject::new(
        Transform::from_translation(Vec3::new(2.0, 0.0, 0.0)),
        MeshId(1),
        MaterialId(0),
    ));

    assert_eq!(
        multi_selection_world_position(&world, &[first, second]),
        Some(Vec3::ZERO)
    );
}

#[test]
fn multiple_transform_edit_moves_all_selected_objects() {
    let mut world = World::new();
    let first = world.add_object(RenderObject::new(
        Transform::from_translation(Vec3::ZERO),
        MeshId(1),
        MaterialId(0),
    ));
    let second = world.add_object(RenderObject::new(
        Transform::from_translation(Vec3::X),
        MeshId(1),
        MaterialId(0),
    ));
    let edit = SceneEdit::SetMultipleTransforms(vec![
        (first, Transform::from_translation(Vec3::new(0.0, 1.0, 0.0))),
        (
            second,
            Transform::from_translation(Vec3::new(1.0, 1.0, 0.0)),
        ),
    ]);

    assert!(edit.apply(&mut world).unwrap());
    assert_eq!(world.get_object(first).unwrap().transform.position, Vec3::Y);
    assert_eq!(
        world.get_object(second).unwrap().transform.position,
        Vec3::new(1.0, 1.0, 0.0)
    );
}

#[test]
fn marquee_selects_objects_whose_centers_are_inside_the_rect() {
    let camera = Camera {
        eye: Vec3::new(0.0, 2.0, 6.0),
        yaw: -90.0_f32.to_radians(),
        pitch: -15.0_f32.to_radians(),
        up: Vec3::Y,
        aspect: 16.0 / 9.0,
    };
    let mut world = World::new();
    for x in [-2.0_f32, 0.0, 2.0] {
        world.add_object(RenderObject::new(
            Transform::from_translation(Vec3::new(x, 0.0, 0.0)),
            MeshId(1),
            MaterialId(0),
        ));
    }
    let screen_rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 720.0));
    let projection = camera.build_view_projection_matrix();
    let left = project_to_screen(Vec3::new(-2.0, 0.0, 0.0), projection, screen_rect).unwrap();
    let right = project_to_screen(Vec3::new(2.0, 0.0, 0.0), projection, screen_rect).unwrap();
    let rect = egui::Rect::from_two_pos(
        egui::pos2((left.x - 20.0).min(right.x - 20.0), left.y - 100.0),
        egui::pos2((left.x + 20.0).max(right.x + 20.0), right.y + 100.0),
    );

    let selected = marquee_scene_objects(rect, screen_rect, &camera, &world);
    assert_eq!(selected.len(), 3);
}

#[test]
fn viewport_picking_prefers_the_object_under_the_pointer_to_the_floor() {
    let camera = Camera {
        eye: Vec3::new(0.0, 2.0, 6.0),
        yaw: -90.0_f32.to_radians(),
        pitch: -15.0_f32.to_radians(),
        up: Vec3::Y,
        aspect: 16.0 / 9.0,
    };
    let mut world = World::new();
    world.add_object(RenderObject::new(
        Transform::from_translation(Vec3::new(0.0, -1.0, 0.0)),
        MeshId(0),
        MaterialId(0),
    ));
    world.add_object(RenderObject::new(
        Transform::new(
            Vec3::new(0.0, -0.32, 0.0),
            Quat::IDENTITY,
            Vec3::splat(0.68),
        ),
        MeshId(1),
        MaterialId(0),
    ));

    let screen_rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 720.0));
    let sphere_center = project_to_screen(
        Vec3::new(0.0, -0.32, 0.0),
        camera.build_view_projection_matrix(),
        screen_rect,
    )
    .unwrap();

    let sphere_id = world.object_id_at(1).unwrap();
    assert!(matches!(
        pick_scene_object(sphere_center, screen_rect, &camera, &world),
        Some(SceneSelection::Part(id)) if id == sphere_id
    ));
}

#[test]
fn light_icon_can_be_picked_over_a_scene_object() {
    let camera = Camera {
        eye: Vec3::new(0.0, 2.0, 6.0),
        yaw: -90.0_f32.to_radians(),
        pitch: -15.0_f32.to_radians(),
        up: Vec3::Y,
        aspect: 16.0 / 9.0,
    };
    let mut world = World::new();
    world.add_object(RenderObject::new(
        Transform::default(),
        MeshId(0),
        MaterialId(0),
    ));
    world
        .add_local_light(LocalLight::point("Key", [0.0, 0.0, 0.0]))
        .unwrap();
    let screen_rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 720.0));
    let center = project_to_screen(
        Vec3::ZERO,
        camera.build_view_projection_matrix(),
        screen_rect,
    )
    .unwrap();

    assert!(pick_scene_object(center, screen_rect, &camera, &world).is_some());
    assert_eq!(
        pick_local_light_icon(center, screen_rect, screen_rect, &camera, &world),
        Some(0)
    );
}

#[test]
fn viewport_projection_rejects_points_behind_the_camera() {
    let camera = Camera {
        eye: Vec3::new(0.0, 2.0, 6.0),
        yaw: -90.0_f32.to_radians(),
        pitch: -15.0_f32.to_radians(),
        up: Vec3::Y,
        aspect: 16.0 / 9.0,
    };
    let point_behind_camera = camera.eye + Vec3::Z;
    let screen_rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 720.0));

    assert!(
        project_to_screen(
            point_behind_camera,
            camera.build_view_projection_matrix(),
            screen_rect
        )
        .is_none()
    );
}

#[test]
fn undo_redo_restores_objects_without_reusing_ids() {
    let mut world = World::new();
    world.add_object(RenderObject::new(
        Transform::default(),
        MeshId(0),
        MaterialId(0),
    ));
    let mut history = UndoHistory::default();
    let mut render_state = test_render_state();
    history.record(&world, None, &render_state);

    let group = world.add_model_group("Model", PathBuf::from("model.glb"), Transform::default());
    let added = world
        .add_group_object(
            group,
            RenderObject::new(Transform::default(), MeshId(1), MaterialId(0)),
        )
        .unwrap();
    let mut selection = Some(SceneSelection::Part(added));

    assert!(history.undo(&mut world, &mut selection, &mut render_state));
    assert!(world.get_object(added).is_none());
    assert!(world.model_group(group).is_none());
    assert_eq!(world.objects().len(), 1);
    assert!(selection.is_none());

    assert!(history.redo(&mut world, &mut selection, &mut render_state));
    assert!(world.get_object(added).is_some());
    assert!(world.model_group(group).is_some());
    assert!(selection == Some(SceneSelection::Part(added)));

    assert!(history.undo(&mut world, &mut selection, &mut render_state));
    let branched_group = world.add_model_group(
        "Branched",
        PathBuf::from("branched.glb"),
        Transform::default(),
    );
    let branched = world.add_object(RenderObject::new(
        Transform::default(),
        MeshId(2),
        MaterialId(0),
    ));
    assert_ne!(branched, added);
    assert_ne!(branched_group, group);
}

#[test]
fn pending_scene_edits_are_included_in_undo_redo_snapshots() {
    let mut world = World::new();
    let object_id = world.add_object(
        RenderObject::new(Transform::default(), MESH_CUBE, MATERIAL_DEFAULT).with_name("Before"),
    );
    let mut history = UndoHistory::default();
    let selection = Some(SceneSelection::Object(object_id));
    let render_state = test_render_state();
    history.record(&world, selection, &render_state);

    let pending_edit = SceneEdit::SetName(SceneSelection::Object(object_id), "After".to_owned());
    let mut undo_world =
        world_with_pending_edits(&world, &[pending_edit], None, None, None).unwrap();
    let mut selected = selection;
    let mut render_state = render_state.clone();
    assert!(history.undo(&mut undo_world, &mut selected, &mut render_state));
    assert_eq!(undo_world.get_object(object_id).unwrap().name, "Before");
    assert!(history.redo(&mut undo_world, &mut selected, &mut render_state));
    assert_eq!(undo_world.get_object(object_id).unwrap().name, "After");
}

#[test]
fn component_edits_apply_and_undo_as_one_scene_change() {
    let mut world = World::new();
    let object_id = world.add_object(RenderObject::new(
        Transform::default(),
        MeshId(0),
        MaterialId(0),
    ));
    let components = vec![
        ObjectComponent::Spin {
            axis: [0.0, 1.0, 0.0],
            degrees_per_second: 90.0,
        },
        ObjectComponent::Move {
            velocity: [1.0, 0.0, 0.0],
        },
    ];
    let edit = SceneEdit::SetComponents(ComponentTarget::Object(object_id), components.clone());
    let mut updated_world = world_with_pending_edits(&world, &[edit], None, None, None).unwrap();
    assert_eq!(
        updated_world.get_object(object_id).unwrap().components(),
        components
    );

    let mut history = UndoHistory::default();
    let mut selection = Some(SceneSelection::Object(object_id));
    let mut render_state = test_render_state();
    history.record(&world, selection, &render_state);
    assert!(history.undo(&mut updated_world, &mut selection, &mut render_state));
    assert!(
        updated_world
            .get_object(object_id)
            .unwrap()
            .components()
            .is_empty()
    );
    assert!(history.redo(&mut updated_world, &mut selection, &mut render_state));
    assert_eq!(
        updated_world.get_object(object_id).unwrap().components(),
        components
    );
}

#[test]
fn undo_redo_restores_transform_changes() {
    let mut world = World::new();
    let id = world.add_object(RenderObject::new(
        Transform::default(),
        MeshId(0),
        MaterialId(0),
    ));
    let mut history = UndoHistory::default();
    let mut render_state = test_render_state();
    history.record_transform(
        &world,
        Some(SceneSelection::Object(id)),
        SceneSelection::Object(id),
        false,
        &render_state,
    );
    world.get_object_mut(id).unwrap().transform.position = Vec3::X;
    let mut selection = Some(SceneSelection::Object(id));

    assert!(history.undo(&mut world, &mut selection, &mut render_state));
    assert_eq!(world.get_object(id).unwrap().transform.position, Vec3::ZERO);
    assert!(history.redo(&mut world, &mut selection, &mut render_state));
    assert_eq!(world.get_object(id).unwrap().transform.position, Vec3::X);
}

#[test]
fn recording_after_undo_clears_the_redo_branch() {
    let mut world = World::new();
    world.add_object(RenderObject::new(
        Transform::default(),
        MeshId(0),
        MaterialId(0),
    ));
    let mut history = UndoHistory::default();
    let mut render_state = test_render_state();
    history.record(&world, None, &render_state);
    world.add_object(RenderObject::new(
        Transform::default(),
        MeshId(1),
        MaterialId(0),
    ));
    let mut selection = None;

    assert!(history.undo(&mut world, &mut selection, &mut render_state));
    assert!(history.can_redo());
    history.record(&world, selection, &render_state);
    assert!(!history.can_redo());
}

#[test]
fn undo_redo_restores_model_group_parent_changes() {
    let mut world = World::new();
    let parent = world.add_empty_node(
        "Parent",
        Transform::from_translation(Vec3::new(1.0, 0.0, 0.0)),
    );
    let child = world.add_empty_node("Child", Transform::from_translation(Vec3::Y));
    let selection = Some(SceneSelection::Model(child));
    let mut history = UndoHistory::default();
    let mut render_state = test_render_state();
    history.record(&world, selection, &render_state);
    world
        .reparent_model_group_preserving_world(child, Some(parent))
        .unwrap();
    let parented_transform = world.model_group(child).unwrap().transform;
    let mut selection = selection;

    assert!(history.undo(&mut world, &mut selection, &mut render_state));
    assert_eq!(world.model_group_parent(child), None);
    assert_eq!(
        world.model_group(child).unwrap().transform.position,
        Vec3::Y
    );
    assert!(history.redo(&mut world, &mut selection, &mut render_state));
    assert_eq!(world.model_group_parent(child), Some(parent));
    assert_eq!(
        world.model_group(child).unwrap().transform.position,
        parented_transform.position
    );
}

#[test]
fn undo_redo_restores_render_settings_and_material_parameters() {
    let mut world = World::new();
    let mut history = UndoHistory::default();
    let mut render_state = test_render_state();
    history.record(&world, None, &render_state);

    render_state.settings.exposure_ev = 2.0;
    render_state.materials[0].metallic = 0.9;
    let mut selection = None;

    assert!(history.undo(&mut world, &mut selection, &mut render_state));
    assert_eq!(render_state.settings, RendererSettings::default());
    assert_eq!(render_state.materials[0].metallic, 0.0);

    assert!(history.redo(&mut world, &mut selection, &mut render_state));
    assert_eq!(render_state.settings.exposure_ev, 2.0);
    assert_eq!(render_state.materials[0].metallic, 0.9);
}

#[test]
fn undo_redo_restores_renamed_objects() {
    let mut world = World::new();
    let id = world.add_object(
        RenderObject::new(Transform::default(), MeshId(0), MaterialId(0)).with_name("Cube"),
    );
    let mut history = UndoHistory::default();
    let render_state = test_render_state();
    history.record(&world, Some(SceneSelection::Object(id)), &render_state);
    world.get_object_mut(id).unwrap().name = "Named cube".to_owned();
    let mut selection = Some(SceneSelection::Object(id));
    let mut render_state = render_state;

    assert!(history.undo(&mut world, &mut selection, &mut render_state));
    assert_eq!(world.get_object(id).unwrap().name, "Cube");
    assert!(history.redo(&mut world, &mut selection, &mut render_state));
    assert_eq!(world.get_object(id).unwrap().name, "Named cube");
}

#[test]
fn undo_redo_restores_animation_playback_settings() {
    let mut world = World::new();
    let group = world.add_model_group("Animated", PathBuf::from("model.glb"), Transform::default());
    let group_data = world.model_group_mut(group).unwrap();
    group_data.animation_clips = vec![
        ModelAnimationClip {
            name: "Idle".to_owned(),
            duration: 1.0,
        },
        ModelAnimationClip {
            name: "Walk".to_owned(),
            duration: 2.0,
        },
    ];
    group_data.animation = Some(ModelAnimationPlayback::default());

    let mut history = UndoHistory::default();
    let mut render_state = test_render_state();
    let selection = Some(SceneSelection::Model(group));
    history.record(&world, selection, &render_state);
    world.model_group_mut(group).unwrap().animation = Some(ModelAnimationPlayback {
        clip_index: 1,
        speed: 1.5,
        looping: false,
        playing: true,
        crossfade_duration: 0.8,
        ..ModelAnimationPlayback::default()
    });
    let mut selection = selection;

    assert!(history.undo(&mut world, &mut selection, &mut render_state));
    assert_eq!(
        world.model_group(group).unwrap().animation,
        Some(ModelAnimationPlayback::default())
    );
    assert!(history.redo(&mut world, &mut selection, &mut render_state));
    let playback = world.model_group(group).unwrap().animation.unwrap();
    assert_eq!(playback.clip_index, 1);
    assert_eq!(playback.speed, 1.5);
    assert!(!playback.looping);
    assert!(playback.playing);
    assert_eq!(playback.crossfade_duration, 0.8);
}

#[test]
fn profile_summary_uses_median_and_p95_and_ignores_non_finite_samples() {
    let summary = summarize_profile_metric([1.0, 2.0, 3.0, 100.0, f32::NAN].into_iter());

    assert_eq!(summary.sample_count, 4);
    assert_eq!(summary.median, Some(2.5));
    assert_eq!(summary.p95, Some(100.0));
}

#[test]
fn profile_capture_preserves_animation_cpu_timing() {
    let camera = Camera {
        eye: Vec3::ZERO,
        yaw: 0.0,
        pitch: 0.0,
        up: Vec3::Y,
        aspect: 1.0,
    };
    let renderer_snapshot = RendererProfileSnapshot {
        adapter_name: "test".to_owned(),
        settings: RendererSettings::default(),
        environment_name: "test".to_owned(),
        environment_path: None,
        environment_mip_count: 0,
        surface_width: 1,
        surface_height: 1,
        render_width: 1,
        render_height: 1,
        estimated_asset_bounds_screen_percent: 0.0,
    };
    let world = World::new();
    let timings = RenderTimings {
        animation_cpu_ms: 4.25,
        ..RenderTimings::default()
    };
    let mut capture = ProfileCapture::new(
        &camera,
        renderer_snapshot,
        &world,
        "test".to_owned(),
        timings,
    );
    capture.phase = ProfileCapturePhase::Recording;

    assert!(!capture.tick(timings, 1.0, 60.0));

    assert_eq!(capture.samples[0].cpu_animation_ms, 4.25);
    let summary = ProfileSummary::from_samples(&capture.samples);
    assert_eq!(summary.cpu_animation_ms.median, Some(4.25));
    assert_eq!(summary.cpu_animation_ms.p95, Some(4.25));
}
