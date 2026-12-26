use super::*;
use crate::ComponentKind;
use crate::core::{MaterialId, MeshId};
use glam::{Quat, Vec3};

#[test]
fn local_lights_validate_settings_and_respect_the_scene_limit() {
    let mut world = World::new();
    let point = LocalLight::point("Point", [1.0, 2.0, 3.0]);
    assert!(point.is_valid());
    assert_eq!(world.add_local_light(point.clone()), Ok(0));
    assert_eq!(world.remove_local_light(4), None);
    assert_eq!(world.remove_local_light(0), Some(point));

    assert!(
        world
            .add_local_light(LocalLight::spot(
                "Invalid spot",
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
            ))
            .is_err()
    );
    for index in 0..MAX_LOCAL_LIGHTS {
        world
            .add_local_light(LocalLight::point(format!("Point {index}"), [0.0, 0.0, 0.0]))
            .unwrap();
    }
    assert_eq!(world.local_lights().len(), MAX_LOCAL_LIGHTS);
    assert!(
        world
            .add_local_light(LocalLight::point("Overflow", [0.0, 0.0, 0.0]))
            .is_err()
    );
}

#[test]
fn object_activity_by_index_matches_id_based_activity() {
    let mut world = World::new();
    let standalone = world.add_object(RenderObject::new(
        Transform::default(),
        MeshId(0),
        MaterialId(0),
    ));
    let group = world.add_model_group("Group", std::path::PathBuf::new(), Transform::default());
    let grouped = world
        .add_group_object(
            group,
            RenderObject::new(Transform::default(), MeshId(0), MaterialId(0)),
        )
        .unwrap();

    assert!(world.is_object_active_at(0));
    assert!(world.is_object_active_at(1));
    assert!(!world.is_object_active_at(2));
    assert_eq!(
        world.is_object_active_at(0),
        world.is_object_active(standalone)
    );
    assert_eq!(
        world.is_object_active_at(1),
        world.is_object_active(grouped)
    );
    world.set_object_active(standalone, false).unwrap();
    world.set_model_group_active(group, false).unwrap();
    assert!(!world.is_object_active_at(0));
    assert!(!world.is_object_active_at(1));
    assert_eq!(
        world.is_object_active_at(0),
        world.is_object_active(standalone)
    );
    assert_eq!(
        world.is_object_active_at(1),
        world.is_object_active(grouped)
    );
}

#[test]
fn local_shadow_casting_is_limited_to_four_spotlights() {
    let mut world = World::new();
    for index in 0..MAX_LOCAL_SHADOW_SPOTLIGHTS {
        let mut spot = LocalLight::spot(
            format!("Shadow spot {index}"),
            [index as f32, 3.0, 0.0],
            [0.0, -1.0, 0.0],
        );
        spot.casts_shadows = true;
        assert!(world.add_local_light(spot).is_ok());
    }
    let mut overflow = LocalLight::spot("Overflow spot", [0.0, 3.0, 0.0], [0.0, -1.0, 0.0]);
    overflow.casts_shadows = true;
    assert!(world.add_local_light(overflow).is_err());

    let mut point = LocalLight::point("Point", [0.0, 3.0, 0.0]);
    point.casts_shadows = true;
    assert!(!point.is_valid());
}

#[test]
fn local_lights_follow_parents_and_keep_world_pose_when_reparented() {
    let mut world = World::new();
    let light_index = world
        .add_local_light(LocalLight::spot(
            "Follow light",
            [1.0, 2.0, 3.0],
            [0.0, -1.0, 0.0],
        ))
        .unwrap();
    let parent = world.add_empty_node(
        "Moving node",
        Transform::new(
            Vec3::new(4.0, 0.0, -2.0),
            Quat::from_rotation_y(0.7),
            Vec3::ONE,
        ),
    );
    let world_position = world.local_light_world_position(light_index).unwrap();
    let world_direction = world.local_light_world_direction(light_index).unwrap();

    world
        .set_local_light_parent(light_index, Some(parent))
        .unwrap();
    assert!(
        world
            .local_light_world_position(light_index)
            .unwrap()
            .abs_diff_eq(world_position, 1e-5)
    );
    assert!(
        world
            .local_light_world_direction(light_index)
            .unwrap()
            .abs_diff_eq(world_direction, 1e-5)
    );

    world.model_group_mut(parent).unwrap().transform.position += Vec3::X;
    assert!(
        world
            .local_light_world_position(light_index)
            .unwrap()
            .abs_diff_eq(world_position + Vec3::X, 1e-5)
    );
}

#[test]
fn local_light_parent_and_aim_previews_do_not_mutate_world() {
    let mut world = World::new();
    let light_index = world
        .add_local_light(LocalLight::spot(
            "Preview light",
            [1.0, 2.0, 3.0],
            [0.0, -1.0, 0.0],
        ))
        .unwrap();
    let original = world.local_lights()[light_index].clone();
    let parent = world.add_empty_node(
        "Preview parent",
        Transform::new(
            Vec3::new(4.0, 0.0, -2.0),
            Quat::from_rotation_y(0.7),
            Vec3::ONE,
        ),
    );

    let mut preview = world
        .local_light_with_parent(&original, Some(parent))
        .unwrap();
    let parent_matrix = world.model_group_world_matrix(parent);
    let world_position = parent_matrix.transform_point3(Vec3::from_array(preview.position));
    assert!(world_position.abs_diff_eq(Vec3::new(1.0, 2.0, 3.0), 1e-5));
    world.aim_light_at(&mut preview, Vec3::ZERO).unwrap();
    let world_direction = parent_matrix
        .transform_vector3(Vec3::from_array(preview.direction))
        .normalize();
    assert!(world_direction.abs_diff_eq((-world_position).normalize(), 1e-5));
    assert_eq!(world.local_lights()[light_index], original);
}

#[test]
fn removing_a_parent_also_removes_its_local_lights() {
    let mut world = World::new();
    let parent = world.add_empty_node("Parent", Transform::default());
    let light_index = world
        .add_local_light(LocalLight::point("Child light", [1.0, 2.0, 3.0]))
        .unwrap();
    world
        .set_local_light_parent(light_index, Some(parent))
        .unwrap();

    world.remove_model_group(parent);

    assert!(world.local_lights().is_empty());
}

#[test]
fn keyboard_animation_control_is_opt_in_and_maps_named_clips() {
    let clips = [
        ModelAnimationClip {
            name: "Run".to_owned(),
            duration: 1.0,
        },
        ModelAnimationClip {
            name: "survey".to_owned(),
            duration: 1.0,
        },
        ModelAnimationClip {
            name: "Walk".to_owned(),
            duration: 1.0,
        },
    ];

    assert_eq!(
        AnimationKeyboardControl::for_clips(&clips),
        AnimationKeyboardControl {
            enabled: false,
            idle_clip_index: 1,
            walk_clip_index: 2,
            run_clip_index: 0,
        }
    );
}

#[test]
fn selecting_clip_starts_a_configured_transition() {
    let mut playback = ModelAnimationPlayback {
        clip_index: 0,
        time: 0.4,
        crossfade_duration: 0.8,
        ..ModelAnimationPlayback::default()
    };

    assert!(playback.switch_to_clip(2));
    assert_eq!(playback.clip_index, 2);
    assert_eq!(playback.time, 0.0);
    assert_eq!(
        playback.transition,
        Some(ModelAnimationTransition {
            from_clip_index: 0,
            from_time: 0.4,
            elapsed: 0.0,
            duration: 0.8,
        })
    );
    assert!(!playback.switch_to_clip(1));
    assert_eq!(playback.clip_index, 2);

    let mut instant = ModelAnimationPlayback {
        crossfade_duration: 0.0,
        ..ModelAnimationPlayback::default()
    };
    assert!(instant.switch_to_clip(1));
    assert!(instant.transition.is_none());
}

