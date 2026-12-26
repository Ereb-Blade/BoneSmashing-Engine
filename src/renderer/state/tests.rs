use super::*;
use crate::scene::LocalLight;
use glam::Vec3;

#[test]
fn failed_asset_upload_stages_leave_active_resources_unchanged() {
    let failures = [
        "material creation failed",
        "mesh creation failed",
        "morph buffer preparation failed",
    ];
    for failure in failures {
        let mut meshes = vec![1, 2];
        let mut materials = vec![10];
        let upload_result: Result<((), ()), String> = Err(failure.to_owned());

        assert!(
            commit_staged_asset_batch(
                &mut meshes,
                &mut materials,
                vec![3],
                vec![11],
                upload_result,
                Ok(()),
            )
            .is_err()
        );
        assert_eq!(meshes, [1, 2]);
        assert_eq!(materials, [10]);
    }

    let mut meshes = vec![1, 2];
    let mut materials = vec![10];
    assert!(
        commit_staged_asset_batch(
            &mut meshes,
            &mut materials,
            vec![3],
            vec![11],
            Ok(((), ())),
            Err("GPU validation failed".to_owned()),
        )
        .is_err()
    );
    assert_eq!(meshes, [1, 2]);
    assert_eq!(materials, [10]);
}

#[test]
fn successful_asset_upload_commits_staged_resources() {
    let mut meshes = vec![1, 2];
    let mut materials = vec![10];

    let (loaded, _) = commit_staged_asset_batch(
        &mut meshes,
        &mut materials,
        vec![3],
        vec![11, 12],
        Ok((7, ())),
        Ok(()),
    )
    .unwrap();

    assert_eq!(loaded, 7);
    assert_eq!(meshes, [1, 2, 3]);
    assert_eq!(materials, [10, 11, 12]);
}

#[test]
fn screen_coverage_unions_overlapping_mesh_bounds() {
    let area = rectangle_union_area(&[(0.0, 0.0, 0.5, 1.0), (0.25, 0.0, 0.75, 1.0)]);

    assert!((area - 0.75).abs() < f32::EPSILON);
}

#[test]
fn gpu_timestamps_require_encoder_timestamp_support() {
    let timestamp_features =
        wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS;

    assert_eq!(
        gpu_timestamp_features(timestamp_features),
        timestamp_features
    );
    assert!(gpu_timestamp_features(wgpu::Features::TIMESTAMP_QUERY).is_empty());
    assert!(gpu_timestamp_features(wgpu::Features::empty()).is_empty());
}

#[test]
fn gpu_timestamp_delta_converts_ticks_to_milliseconds() {
    assert_eq!(timestamp_delta_ms(100, 1_100, 1_000.0), Some(1.0));
    assert_eq!(timestamp_delta_ms(1_100, 100, 1_000.0), None);
    assert_eq!(timestamp_delta_ms(0, 1, 0.0), None);
}

#[test]
fn gpu_timestamp_sample_separates_render_passes() {
    let sample = gpu_timing_sample(
        [
            100, 200, 300, 300, 700, 700, 800, 800, 900, 900, 1_000, 1_100,
        ],
        1_000.0,
    )
    .unwrap();

    assert_eq!(
        sample,
        GpuTimingSample {
            frame_ms: 1.0,
            shadow_map_ms: 0.1,
            opaque_pass_ms: 0.4,
            transparent_pass_ms: 0.1,
            glass_pass_ms: 0.1,
            postprocess_pass_ms: 0.1,
        }
    );
}

#[test]
fn light_uniform_matches_wgsl_layout() {
    assert_eq!(std::mem::size_of::<LocalLightUniform>(), 64);
    assert_eq!(std::mem::size_of::<LightUniform>(), 1136);
}

