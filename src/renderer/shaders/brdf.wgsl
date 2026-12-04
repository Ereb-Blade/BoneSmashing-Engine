// Part of the shared shader module; depends on declarations in common.wgsl.
fn fresnel_schlick(cos_theta: f32, f0: vec3<f32>) -> vec3<f32> {
    return f0 + (vec3<f32>(1.0) - f0) * pow5(1.0 - clamp(cos_theta, 0.0, 1.0));
}

fn distribution_ggx(n_dot_h: f32, roughness: f32) -> f32 {
    let alpha = roughness * roughness;
    let alpha_squared = alpha * alpha;
    let denominator = n_dot_h * n_dot_h * (alpha_squared - 1.0) + 1.0;
    return alpha_squared / max(PI * denominator * denominator, 1e-6);
}

fn geometry_schlick_ggx(n_dot_direction: f32, roughness: f32) -> f32 {
    let alpha = roughness * roughness;
    let alpha_squared = alpha * alpha;
    let denominator = n_dot_direction
        + sqrt(alpha_squared + (1.0 - alpha_squared) * n_dot_direction * n_dot_direction);
    return 2.0 * n_dot_direction / max(denominator, 1e-6);
}

fn evaluate_direct_light(
    normal: vec3<f32>,
    view_dir: vec3<f32>,
    light_dir: vec3<f32>,
    radiance: vec3<f32>,
    base_color: vec3<f32>,
    metallic: f32,
    roughness: f32,
    f0: vec3<f32>,
    specular_weight: vec3<f32>,
) -> vec3<f32> {
    let n_dot_l = max(dot(normal, light_dir), 0.0);
    let n_dot_v = max(dot(normal, view_dir), 0.0);
    if n_dot_l <= 0.0 || n_dot_v <= 0.0 {
        return vec3<f32>(0.0);
    }

    let half_dir = safe_normalize(view_dir + light_dir, normal);
    let n_dot_h = max(dot(normal, half_dir), 0.0);
    let h_dot_v = max(dot(half_dir, view_dir), 0.0);
    let fresnel = fresnel_schlick(h_dot_v, f0) * specular_weight;
    let distribution = distribution_ggx(n_dot_h, roughness);
    let geometry = geometry_schlick_ggx(n_dot_v, roughness)
        * geometry_schlick_ggx(n_dot_l, roughness);
    let specular = distribution * geometry * fresnel
        / max(4.0 * n_dot_v * n_dot_l, 1e-5);
    let diffuse_weight = (vec3<f32>(1.0) - fresnel) * (1.0 - metallic);
    let diffuse = diffuse_weight * base_color / PI;
    return (diffuse + specular) * radiance * n_dot_l;
}

fn evaluate_local_lights(
    world_pos: vec3<f32>,
    normal: vec3<f32>,
    offset_normal: vec3<f32>,
    face_normal: vec3<f32>,
    view_dir: vec3<f32>,
    base_color: vec3<f32>,
    metallic: f32,
    roughness: f32,
    f0: vec3<f32>,
    specular_weight: vec3<f32>,
) -> vec3<f32> {
    var contribution = vec3<f32>(0.0);
    for (var index = 0u; index < light.local_light_info.x; index += 1u) {
        let local = light.local_lights[index];
        let to_light = local.position_range.xyz - world_pos;
        let distance_squared = dot(to_light, to_light);
        if distance_squared <= 1e-8 {
            continue;
        }
        let distance = sqrt(distance_squared);
        let range = local.position_range.w;
        if distance >= range {
            continue;
        }
        let light_dir = to_light / distance;
        var spot_factor = 1.0;
        if local.direction_type.w > 0.5 {
            let spot_cosine = dot(-light_dir, safe_normalize(local.direction_type.xyz, vec3<f32>(0.0, -1.0, 0.0)));
            spot_factor = smoothstep(local.spot_angles.y, local.spot_angles.x, spot_cosine);
            if spot_factor <= 0.0 {
                continue;
            }
        }
        let range_factor = clamp(1.0 - pow(distance / range, 4.0), 0.0, 1.0);
        let attenuation = range_factor * range_factor / max(distance_squared, 0.01);
        let radiance = local.color_intensity.rgb
            * (local.color_intensity.w * attenuation * spot_factor);
        var visibility = 1.0;
        if local.spot_angles.z > 0.5 {
            visibility = spotlight_shadow_visibility(
                world_pos,
                offset_normal,
                face_normal,
                light_dir,
                u32(local.spot_angles.z + 0.5) - 1u,
            );
        }
        contribution += evaluate_direct_light(
            normal,
            view_dir,
            light_dir,
            radiance,
            base_color,
            metallic,
            roughness,
            f0,
            specular_weight,
        ) * visibility;
    }
    return contribution;
}