#[test]
fn ecs_queries_find_entities_by_component_kind() {
    let mut world = World::new();
    let spinning = world.add_object(
        RenderObject::new(Transform::default(), MeshId(0), MaterialId(0)).with_component(
            ObjectComponent::Spin {
                axis: [0.0, 1.0, 0.0],
                degrees_per_second: 60.0,
            },
        ),
    );
    let moving = world.add_object(
        RenderObject::new(Transform::default(), MeshId(0), MaterialId(0)).with_component(
            ObjectComponent::MoveTo {
                target_position: [1.0, 0.0, 0.0],
                speed: 2.0,
            },
        ),
    );

    assert_eq!(world.query_objects(&[ComponentKind::Spin]), vec![spinning]);
    assert_eq!(world.query_objects(&[ComponentKind::MoveTo]), vec![moving]);
    assert!(
        world
            .query_objects(&[ComponentKind::Spin, ComponentKind::MoveTo])
            .is_empty()
    );
}

#[test]
fn trigger_events_emit_enter_stay_and_exit() {
    let mut world = World::new();
    let trigger = world.add_object(
        RenderObject::new(Transform::default(), MeshId(0), MaterialId(0))
            .with_component(ObjectComponent::Trigger)
            .with_component(ObjectComponent::BoxCollider {
                center: [0.0; 3],
                half_extents: [1.0, 1.0, 1.0],
            }),
    );
    let other = world.add_object(
        RenderObject::new(
            Transform::from_translation(Vec3::new(3.0, 0.0, 0.0)),
            MeshId(0),
            MaterialId(0),
        )
        .with_component(ObjectComponent::BoxCollider {
            center: [0.0; 3],
            half_extents: [0.5, 0.5, 0.5],
        }),
    );
    world.drain_events();

    world.get_object_mut(other).unwrap().transform.position = Vec3::ZERO;
    world.mark_object_dirty(other);
    world.update(1.0 / 60.0).unwrap();
    assert!(world.drain_events().contains(&WorldEvent::TriggerEntered {
        trigger: RaycastEntity::Object(trigger),
        other: RaycastEntity::Object(other),
    }));

    world.update(1.0 / 60.0).unwrap();
    assert!(world.drain_events().contains(&WorldEvent::TriggerStayed {
        trigger: RaycastEntity::Object(trigger),
        other: RaycastEntity::Object(other),
    }));

    world.get_object_mut(other).unwrap().transform.position = Vec3::new(5.0, 0.0, 0.0);
    world.mark_object_dirty(other);
    world.update(1.0 / 60.0).unwrap();
    assert!(world.drain_events().contains(&WorldEvent::TriggerExited {
        trigger: RaycastEntity::Object(trigger),
        other: RaycastEntity::Object(other),
    }));
}

#[test]
fn aabb_trigger_detects_capsule_enter_stay_and_exit() {
    let mut world = World::new();
    let trigger = world.add_object(
        RenderObject::new(Transform::default(), MeshId(0), MaterialId(0))
            .with_component(ObjectComponent::Trigger)
            .with_component(ObjectComponent::BoxCollider {
                center: [0.0; 3],
                half_extents: [1.0, 1.0, 1.0],
            }),
    );
    let capsule = world.add_object(
        RenderObject::new(
            Transform::from_translation(Vec3::new(1.5, 0.0, 0.0)),
            MeshId(0),
            MaterialId(0),
        )
        .with_component(ObjectComponent::CapsuleCollider {
            center: [0.0; 3],
            radius: 0.5,
            half_height: 1.0,
        }),
    );
    world.drain_events();

    world.update(1.0 / 60.0).unwrap();
    assert!(world.drain_events().contains(&WorldEvent::TriggerEntered {
        trigger: RaycastEntity::Object(trigger),
        other: RaycastEntity::Object(capsule),
    }));

    world.update(1.0 / 60.0).unwrap();
    assert!(world.drain_events().contains(&WorldEvent::TriggerStayed {
        trigger: RaycastEntity::Object(trigger),
        other: RaycastEntity::Object(capsule),
    }));

    world.get_object_mut(capsule).unwrap().transform.position = Vec3::new(2.51, 0.0, 0.0);
    world.mark_object_dirty(capsule);
    world.update(1.0 / 60.0).unwrap();
    assert!(world.drain_events().contains(&WorldEvent::TriggerExited {
        trigger: RaycastEntity::Object(trigger),
        other: RaycastEntity::Object(capsule),
    }));
}

#[test]
fn capsule_trigger_detects_aabb_enter() {
    let mut world = World::new();
    let trigger = world.add_object(
        RenderObject::new(Transform::default(), MeshId(0), MaterialId(0))
            .with_component(ObjectComponent::Trigger)
            .with_component(ObjectComponent::CapsuleCollider {
                center: [0.0; 3],
                radius: 0.5,
                half_height: 1.0,
            }),
    );
    let aabb = world.add_object(
        RenderObject::new(
            Transform::from_translation(Vec3::new(1.0, 0.0, 0.0)),
            MeshId(0),
            MaterialId(0),
        )
        .with_component(ObjectComponent::BoxCollider {
            center: [0.0; 3],
            half_extents: [0.5, 1.0, 0.5],
        }),
    );
    world.drain_events();

    world.update(1.0 / 60.0).unwrap();
    assert!(world.drain_events().contains(&WorldEvent::TriggerEntered {
        trigger: RaycastEntity::Object(trigger),
        other: RaycastEntity::Object(aabb),
    }));
}

#[test]
fn update_rolls_back_entities_and_active_state_when_staged_collider_fails() {
    let mut world = World::new();
    let target = world.add_object(
        RenderObject::new(Transform::default(), MeshId(0), MaterialId(0)).with_name("Target"),
    );
    world
        .add_local_light(LocalLight::point("Trigger light", [0.0; 3]))
        .unwrap();
    let group = world.add_empty_node("Rotating capsule", Transform::default());
    world
        .set_model_group_components(
            group,
            vec![
                ObjectComponent::Spin {
                    axis: [1.0, 0.0, 0.0],
                    degrees_per_second: 90.0,
                },
                ObjectComponent::CapsuleCollider {
                    center: [0.0; 3],
                    radius: 0.25,
                    half_height: 0.5,
                },
                ObjectComponent::Trigger,
                ObjectComponent::TriggerLightAction {
                    target_light_index: 0,
                    target_light_name: "Trigger light".to_owned(),
                    enabled_on_start: true,
                    enabled_on_enter: false,
                    enabled_on_exit: true,
                },
                ObjectComponent::TriggerObjectAction {
                    target_index: target.0,
                    target_name: "Target".to_owned(),
                    target_is_model_group: false,
                    active_on_start: true,
                    active_on_enter: false,
                    active_on_exit: true,
                },
            ],
        )
        .unwrap();
    let moving_object = world.add_object(RenderObject::new(
        Transform::default(),
        MeshId(0),
        MaterialId(0),
    ));
    world
        .set_object_components(
            moving_object,
            vec![ObjectComponent::Move {
                velocity: [2.0, 0.0, 0.0],
            }],
        )
        .unwrap();
    world.initialize_trigger_actions();
    world.drain_events();

    world.model_group_world_matrix(group);
    let group_transform = world.model_group(group).unwrap().transform;
    let object_transform = world.get_object(moving_object).unwrap().transform;
    let cached_local_groups = world.cached_local_group_matrices.borrow().clone();
    let cached_world_groups = world.cached_world_group_matrices.borrow().clone();
    let cached_local_objects = world.cached_local_object_matrices.borrow().clone();
    let cached_world_objects = world.cached_world_object_matrices.borrow().clone();
    let dirty_groups = world.dirty_groups.borrow().clone();
    let dirty_objects = world.dirty_objects.borrow().clone();
    world.active_triggers.insert((
        RaycastEntity::ModelGroup(group),
        RaycastEntity::Object(moving_object),
    ));
    let active_triggers = world.active_triggers.clone();
    let inactive_objects = world.inactive_objects.clone();
    let light_enabled = world.local_lights()[0].enabled;
    world.events.push(WorldEvent::ObjectSpawned(moving_object));
    let expected_events = world.events.clone();

    let error = world.update(0.25).unwrap_err();

    assert!(error.contains("must stay aligned to world vertical"));
    let actual_group_transform = world.model_group(group).unwrap().transform;
    assert_eq!(actual_group_transform.position, group_transform.position);
    assert_eq!(actual_group_transform.rotation, group_transform.rotation);
    assert_eq!(actual_group_transform.scale, group_transform.scale);
    let actual_object_transform = world.get_object(moving_object).unwrap().transform;
    assert_eq!(actual_object_transform.position, object_transform.position);
    assert_eq!(actual_object_transform.rotation, object_transform.rotation);
    assert_eq!(actual_object_transform.scale, object_transform.scale);
    assert_eq!(world.active_triggers, active_triggers);
    assert_eq!(world.inactive_objects, inactive_objects);
    assert_eq!(world.local_lights()[0].enabled, light_enabled);
    assert_eq!(world.events, expected_events);
    assert_eq!(
        *world.cached_local_group_matrices.borrow(),
        cached_local_groups
    );
    assert_eq!(
        *world.cached_world_group_matrices.borrow(),
        cached_world_groups
    );
    assert_eq!(
        *world.cached_local_object_matrices.borrow(),
        cached_local_objects
    );
    assert_eq!(
        *world.cached_world_object_matrices.borrow(),
        cached_world_objects
    );
    assert_eq!(*world.dirty_groups.borrow(), dirty_groups);
    assert_eq!(*world.dirty_objects.borrow(), dirty_objects);
}

