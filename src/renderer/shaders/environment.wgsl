// Part of the shared shader module; depends on declarations in common.wgsl.
fn environment_uv(direction: vec3<f32>) -> vec2<f32> {
    let d = safe_normalize(direction, vec3<f32>(0.0, 1.0, 0.0));
    return vec2<f32>(
        atan2(d.z, d.x) / (2.0 * PI) + 0.5,
        acos(clamp(d.y, -1.0, 1.0)) / PI,
    );
}

fn sample_environment(direction: vec3<f32>, mip: f32) -> vec3<f32> {
    return textureSampleLevel(t_environment, s_environment, environment_uv(direction), mip).rgb;
}

fn sample_prefiltered_environment(direction: vec3<f32>, roughness: f32) -> vec3<f32> {
    let max_mip = f32(textureNumLevels(t_prefiltered_environment) - 1u);
    return textureSampleLevel(
        t_prefiltered_environment,
        s_environment,
        environment_uv(direction),
        roughness * max_mip,
    ).rgb;
}

fn diffuse_irradiance(normal: vec3<f32>) -> vec3<f32> {
    return textureSampleLevel(t_irradiance, s_environment, environment_uv(normal), 0.0).rgb;
}

fn sanitize_hdr_color(color: vec3<f32>) -> vec3<f32> {
    let non_nan_color = select(vec3<f32>(0.0), color, color == color);
    return clamp(non_nan_color, vec3<f32>(0.0), vec3<f32>(60000.0));
}

fn transform_uv(uv: vec2<f32>, transform: array<vec4<f32>, 2>) -> vec2<f32> {
    return vec2<f32>(
        dot(transform[0].xy, uv) + transform[0].z,
        dot(transform[1].xy, uv) + transform[1].z,
    );
}

fn apply_normal_map(
    normal: vec3<f32>,
    world_tangent: vec4<f32>,
    sampled: vec3<f32>,
    normal_scale: f32,
    uv_transform: array<vec4<f32>, 2>,
) -> vec3<f32> {
    if normal_scale == 0.0 {
        return normal;
    }
    let fallback_axis = select(
        vec3<f32>(0.0, 0.0, 1.0),
        vec3<f32>(0.0, 1.0, 0.0),
        abs(normal.z) > 0.999,
    );
    let fallback_tangent = safe_normalize(cross(normal, fallback_axis), vec3<f32>(1.0, 0.0, 0.0));
    let source_tangent = safe_normalize(
        world_tangent.xyz - normal * dot(normal, world_tangent.xyz),
        fallback_tangent,
    );
    let source_bitangent = cross(normal, source_tangent) * world_tangent.w;
    let transform_determinant =
        uv_transform[0].x * uv_transform[1].y - uv_transform[0].y * uv_transform[1].x;
    if abs(transform_determinant) <= 1e-8 {
        return normal;
    }
    let transform_handedness = select(-1.0, 1.0, transform_determinant > 0.0);
    let tangent = safe_normalize(
        (source_tangent * uv_transform[1].y - source_bitangent * uv_transform[1].x)
            * transform_handedness,
        source_tangent,
    );
    let bitangent = safe_normalize(
        (source_tangent * -uv_transform[0].y + source_bitangent * uv_transform[0].x)
            * transform_handedness,
        source_bitangent,
    );
    let tangent_normal = safe_normalize(
        vec3<f32>(sampled.xy * normal_scale, sampled.z),
        vec3<f32>(0.0, 0.0, 1.0),
    );
    return safe_normalize(
        tangent * tangent_normal.x + bitangent * tangent_normal.y + normal * tangent_normal.z,
        normal,
    );
}