#[test]
fn light_uniform_packs_enabled_point_and_spot_lights() {
    let point = LocalLight::point("Point", [1.0, 2.0, 3.0]);
    let mut spot = LocalLight::spot("Spot", [4.0, 5.0, 6.0], [0.0, -2.0, 0.0]);
    spot.casts_shadows = true;
    let mut disabled = LocalLight::point("Disabled", [0.0; 3]);
    disabled.enabled = false;
    let mut world = World::new();
    world.add_local_light(point).unwrap();
    world.add_local_light(spot).unwrap();
    world.add_local_light(disabled).unwrap();
    for index in 1..MAX_LOCAL_SHADOW_SPOTLIGHTS {
        let mut spot = LocalLight::spot(
            format!("Shadow spot {index}"),
            [index as f32, 5.0, 6.0],
            [0.0, -1.0, 0.0],
        );
        spot.casts_shadows = true;
        world.add_local_light(spot).unwrap();
    }
    let uniform = build_light_uniform(RendererSettings::default(), &world);

    assert_eq!(uniform.local_light_info[0], 5);
    assert_eq!(uniform.local_lights[0].position_range, [1.0, 2.0, 3.0, 8.0]);
    assert_eq!(uniform.local_lights[0].direction_type[3], 0.0);
    assert_eq!(uniform.local_lights[1].position_range[..3], [4.0, 5.0, 6.0]);
    assert_eq!(
        uniform.local_lights[1].direction_type,
        [0.0, -1.0, 0.0, 1.0]
    );
    assert!(uniform.local_lights[1].spot_angles[0] > uniform.local_lights[1].spot_angles[1]);
    assert_eq!(uniform.local_lights[1].spot_angles[2], 1.0);
    for slot in 0..MAX_LOCAL_SHADOW_SPOTLIGHTS {
        assert_eq!(
            uniform.local_lights[slot + 1].spot_angles[2],
            (slot + 1) as f32
        );
    }
}

#[test]
fn shadow_camera_contains_scene_center_in_depth_range() {
    let clip = directional_shadow_matrix(RendererSettings::default().key_light_direction())
        * Vec3::new(0.0, 1.5, 0.0).extend(1.0);
    let ndc = clip.truncate() / clip.w;

    assert!(ndc.x.abs() < 1e-5);
    assert!(ndc.y.abs() < 1e-5);
    assert!((0.0..1.0).contains(&ndc.z));
}

#[test]
fn spotlight_shadow_camera_projects_its_axis_into_the_depth_range() {
    let light_position = Vec3::new(2.0, 5.0, 3.0);
    let direction = Vec3::new(-0.2, -1.0, -0.3).normalize();
    let matrix = spotlight_shadow_matrix(light_position, direction, 35.0, 12.0).unwrap();
    let clip = matrix * (light_position + direction * 5.0).extend(1.0);
    let ndc = clip.truncate() / clip.w;

    assert!(ndc.x.abs() < 1e-5);
    assert!(ndc.y.abs() < 1e-5);
    assert!((0.0..1.0).contains(&ndc.z));
}

#[test]
fn spotlight_shadow_camera_rejects_invalid_light_settings() {
    assert!(spotlight_shadow_matrix(Vec3::ZERO, Vec3::ZERO, 35.0, 12.0).is_none());
    assert!(spotlight_shadow_matrix(Vec3::ZERO, -Vec3::Y, 0.0, 12.0).is_none());
}

#[test]
fn scene_shadow_camera_fits_bounds_outside_the_legacy_volume() {
    let ray_direction = Vec3::new(0.3, -1.0, 0.2).normalize();
    let bounds = [
        (Vec3::new(25.0, 4.0, -15.0), 2.0),
        (Vec3::new(-18.0, 1.0, 24.0), 1.5),
    ];
    let matrix = directional_shadow_matrix_for_bounds(ray_direction, &bounds);
    let up = if ray_direction.dot(Vec3::Y).abs() > 0.98 {
        Vec3::X
    } else {
        Vec3::Y
    };
    let light_orientation = crate::math::look_at_rh(Vec3::ZERO, ray_direction, up);
    let light_to_world = light_orientation.inverse();

    for (center, radius) in bounds {
        let light_center = light_orientation.transform_point3(center);
        for axis in [Vec3::X, Vec3::Y, Vec3::Z] {
            for sign in [-1.0, 1.0] {
                let light_point = light_center + axis * (radius * sign);
                let world_point = light_to_world.transform_point3(light_point);
                let clip = matrix * world_point.extend(1.0);
                let ndc = clip.truncate() / clip.w;

                assert!((-1.0..=1.0).contains(&ndc.x));
                assert!((-1.0..=1.0).contains(&ndc.y));
                assert!((0.0..=1.0).contains(&ndc.z));
            }
        }
    }
}

#[test]
fn scene_shadow_camera_falls_back_without_valid_bounds() {
    let ray_direction = RendererSettings::default().key_light_direction();

    assert_eq!(
        directional_shadow_matrix_for_bounds(ray_direction, &[]),
        directional_shadow_matrix(ray_direction)
    );
    assert_eq!(
        directional_shadow_matrix_for_bounds(ray_direction, &[(Vec3::splat(f32::NAN), f32::NAN)]),
        directional_shadow_matrix(ray_direction)
    );
}