#[test]
fn update_rolls_back_earlier_objects_when_later_physics_body_fails() {
    let mut world = World::new();
    let moving = world.add_object(RenderObject::new(
        Transform::default(),
        MeshId(0),
        MaterialId(0),
    ));
    world
        .set_object_components(
            moving,
            vec![ObjectComponent::Move {
                velocity: [1.0, 0.0, 0.0],
            }],
        )
        .unwrap();
    let body = world.add_object(RenderObject::new(
        Transform::from_translation(Vec3::Y),
        MeshId(0),
        MaterialId(0),
    ));
    world
        .set_object_components(
            body,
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
    world.drain_events();
    let moving_transform = world.get_object(moving).unwrap().transform;
    let body_transform = world.get_object(body).unwrap().transform;
    let body_components = world.get_object(body).unwrap().components().to_vec();

    let error = world.update(1.1).unwrap_err();

    assert!(error.contains("timestep must not exceed one second"));
    let actual_moving_transform = world.get_object(moving).unwrap().transform;
    assert_eq!(actual_moving_transform.position, moving_transform.position);
    assert_eq!(actual_moving_transform.rotation, moving_transform.rotation);
    assert_eq!(actual_moving_transform.scale, moving_transform.scale);
    let actual_body_transform = world.get_object(body).unwrap().transform;
    assert_eq!(actual_body_transform.position, body_transform.position);
    assert_eq!(actual_body_transform.rotation, body_transform.rotation);
    assert_eq!(actual_body_transform.scale, body_transform.scale);
    assert_eq!(
        world.get_object(body).unwrap().components(),
        body_components
    );
}

#[test]
fn update_rolls_back_group_and_later_objects_when_group_physics_fails() {
    let mut world = World::new();
    let group = world.add_empty_node("Physics group", Transform::from_translation(Vec3::Y));
    world
        .set_model_group_components(
            group,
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
    let later_object = world.add_object(RenderObject::new(
        Transform::default(),
        MeshId(0),
        MaterialId(0),
    ));
    world
        .set_object_components(
            later_object,
            vec![ObjectComponent::Move {
                velocity: [1.0, 0.0, 0.0],
            }],
        )
        .unwrap();
    let group_transform = world.model_group(group).unwrap().transform;
    let group_components = world.model_group_components(group).unwrap().to_vec();
    let object_transform = world.get_object(later_object).unwrap().transform;

    let error = world.update(1.1).unwrap_err();

    assert!(error.contains("timestep must not exceed one second"));
    let actual_group_transform = world.model_group(group).unwrap().transform;
    assert_eq!(actual_group_transform.position, group_transform.position);
    assert_eq!(actual_group_transform.rotation, group_transform.rotation);
    assert_eq!(actual_group_transform.scale, group_transform.scale);
    assert_eq!(
        world.model_group_components(group).unwrap(),
        group_components
    );
    let actual_object_transform = world.get_object(later_object).unwrap().transform;
    assert_eq!(actual_object_transform.position, object_transform.position);
    assert_eq!(actual_object_transform.rotation, object_transform.rotation);
    assert_eq!(actual_object_transform.scale, object_transform.scale);
}

#[test]
fn successful_staged_update_preserves_transform_and_trigger_event_order() {
    let mut world = World::new();
    let first = world.add_object(
        RenderObject::new(Transform::default(), MeshId(0), MaterialId(0))
            .with_component(ObjectComponent::Trigger)
            .with_component(ObjectComponent::BoxCollider {
                center: [0.0; 3],
                half_extents: [1.0; 3],
            })
            .with_component(ObjectComponent::Move {
                velocity: [1.0, 0.0, 0.0],
            }),
    );
    let second = world.add_object(
        RenderObject::new(Transform::default(), MeshId(0), MaterialId(0))
            .with_component(ObjectComponent::Trigger)
            .with_component(ObjectComponent::BoxCollider {
                center: [0.0; 3],
                half_extents: [0.5; 3],
            }),
    );
    world.drain_events();

    world.update(0.25).unwrap();

    assert_eq!(
        world.get_object(first).unwrap().transform.position,
        Vec3::new(0.25, 0.0, 0.0)
    );
    assert_eq!(
        world.drain_events(),
        vec![
            WorldEvent::TriggerEntered {
                trigger: RaycastEntity::Object(first),
                other: RaycastEntity::Object(second),
            },
            WorldEvent::TriggerEntered {
                trigger: RaycastEntity::Object(second),
                other: RaycastEntity::Object(first),
            },
        ]
    );
}

#[test]
fn trigger_light_action_changes_light_on_enter_and_exit() {
    let mut world = World::new();
    let light = LocalLight::point("Trigger light", [0.0; 3]);
    world.add_local_light(light).unwrap();
    let trigger = world.add_object(
        RenderObject::new(Transform::default(), MeshId(0), MaterialId(0))
            .with_component(ObjectComponent::Trigger)
            .with_component(ObjectComponent::BoxCollider {
                center: [0.0; 3],
                half_extents: [1.0; 3],
            })
            .with_component(ObjectComponent::TriggerLightAction {
                target_light_index: 0,
                target_light_name: "Trigger light".to_owned(),
                enabled_on_start: false,
                enabled_on_enter: true,
                enabled_on_exit: false,
            }),
    );
    let other = world.add_object(
        RenderObject::new(Transform::default(), MeshId(0), MaterialId(0)).with_component(
            ObjectComponent::BoxCollider {
                center: [0.0; 3],
                half_extents: [0.5; 3],
            },
        ),
    );
    world.drain_events();

    world.initialize_trigger_actions();
    assert!(!world.local_lights()[0].enabled);

    world.update(1.0 / 60.0).unwrap();
    assert!(world.local_lights()[0].enabled);

    world.update(1.0 / 60.0).unwrap();
    assert!(world.local_lights()[0].enabled);

    world.get_object_mut(other).unwrap().transform.position = Vec3::new(5.0, 0.0, 0.0);
    world.mark_object_dirty(other);
    world.update(1.0 / 60.0).unwrap();
    assert!(!world.local_lights()[0].enabled);
    assert!(world.drain_events().contains(&WorldEvent::TriggerExited {
        trigger: RaycastEntity::Object(trigger),
        other: RaycastEntity::Object(other),
    }));
}

#[test]
fn trigger_light_action_ignores_ambiguous_stale_light_reference() {
    let mut world = World::new();
    let mut first = LocalLight::point("Duplicate", [0.0; 3]);
    first.enabled = false;
    let mut second = first.clone();
    second.position[0] = 1.0;
    world.add_local_light(first).unwrap();
    world.add_local_light(second).unwrap();
    let trigger = world.add_object(
        RenderObject::new(Transform::default(), MeshId(0), MaterialId(0)).with_component(
            ObjectComponent::TriggerLightAction {
                target_light_index: 42,
                target_light_name: "Duplicate".to_owned(),
                enabled_on_start: false,
                enabled_on_enter: true,
                enabled_on_exit: false,
            },
        ),
    );

    let mut scratch = WorldUpdateScratch::default();
    scratch.trigger_events.push(WorldEvent::TriggerEntered {
        trigger: RaycastEntity::Object(trigger),
        other: RaycastEntity::Object(ObjectId(999)),
    });
    world.prepare_trigger_actions(&mut scratch);

    assert!(scratch.trigger_light_changes.is_empty());
    assert!(world.local_lights().iter().all(|light| !light.enabled));
}

#[test]
fn trigger_object_action_disables_and_reenables_target() {
    let mut world = World::new();
    let target = world.add_object(
        RenderObject::new(
            Transform::from_translation(Vec3::new(8.0, 0.0, 0.0)),
            MeshId(0),
            MaterialId(0),
        )
        .with_name("Door")
        .with_component(ObjectComponent::BoxCollider {
            center: [0.0; 3],
            half_extents: [0.5; 3],
        })
        .with_component(ObjectComponent::MoveTo {
            target_position: [10.0, 0.0, 0.0],
            speed: 1.0,
        }),
    );
    let trigger = world.add_object(
        RenderObject::new(Transform::default(), MeshId(0), MaterialId(0))
            .with_name("Door trigger")
            .with_component(ObjectComponent::Trigger)
            .with_component(ObjectComponent::BoxCollider {
                center: [0.0; 3],
                half_extents: [1.0; 3],
            })
            .with_component(ObjectComponent::TriggerObjectAction {
                target_index: 99,
                target_name: "Door".to_owned(),
                target_is_model_group: false,
                active_on_start: true,
                active_on_enter: false,
                active_on_exit: true,
            }),
    );
    let mover = world.add_object(
        RenderObject::new(
            Transform::from_translation(Vec3::new(3.0, 0.0, 0.0)),
            MeshId(0),
            MaterialId(0),
        )
        .with_component(ObjectComponent::BoxCollider {
            center: [0.0; 3],
            half_extents: [0.5; 3],
        }),
    );
    world.drain_events();
    world.initialize_trigger_actions();

    assert!(world.is_object_active(target));
    assert_eq!(world.physics_colliders().unwrap().len(), 3);

    world.get_object_mut(mover).unwrap().transform.position = Vec3::ZERO;
    world.mark_object_dirty(mover);
    world.update(1.0 / 60.0).unwrap();
    assert!(!world.is_object_active(target));
    let inactive_target_position = world.get_object(target).unwrap().transform.position;
    world.update(1.0 / 60.0).unwrap();
    assert_eq!(
        world.get_object(target).unwrap().transform.position,
        inactive_target_position
    );
    assert_eq!(world.physics_colliders().unwrap().len(), 2);
    assert!(
        world
            .raycast(Vec3::new(6.0, 0.0, 0.0), Vec3::X, 4.0)
            .unwrap()
            .is_none()
    );

    world.get_object_mut(mover).unwrap().transform.position = Vec3::new(5.0, 0.0, 0.0);
    world.mark_object_dirty(mover);
    world.update(1.0 / 60.0).unwrap();
    assert!(world.is_object_active(target));
    assert_eq!(world.physics_colliders().unwrap().len(), 3);
    assert!(world.drain_events().contains(&WorldEvent::TriggerExited {
        trigger: RaycastEntity::Object(trigger),
        other: RaycastEntity::Object(mover),
    }));
}

#[test]
fn trigger_object_action_waits_for_real_exit_after_disabling_overlapping_target() {
    let mut world = World::new();
    let door = world.add_object(
        RenderObject::new(Transform::default(), MeshId(0), MaterialId(0))
            .with_name("Door")
            .with_component(ObjectComponent::BoxCollider {
                center: [0.0; 3],
                half_extents: [0.5; 3],
            }),
    );
    let door_index = world.object_index(door).unwrap();
    let cube = world.add_object(
        RenderObject::new(
            Transform::from_translation(Vec3::new(3.0, 0.0, 0.0)),
            MeshId(0),
            MaterialId(0),
        )
        .with_name("Cube")
        .with_component(ObjectComponent::Trigger)
        .with_component(ObjectComponent::BoxCollider {
            center: [0.0; 3],
            half_extents: [0.5; 3],
        })
        .with_component(ObjectComponent::TriggerObjectAction {
            target_index: door_index,
            target_name: "Door".to_owned(),
            target_is_model_group: false,
            active_on_start: true,
            active_on_enter: false,
            active_on_exit: true,
        }),
    );
    world.drain_events();
    world.initialize_trigger_actions();

    world.get_object_mut(cube).unwrap().transform.position = Vec3::ZERO;
    world.mark_object_dirty(cube);
    world.update(1.0 / 60.0).unwrap();
    assert!(!world.is_object_active(door));
    assert!(world.drain_events().contains(&WorldEvent::TriggerEntered {
        trigger: RaycastEntity::Object(cube),
        other: RaycastEntity::Object(door),
    }));

    world.update(1.0 / 60.0).unwrap();
    assert!(!world.is_object_active(door));
    assert!(world.drain_events().contains(&WorldEvent::TriggerStayed {
        trigger: RaycastEntity::Object(cube),
        other: RaycastEntity::Object(door),
    }));

    world.get_object_mut(cube).unwrap().transform.position = Vec3::new(3.0, 0.0, 0.0);
    world.mark_object_dirty(cube);
    world.update(1.0 / 60.0).unwrap();
    assert!(world.is_object_active(door));
    assert!(world.drain_events().contains(&WorldEvent::TriggerExited {
        trigger: RaycastEntity::Object(cube),
        other: RaycastEntity::Object(door),
    }));
}

#[test]
fn trigger_object_action_disables_and_reenables_imported_model_group() {
    let mut world = World::new();
    let door = world.add_model_group(
        "double_door",
        PathBuf::from("double_door.glb"),
        Transform::from_translation(Vec3::new(8.0, 0.0, 0.0)),
    );
    let door_node = world.add_empty_node("Door frame", Transform::default());
    world.set_model_group_parent(door_node, Some(door)).unwrap();
    let door_object = world
        .add_group_object(
            door,
            RenderObject::new(Transform::default(), MeshId(0), MaterialId(0))
                .with_name("Door mesh")
                .with_component(ObjectComponent::BoxCollider {
                    center: [0.0; 3],
                    half_extents: [0.5; 3],
                }),
        )
        .unwrap();
    world
        .set_object_parent_node(door_object, Some(door_node))
        .unwrap();
    let door_light = world
        .add_local_light_with_parent(LocalLight::point("Door light", [0.0; 3]), Some(door))
        .unwrap();
    let door_group_index = world.model_group_index(door).unwrap();
    world.add_object(
        RenderObject::new(Transform::default(), MeshId(0), MaterialId(0))
            .with_component(ObjectComponent::Trigger)
            .with_component(ObjectComponent::BoxCollider {
                center: [0.0; 3],
                half_extents: [1.0; 3],
            })
            .with_component(ObjectComponent::TriggerObjectAction {
                target_index: door_group_index,
                target_name: "double_door".to_owned(),
                target_is_model_group: true,
                active_on_start: true,
                active_on_enter: false,
                active_on_exit: true,
            }),
    );
    let mover = world.add_object(
        RenderObject::new(
            Transform::from_translation(Vec3::new(3.0, 0.0, 0.0)),
            MeshId(0),
            MaterialId(0),
        )
        .with_component(ObjectComponent::BoxCollider {
            center: [0.0; 3],
            half_extents: [0.5; 3],
        }),
    );
    world.drain_events();
    world.initialize_trigger_actions();

    assert!(world.is_model_group_active(door));
    assert!(world.is_object_active(door_object));
    assert!(world.is_local_light_active(door_light));
    assert_eq!(world.physics_colliders().unwrap().len(), 3);

    world.get_object_mut(mover).unwrap().transform.position = Vec3::ZERO;
    world.mark_object_dirty(mover);
    world.update(1.0 / 60.0).unwrap();
    assert!(!world.is_model_group_active(door));
    assert!(!world.is_object_active(door_object));
    assert!(!world.is_local_light_active(door_light));
    assert_eq!(world.physics_colliders().unwrap().len(), 2);

    world.get_object_mut(mover).unwrap().transform.position = Vec3::new(5.0, 0.0, 0.0);
    world.mark_object_dirty(mover);
    world.update(1.0 / 60.0).unwrap();
    assert!(world.is_model_group_active(door));
    assert!(world.is_object_active(door_object));
    assert!(world.is_local_light_active(door_light));
    assert_eq!(world.physics_colliders().unwrap().len(), 3);
}

#[test]
fn ecs_lifecycle_events_are_emitted_and_drained() {
    let mut world = World::new();
    let object = world.add_object(RenderObject::new(
        Transform::default(),
        MeshId(0),
        MaterialId(0),
    ));

    assert_eq!(
        world.drain_events(),
        vec![WorldEvent::ObjectSpawned(object)]
    );

    world
        .set_object_components(
            object,
            vec![ObjectComponent::Spin {
                axis: [0.0, 1.0, 0.0],
                degrees_per_second: 30.0,
            }],
        )
        .unwrap();
    assert_eq!(
        world.drain_events(),
        vec![WorldEvent::ObjectComponentsChanged(object)]
    );

    world.remove_object(object).unwrap();
    assert_eq!(
        world.drain_events(),
        vec![WorldEvent::ObjectRemoved(object)]
    );
}

#[test]
fn model_group_ecs_queries_find_component_entities() {
    let mut world = World::new();
    let group = world.add_empty_node("Driven", Transform::default());
    world
        .set_model_group_components(
            group,
            vec![ObjectComponent::MoveTo {
                target_position: [2.0, 0.0, 0.0],
                speed: 1.0,
            }],
        )
        .unwrap();

    assert_eq!(
        world.query_model_groups(&[ComponentKind::MoveTo]),
        vec![group]
    );
    assert!(world.query_model_groups(&[ComponentKind::Spin]).is_empty());
}

#[test]
fn ecs_mutable_query_updates_matching_objects_and_marks_them_dirty() {
    let mut world = World::new();
    let spinning = world.add_object(
        RenderObject::new(Transform::default(), MeshId(0), MaterialId(0)).with_component(
            ObjectComponent::Spin {
                axis: [0.0, 1.0, 0.0],
                degrees_per_second: 60.0,
            },
        ),
    );
    let idle = world.add_object(RenderObject::new(
        Transform::default(),
        MeshId(0),
        MaterialId(0),
    ));

    world.query_objects_mut(&[ComponentKind::Spin], |id, object| {
        assert_eq!(id, spinning);
        object.transform.position.x += 2.0;
    });

    assert_eq!(
        world.get_object(spinning).unwrap().transform.position.x,
        2.0
    );
    assert_eq!(world.get_object(idle).unwrap().transform.position.x, 0.0);
}

#[test]
fn ecs_mutable_model_group_query_updates_matching_groups() {
    let mut world = World::new();
    let group_id = world.add_empty_node("Driven", Transform::default());
    world
        .set_model_group_components(
            group_id,
            vec![ObjectComponent::MoveTo {
                target_position: [2.0, 0.0, 0.0],
                speed: 1.0,
            }],
        )
        .unwrap();

    world.query_model_groups_mut(&[ComponentKind::MoveTo], |id, group| {
        assert_eq!(id, group_id);
        group.transform.position.y = 3.0;
    });

    assert_eq!(
        world.model_group(group_id).unwrap().transform.position.y,
        3.0
    );
}

#[test]
fn world_raycast_returns_the_nearest_object_entity() {
    let mut world = World::new();
    let near = world.add_object(
        RenderObject::new(
            Transform::from_translation(Vec3::new(0.0, 0.0, 0.0)),
            MeshId(0),
            MaterialId(0),
        )
        .with_component(ObjectComponent::BoxCollider {
            center: [0.0; 3],
            half_extents: [0.5, 0.5, 0.5],
        }),
    );
    world.add_object(
        RenderObject::new(
            Transform::from_translation(Vec3::new(0.0, 0.0, 5.0)),
            MeshId(0),
            MaterialId(0),
        )
        .with_component(ObjectComponent::BoxCollider {
            center: [0.0; 3],
            half_extents: [0.5, 0.5, 0.5],
        }),
    );

    let hit = world
        .raycast(Vec3::new(0.0, 0.0, -3.0), Vec3::Z, 10.0)
        .unwrap()
        .unwrap();

    assert_eq!(hit.entity, RaycastEntity::Object(near));
    assert!((hit.distance - 2.5).abs() < 1e-5);
    assert_eq!(hit.normal, Vec3::NEG_Z);
}

#[test]
fn world_raycast_from_inside_aabb_returns_exit_hit() {
    let mut world = World::new();
    let aabb = world.add_object(
        RenderObject::new(Transform::default(), MeshId(0), MaterialId(0)).with_component(
            ObjectComponent::BoxCollider {
                center: [0.0; 3],
                half_extents: [0.5, 0.5, 0.5],
            },
        ),
    );

    let hit = world.raycast(Vec3::ZERO, Vec3::X, 10.0).unwrap().unwrap();

    assert_eq!(hit.entity, RaycastEntity::Object(aabb));
    assert_eq!(hit.distance, 0.5);
    assert_eq!(hit.point, Vec3::new(0.5, 0.0, 0.0));
    assert_eq!(hit.normal, Vec3::X);
}

#[test]
fn world_raycast_on_aabb_boundary_respects_inward_and_outward_direction() {
    let mut world = World::new();
    let aabb = world.add_object(
        RenderObject::new(Transform::default(), MeshId(0), MaterialId(0)).with_component(
            ObjectComponent::BoxCollider {
                center: [0.0; 3],
                half_extents: [0.5, 0.5, 0.5],
            },
        ),
    );

    let inward = world
        .raycast(Vec3::new(-0.5, 0.0, 0.0), Vec3::X, 10.0)
        .unwrap()
        .unwrap();
    assert_eq!(inward.entity, RaycastEntity::Object(aabb));
    assert_eq!(inward.distance, 0.0);
    assert_eq!(inward.normal, Vec3::NEG_X);

    let outward = world
        .raycast(Vec3::new(-0.5, 0.0, 0.0), Vec3::NEG_X, 10.0)
        .unwrap()
        .unwrap();
    assert_eq!(outward.entity, RaycastEntity::Object(aabb));
    assert_eq!(outward.distance, 0.0);
    assert_eq!(outward.normal, Vec3::NEG_X);
}

#[test]
fn test_add_and_get_object() {
    let mut world = World::new();
    let custom_obj = RenderObject::new(
        Transform::from_translation(Vec3::new(5.0, 5.0, 5.0)),
        MeshId(0),
        MaterialId(0),
    );

    let id = world.add_object(custom_obj);
    assert_eq!(world.objects().len(), 1);

    let retrieved = world
        .get_object_mut(id)
        .expect("Объект должен существовать");
    assert_eq!(retrieved.transform.position, Vec3::new(5.0, 5.0, 5.0));
}

#[test]
fn excluding_a_model_group_removes_its_hierarchy_colliders_only() {
    let mut world = World::new();
    let character = world.add_empty_node("Character", Transform::default());
    world
        .set_model_group_components(
            character,
            vec![ObjectComponent::CapsuleCollider {
                center: [0.0, 0.85, 0.0],
                radius: 0.35,
                half_height: 0.5,
            }],
        )
        .unwrap();
    let character_node = world.add_empty_node("Character node", Transform::default());
    world
        .set_model_group_parent(character_node, Some(character))
        .unwrap();
    world
        .set_model_group_components(
            character_node,
            vec![ObjectComponent::BoxCollider {
                center: [0.0; 3],
                half_extents: [0.5; 3],
            }],
        )
        .unwrap();
    world.add_object(
        RenderObject::new(Transform::default(), MeshId(0), MaterialId(0)).with_component(
            ObjectComponent::BoxCollider {
                center: [0.0; 3],
                half_extents: [0.5; 3],
            },
        ),
    );

    assert_eq!(world.physics_colliders().unwrap().len(), 3);
    assert_eq!(
        world
            .physics_colliders_excluding_group(character)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn physics_colliders_follow_object_transform_and_validate_extents() {
    let mut world = World::new();
    let object = RenderObject::new(
        Transform::new(
            Vec3::new(2.0, 0.0, 0.0),
            Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
            Vec3::new(2.0, 1.0, 1.0),
        ),
        MeshId(0),
        MaterialId(0),
    )
    .with_component(ObjectComponent::BoxCollider {
        center: [1.0, 0.0, 0.0],
        half_extents: [0.5, 1.0, 2.0],
    })
    .with_component(ObjectComponent::SphereCollider {
        center: [0.0; 3],
        radius: 0.25,
    })
    .with_component(ObjectComponent::CapsuleCollider {
        center: [0.0; 3],
        radius: 0.25,
        half_height: 0.5,
    });
    world.add_object(object);

    let colliders = world.physics_colliders().unwrap();
    assert_eq!(colliders.len(), 3);
    assert!((colliders[0].center - Vec3::new(2.0, 0.0, -2.0)).length() < 1e-5);
    assert!((colliders[0].half_extents - Vec3::new(2.0, 1.0, 1.0)).length() < 1e-5);
    assert!(matches!(
        colliders[1].shape,
        crate::physics::ColliderShape::Sphere { radius } if (radius - 0.5).abs() < 1e-5
    ));
    assert!(matches!(
        colliders[2].shape,
        crate::physics::ColliderShape::Capsule {
            radius,
            half_height
        } if (radius - 0.5).abs() < 1e-5 && (half_height - 0.5).abs() < 1e-5
    ));
    assert!(
        ObjectComponent::BoxCollider {
            center: [0.0; 3],
            half_extents: [0.0, 1.0, 1.0],
        }
        .validate()
        .is_err()
    );
    assert!(
        ObjectComponent::SphereCollider {
            center: [0.0; 3],
            radius: 0.0,
        }
        .validate()
        .is_err()
    );
    assert!(
        ObjectComponent::CapsuleCollider {
            center: [0.0; 3],
            radius: 0.25,
            half_height: -0.1,
        }
        .validate()
        .is_err()
    );

    let mut tilted_world = World::new();
    tilted_world.add_object(
        RenderObject::new(
            Transform::new(Vec3::ZERO, Quat::from_rotation_x(0.1), Vec3::ONE),
            MeshId(0),
            MaterialId(0),
        )
        .with_component(ObjectComponent::CapsuleCollider {
            center: [0.0; 3],
            radius: 0.25,
            half_height: 0.5,
        }),
    );
    assert!(tilted_world.physics_colliders().is_err());
}

#[test]
fn test_world_update_animation() {
    let mut world = World::new();
    let obj = RenderObject::new(Transform::default(), MeshId(0), MaterialId(0));
    let cube_id = world.add_object(obj);
    world
        .set_object_components(
            cube_id,
            vec![
                ObjectComponent::Spin {
                    axis: [0.0, 1.0, 0.0],
                    degrees_per_second: 60.0,
                },
                ObjectComponent::Move {
                    velocity: [2.0, 0.0, 0.0],
                },
            ],
        )
        .unwrap();
    let initial_rotation = world.get_object_mut(cube_id).unwrap().transform.rotation;
    world.update(0.5).unwrap();
    let updated_object = world.get_object(cube_id).unwrap();
    let updated_rotation = updated_object.transform.rotation;

    assert_ne!(initial_rotation, updated_rotation);
    assert_eq!(updated_object.transform.position, Vec3::X);
}

#[test]
fn component_update_applies_to_hierarchy_nodes() {
    let mut world = World::new();
    let node_id = world.add_empty_node("Moving node", Transform::default());
    world
        .set_model_group_components(
            node_id,
            vec![ObjectComponent::Move {
                velocity: [0.0, 0.0, 2.0],
            }],
        )
        .unwrap();

    world.update(0.5).unwrap();

    assert_eq!(
        world.model_group(node_id).unwrap().transform.position,
        Vec3::Z
    );
}

#[test]
fn physics_body_falls_and_comes_to_rest_on_scene_geometry() {
    let mut world = World::new();
    world.add_object(
        RenderObject::new(
            Transform::from_translation(Vec3::new(0.0, -1.25, 0.0)),
            MeshId(0),
            MaterialId(0),
        )
        .with_component(ObjectComponent::BoxCollider {
            center: [0.0; 3],
            half_extents: [5.0, 0.25, 5.0],
        }),
    );
    let body = world.add_object(RenderObject::new(
        Transform::from_translation(Vec3::new(0.0, 2.0, 0.0)),
        MeshId(0),
        MaterialId(0),
    ));
    world
        .set_object_components(
            body,
            vec![
                ObjectComponent::CapsuleCollider {
                    center: [0.0; 3],
                    radius: 0.35,
                    half_height: 0.15,
                },
                ObjectComponent::PhysicsBody {
                    velocity: [1.0, 0.0, 0.0],
                    gravity: 9.81,
                    grounded: false,
                },
            ],
        )
        .unwrap();

    for _ in 0..120 {
        world.update(1.0 / 60.0).unwrap();
    }

    let object = world.get_object(body).unwrap();
    assert!((object.transform.position.y + 0.5).abs() < 1e-5);
    assert!((object.transform.position.x - 2.0).abs() < 1e-4);
    assert!(matches!(
        object.components().last(),
        Some(ObjectComponent::PhysicsBody {
            grounded: true,
            velocity: [_, 0.0, _],
            ..
        })
    ));
}

#[test]
fn physics_body_component_updates_empty_hierarchy_nodes() {
    let mut world = World::new();
    world.add_object(
        RenderObject::new(
            Transform::from_translation(Vec3::new(0.0, -0.25, 0.0)),
            MeshId(0),
            MaterialId(0),
        )
        .with_component(ObjectComponent::BoxCollider {
            center: [0.0; 3],
            half_extents: [2.0, 0.25, 2.0],
        }),
    );
    let node_id = world.add_empty_node(
        "Falling node",
        Transform::from_translation(Vec3::new(0.0, 1.0, 0.0)),
    );
    world
        .set_model_group_components(
            node_id,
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

    for _ in 0..120 {
        world.update(1.0 / 60.0).unwrap();
    }

    let node = world.model_group(node_id).unwrap();
    assert!((node.transform.position.y - 0.75).abs() < 1e-5);
    assert!(matches!(
        world.model_group_components(node_id).unwrap().last(),
        Some(ObjectComponent::PhysicsBody { grounded: true, .. })
    ));
}

#[test]
fn move_to_component_stops_at_target_and_zero_speed_does_not_move() {
    let mut world = World::new();
    let object_id = world.add_object(RenderObject::new(
        Transform::default(),
        MeshId(0),
        MaterialId(0),
    ));
    world
        .set_object_components(
            object_id,
            vec![ObjectComponent::MoveTo {
                target_position: [1.0, 0.0, 0.0],
                speed: 2.0,
            }],
        )
        .unwrap();

    world.update(0.25).unwrap();
    assert_eq!(
        world.get_object(object_id).unwrap().transform.position,
        Vec3::new(0.5, 0.0, 0.0)
    );
    world.update(1.0).unwrap();
    assert_eq!(
        world.get_object(object_id).unwrap().transform.position,
        Vec3::X
    );
    world.update(1.0).unwrap();
    assert_eq!(
        world.get_object(object_id).unwrap().transform.position,
        Vec3::X
    );

    world
        .set_object_components(
            object_id,
            vec![ObjectComponent::MoveTo {
                target_position: [5.0, 0.0, 0.0],
                speed: 0.0,
            }],
        )
        .unwrap();
    world.update(1.0).unwrap();
    assert_eq!(
        world.get_object(object_id).unwrap().transform.position,
        Vec3::X
    );
}

#[test]
fn move_to_component_at_current_position_is_idle() {
    let mut world = World::new();
    let object_id = world.add_object(RenderObject::new(
        Transform::from_translation(Vec3::new(2.0, 3.0, 4.0)),
        MeshId(0),
        MaterialId(0),
    ));
    world
        .set_object_components(
            object_id,
            vec![ObjectComponent::MoveTo {
                target_position: [2.0, 3.0, 4.0],
                speed: 1.0,
            }],
        )
        .unwrap();

    world.update(5.0).unwrap();

    assert_eq!(
        world.get_object(object_id).unwrap().transform.position,
        Vec3::new(2.0, 3.0, 4.0)
    );
}

#[test]
fn component_setters_reject_invalid_values_without_mutating_components() {
    let mut world = World::new();
    let id = world.add_object(RenderObject::new(
        Transform::default(),
        MeshId(0),
        MaterialId(0),
    ));
    let result = world.set_object_components(
        id,
        vec![ObjectComponent::Spin {
            axis: [0.0; 3],
            degrees_per_second: 30.0,
        }],
    );
    assert!(result.is_err());
    assert!(world.get_object(id).unwrap().components().is_empty());

    let body_without_capsule = world.set_object_components(
        id,
        vec![ObjectComponent::PhysicsBody {
            velocity: [0.0; 3],
            gravity: 9.81,
            grounded: false,
        }],
    );
    assert!(body_without_capsule.is_err());
    assert!(world.get_object(id).unwrap().components().is_empty());
}

#[test]
fn model_group_transform_is_applied_before_part_transform() {
    let mut world = World::new();
    let group = world.add_model_group(
        "Vehicle",
        PathBuf::from("vehicle.glb"),
        Transform::from_translation(Vec3::new(10.0, 0.0, 0.0)),
    );
    let object = RenderObject::new(
        Transform::from_translation(Vec3::new(0.0, 2.0, 0.0)),
        MeshId(0),
        MaterialId(0),
    );
    let id = world.add_group_object(group, object).unwrap();
    let object = world.get_object(id).unwrap();
    let world_position = world
        .group_model_matrix(object)
        .transform_point3(Vec3::ZERO);

    assert_eq!(world_position, Vec3::new(10.0, 2.0, 0.0));
}

#[test]
fn removed_object_ids_do_not_alias_objects_added_later() {
    let mut world = World::new();
    let first = world.add_object(RenderObject::new(
        Transform::from_translation(Vec3::X),
        MeshId(0),
        MaterialId(0),
    ));
    let second = world.add_object(RenderObject::new(
        Transform::from_translation(Vec3::Y),
        MeshId(0),
        MaterialId(0),
    ));

    world.remove_object(first).unwrap();
    let third = world.add_object(RenderObject::new(
        Transform::from_translation(Vec3::Z),
        MeshId(0),
        MaterialId(0),
    ));

    assert!(world.get_object(first).is_none());
    assert_eq!(
        world.get_object(second).unwrap().transform.position,
        Vec3::Y
    );
    assert_eq!(world.get_object(third).unwrap().transform.position, Vec3::Z);
}

#[test]
fn duplicate_standalone_object_is_offset_and_keeps_source_intact() {
    let mut world = World::new();
    let source = world.add_object(RenderObject::new(
        Transform::from_translation(Vec3::Y),
        MeshId(0),
        MaterialId(0),
    ));

    let copy = world.duplicate_object(source).unwrap();

    assert_ne!(copy, source);
    assert_eq!(
        world.get_object(source).unwrap().transform.position,
        Vec3::Y
    );
    assert_eq!(
        world.get_object(copy).unwrap().transform.position,
        Vec3::Y + Vec3::X
    );
}

#[test]
fn removing_model_group_removes_its_parts_without_invalidating_other_ids() {
    let mut world = World::new();
    let first_group =
        world.add_model_group("First", PathBuf::from("first.glb"), Transform::default());
    let first_part = world
        .add_group_object(
            first_group,
            RenderObject::new(Transform::default(), MeshId(0), MaterialId(0)),
        )
        .unwrap();
    let second_group =
        world.add_model_group("Second", PathBuf::from("second.glb"), Transform::default());
    let second_part = world
        .add_group_object(
            second_group,
            RenderObject::new(Transform::default(), MeshId(0), MaterialId(0)),
        )
        .unwrap();

    world.remove_model_group(first_group).unwrap();

    assert!(world.get_object(first_part).is_none());
    assert!(world.model_group(first_group).is_none());
    assert!(world.get_object(second_part).is_some());
    assert!(world.model_group(second_group).is_some());
    assert_eq!(world.model_group_ids(), &[second_group]);
}

#[test]
fn duplicate_group_creates_new_stable_ids_and_copies_children() {
    let mut world = World::new();
    let group = world.add_model_group(
        "Vehicle",
        PathBuf::from("vehicle.glb"),
        Transform::default(),
    );
    let part = world
        .add_group_object(
            group,
            RenderObject::new(Transform::default(), MeshId(1), MaterialId(2)).with_name("Body"),
        )
        .unwrap();

    let copy = world.duplicate_model_group(group).unwrap();
    let copy_part = world.model_group(copy).unwrap().objects[0];

    assert_ne!(copy, group);
    assert_ne!(copy_part, part);
    assert_eq!(world.get_object(copy_part).unwrap().name, "Body");
    assert_eq!(
        world.get_object(copy_part).unwrap().model_group(),
        Some(copy)
    );
    assert_eq!(world.model_group(copy).unwrap().transform.position, Vec3::X);
}

#[test]
fn nested_model_group_transforms_are_composed() {
    let mut world = World::new();
    let parent = world.add_model_group(
        "Parent",
        PathBuf::from("parent.glb"),
        Transform::from_translation(Vec3::new(10.0, 0.0, 0.0)),
    );
    let child = world.add_model_group(
        "Child",
        PathBuf::from("child.glb"),
        Transform::from_translation(Vec3::new(0.0, 2.0, 0.0)),
    );
    world.set_model_group_parent(child, Some(parent)).unwrap();
    let object = RenderObject::new(
        Transform::from_translation(Vec3::Z),
        MeshId(0),
        MaterialId(0),
    );
    let object_id = world.add_group_object(child, object).unwrap();
    let position = world
        .group_model_matrix(world.get_object(object_id).unwrap())
        .transform_point3(Vec3::ZERO);

    assert_eq!(position, Vec3::new(10.0, 2.0, 1.0));
}

#[test]
fn parent_transform_change_propagates_to_nested_groups() {
    let mut world = World::new();
    let parent = world.add_empty_node(
        "Parent",
        Transform::from_translation(Vec3::new(10.0, 0.0, 0.0)),
    );
    let child = world.add_empty_node(
        "Child",
        Transform::from_translation(Vec3::new(0.0, 3.0, 0.0)),
    );
    world.set_model_group_parent(child, Some(parent)).unwrap();

    let before = world.model_group_world_matrix(child);
    world.model_group_mut(parent).unwrap().transform.position = Vec3::new(20.0, 5.0, 0.0);
    let after = world.model_group_world_matrix(child);

    assert_eq!(
        before.transform_point3(Vec3::ZERO),
        Vec3::new(10.0, 3.0, 0.0)
    );
    assert_eq!(
        after.transform_point3(Vec3::ZERO),
        Vec3::new(20.0, 8.0, 0.0)
    );
}

#[test]
fn world_matrix_cache_returns_current_matrix_without_mutation() {
    let mut world = World::new();
    let group = world.add_empty_node(
        "Node",
        Transform::from_translation(Vec3::new(1.0, 2.0, 3.0)),
    );

    let first = world.model_group_world_matrix(group);
    let second = world.model_group_world_matrix(group);
    world.model_group_mut(group).unwrap().transform.position = Vec3::new(4.0, 5.0, 6.0);
    let updated = world.model_group_world_matrix(group);

    assert_eq!(first, second);
    assert_eq!(
        updated.transform_point3(Vec3::ZERO),
        Vec3::new(4.0, 5.0, 6.0)
    );
}

#[test]
fn removing_parent_removes_cached_descendant_world_matrices() {
    let mut world = World::new();
    let parent = world.add_empty_node("Parent", Transform::default());
    let child = world.add_empty_node("Child", Transform::from_translation(Vec3::X));
    world.set_model_group_parent(child, Some(parent)).unwrap();

    assert_eq!(
        world
            .model_group_world_matrix(child)
            .transform_point3(Vec3::ZERO),
        Vec3::X
    );
    world.remove_model_group(parent).unwrap();

    assert!(world.model_group(parent).is_none());
    assert!(world.model_group(child).is_none());
    assert_eq!(world.model_group_world_matrix(child), glam::Mat4::IDENTITY);
}

#[test]
fn model_group_parenting_rejects_cycles() {
    let mut world = World::new();
    let parent = world.add_model_group("Parent", PathBuf::from("parent.glb"), Transform::default());
    let child = world.add_model_group("Child", PathBuf::from("child.glb"), Transform::default());
    world.set_model_group_parent(child, Some(parent)).unwrap();

    assert!(!world.can_set_model_group_parent(parent, Some(child)));
    assert!(world.set_model_group_parent(parent, Some(child)).is_err());
    assert!(world.set_model_group_parent(parent, Some(parent)).is_err());
}

#[test]
fn reparenting_preserves_the_world_transform() {
    let mut world = World::new();
    let old_parent = world.add_empty_node(
        "Old parent",
        Transform::new(
            Vec3::new(8.0, 0.0, 0.0),
            Quat::from_rotation_y(0.4),
            Vec3::splat(1.5),
        ),
    );
    let new_parent = world.add_empty_node(
        "New parent",
        Transform::new(
            Vec3::new(-3.0, 2.0, 0.0),
            Quat::from_rotation_x(-0.2),
            Vec3::splat(0.75),
        ),
    );
    let child = world.add_empty_node(
        "Child",
        Transform::new(
            Vec3::new(1.0, 4.0, 0.0),
            Quat::from_rotation_z(0.3),
            Vec3::splat(0.8),
        ),
    );
    world
        .set_model_group_parent(child, Some(old_parent))
        .unwrap();
    let before = world.model_group_world_matrix(child);

    world
        .reparent_model_group_preserving_world(child, Some(new_parent))
        .unwrap();
    let after = world.model_group_world_matrix(child);

    for (before, after) in before.to_cols_array().iter().zip(after.to_cols_array()) {
        assert!((before - after).abs() < 1.0e-5);
    }
}

#[test]
fn empty_nodes_have_no_asset_and_duplicate_with_their_subtree() {
    let mut world = World::new();
    let parent = world.add_empty_node("Root", Transform::from_translation(Vec3::X));
    let child = world.add_empty_node("Nested", Transform::from_translation(Vec3::Y));
    world.set_model_group_parent(child, Some(parent)).unwrap();

    let copy = world.duplicate_model_group(parent).unwrap();
    let copied_child = world
        .model_group_ids()
        .iter()
        .copied()
        .find(|&id| world.model_group_parent(id) == Some(copy))
        .unwrap();

    assert!(world.model_group(parent).unwrap().source_path.is_none());
    assert!(world.model_group(copy).unwrap().source_path.is_none());
    assert_eq!(world.model_group(copied_child).unwrap().name, "Nested");
}

#[test]
fn reparenting_rejects_transforms_that_require_shear() {
    let mut world = World::new();
    let parent = world.add_empty_node(
        "Nonuniform parent",
        Transform::new(Vec3::ZERO, Quat::IDENTITY, Vec3::new(2.0, 1.0, 1.0)),
    );
    let child = world.add_empty_node(
        "Rotated child",
        Transform::new(Vec3::ZERO, Quat::from_rotation_z(0.5), Vec3::ONE),
    );
    let original = world.model_group(child).unwrap().transform;

    assert!(
        world
            .reparent_model_group_preserving_world(child, Some(parent))
            .is_err()
    );
    assert_eq!(world.model_group_parent(child), None);
    assert_eq!(
        world.model_group(child).unwrap().transform.rotation,
        original.rotation
    );
}

#[test]
fn removing_model_group_removes_its_nested_groups() {
    let mut world = World::new();
    let parent = world.add_model_group("Parent", PathBuf::from("parent.glb"), Transform::default());
    let child = world.add_model_group("Child", PathBuf::from("child.glb"), Transform::default());
    world.set_model_group_parent(child, Some(parent)).unwrap();
    let object = world
        .add_group_object(
            child,
            RenderObject::new(Transform::default(), MeshId(0), MaterialId(0)),
        )
        .unwrap();

    world.remove_model_group(parent).unwrap();

    assert!(world.model_group(parent).is_none());
    assert!(world.model_group(child).is_none());
    assert!(world.get_object(object).is_none());
}

#[test]
fn duplicating_model_group_copies_its_nested_groups() {
    let mut world = World::new();
    let parent = world.add_model_group(
        "Parent",
        PathBuf::from("parent.glb"),
        Transform::from_translation(Vec3::new(2.0, 0.0, 0.0)),
    );
    let child = world.add_model_group(
        "Child",
        PathBuf::from("child.glb"),
        Transform::from_translation(Vec3::new(0.0, 3.0, 0.0)),
    );
    world.set_model_group_parent(child, Some(parent)).unwrap();
    world
        .add_group_object(
            child,
            RenderObject::new(Transform::default(), MeshId(0), MaterialId(0)),
        )
        .unwrap();

    let copy = world.duplicate_model_group(parent).unwrap();
    let copied_child = world
        .model_group_ids()
        .iter()
        .copied()
        .find(|&id| world.model_group_parent(id) == Some(copy))
        .unwrap();

    assert_eq!(world.model_group(copy).unwrap().name, "Parent Copy");
    assert_eq!(world.model_group(copied_child).unwrap().name, "Child");
    assert_eq!(
        world
            .model_group_world_matrix(copied_child)
            .transform_point3(Vec3::ZERO),
        Vec3::new(3.0, 3.0, 0.0)
    );
    assert_eq!(world.model_group(copied_child).unwrap().objects.len(), 1);
}