#[test]
fn frustum_culling_keeps_large_scene_mesh_at_all_camera_yaws() {
    let view_distance = 20.0;
    let proj = crate::math::perspective_rh(
        45.0_f32.to_radians(),
        16.0 / 9.0,
        crate::config::Z_NEAR,
        crate::config::Z_FAR,
    );

    for step in 0..360 {
        let yaw = (step as f32).to_radians();
        let eye = Vec3::new(yaw.sin() * view_distance, 4.0, yaw.cos() * view_distance);
        let forward = Vec3::ZERO - eye;
        let view = crate::math::look_at_rh(eye, Vec3::ZERO, Vec3::Y);
        let _ = forward;
        assert!(
            sphere_in_view(Vec3::ZERO, 12.0, proj * view),
            "large mesh was culled at yaw {step}"
        );
    }
}

#[test]
fn frustum_culling_uses_wgpu_zero_to_one_depth_range() {
    let projection = crate::math::perspective_rh(
        45.0_f32.to_radians(),
        1.0,
        crate::config::Z_NEAR,
        crate::config::Z_FAR,
    );
    let view = crate::math::look_at_rh(Vec3::ZERO, Vec3::X, Vec3::Y);
    let view_projection = projection * view;

    assert!(!sphere_in_view(
        Vec3::new(0.05, 0.0, 0.0),
        0.01,
        view_projection
    ));
    assert!(sphere_in_view(
        Vec3::new(0.12, 0.0, 0.0),
        0.03,
        view_projection
    ));
    assert!(!sphere_in_view(
        Vec3::new(1001.0, 0.0, 0.0),
        0.05,
        view_projection
    ));
    assert!(sphere_in_view(
        Vec3::new(999.95, 0.0, 0.0),
        0.1,
        view_projection
    ));
}

#[test]
fn skinned_meshes_are_not_culled_by_bind_pose_bounds() {
    let projection = crate::math::perspective_rh(
        45.0_f32.to_radians(),
        1.0,
        crate::config::Z_NEAR,
        crate::config::Z_FAR,
    );
    let view = crate::math::look_at_rh(Vec3::ZERO, Vec3::X, Vec3::Y);
    let bounds = Some((Vec3::new(0.05, 0.0, 0.0), 0.01));

    assert!(!object_in_view(
        bounds,
        Mat4::IDENTITY,
        false,
        projection * view
    ));
    assert!(object_in_view(
        bounds,
        Mat4::IDENTITY,
        true,
        projection * view
    ));
}

#[test]
fn default_floor_bounds_remain_visible_while_camera_rotates() {
    let projection = crate::math::perspective_rh(
        45.0_f32.to_radians(),
        16.0 / 9.0,
        crate::config::Z_NEAR,
        crate::config::Z_FAR,
    );
    let eye = Vec3::new(0.0, 2.0, 6.0);
    for step in 0..360 {
        let yaw = (step as f32).to_radians();
        let forward = Vec3::new(yaw.cos(), -0.2, yaw.sin()).normalize();
        let view = crate::math::look_at_rh(eye, eye + forward, Vec3::Y);
        assert!(
            sphere_in_view(Vec3::new(0.0, -1.0, 0.0), 15.0, projection * view),
            "default floor bounds were culled at yaw {step}"
        );
    }
}

#[test]
fn glass_sphere_bounds_remain_visible_when_camera_tracks_it() {
    let projection = crate::math::perspective_rh(
        45.0_f32.to_radians(),
        16.0 / 9.0,
        crate::config::Z_NEAR,
        crate::config::Z_FAR,
    );
    let sphere_center = Vec3::new(2.0, -0.32, 0.0);
    for step in 0..360 {
        let angle = (step as f32).to_radians();
        let eye = sphere_center + Vec3::new(angle.cos(), 0.0, angle.sin()) * 6.0;
        let view = crate::math::look_at_rh(eye, sphere_center, Vec3::Y);
        assert!(
            sphere_in_view(sphere_center, 0.68, projection * view),
            "glass sphere was culled at camera angle {step}"
        );
    }
}

#[test]
fn parses_supported_assets_without_a_gpu_device() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let obj_path = manifest_dir
        .join("assets")
        .join("models")
        .join("sample.obj");
    let gltf_path = manifest_dir
        .join("assets")
        .join("models")
        .join("sample.gltf");

    assert!(matches!(parse_asset(&obj_path), Ok(ParsedAsset::Obj(_))));
    assert!(matches!(parse_asset(&gltf_path), Ok(ParsedAsset::Gltf(_))));
}

#[test]
fn rejects_unsupported_asset_extensions() {
    let error = parse_asset(Path::new("model.fbx")).unwrap_err();

    assert!(error.contains("Unsupported model format"));
}
