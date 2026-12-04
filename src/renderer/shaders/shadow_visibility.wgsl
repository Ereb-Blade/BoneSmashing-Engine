// Part of the shared shader module; depends on declarations in common.wgsl.
fn shadow_visibility(
    world_pos: vec3<f32>,
    offset_normal: vec3<f32>,
    face_normal: vec3<f32>,
    light_dir: vec3<f32>,
) -> f32 {
    let normal_light = clamp(dot(face_normal, light_dir), 0.0, 1.0);
    let offset_normal_light = clamp(dot(offset_normal, light_dir), 0.0, 1.0);
    let normal_bias = 0.015 * (1.0 - offset_normal_light);
    let light_clip = shadow_matrix * vec4<f32>(world_pos + offset_normal * normal_bias, 1.0);
    let projected = light_clip.xyz / light_clip.w;
    let uv = projected.xy * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5);
    if projected.z <= 0.0 || projected.z >= 1.0
        || any(uv <= vec2<f32>(0.0)) || any(uv >= vec2<f32>(1.0)) {
        return 1.0;
    }

    let texel = 1.0 / vec2<f32>(textureDimensions(t_shadow));
    let bias = max(0.0005 * (1.0 - normal_light), 0.00015);
    let pcf_samples = u32(light.render_options.x + 0.5);
    if pcf_samples == 2u {
        var visibility = 0.0;
        for (var index = 0u; index < 2u; index += 1u) {
            visibility += textureSampleCompare(
                t_shadow,
                s_shadow,
                uv + SHADOW_PCF_OFFSETS_2[index] * texel,
                projected.z - bias,
            );
        }
        return visibility / 2.0;
    }

    if pcf_samples == 4u {
        var visibility = 0.0;
        for (var index = 0u; index < 4u; index += 1u) {
            visibility += textureSampleCompare(
                t_shadow,
                s_shadow,
                uv + SHADOW_PCF_OFFSETS_4[index] * texel,
                projected.z - bias,
            );
        }
        return visibility / 4.0;
    }

    if pcf_samples == 8u {
        var visibility = 0.0;
        for (var index = 0u; index < 8u; index += 1u) {
            visibility += textureSampleCompare(
                t_shadow,
                s_shadow,
                uv + SHADOW_PCF_OFFSETS_8[index] * texel,
                projected.z - bias,
            );
        }
        return visibility / 8.0;
    }

    var visibility = 0.0;
    for (var index = 0u; index < 16u; index += 1u) {
        visibility += textureSampleCompare(
            t_shadow,
            s_shadow,
            uv + SHADOW_PCF_OFFSETS[index] * texel,
            projected.z - bias,
        );
    }
    return visibility / 16.0;
}

fn spotlight_shadow_visibility(
    world_pos: vec3<f32>,
    offset_normal: vec3<f32>,
    face_normal: vec3<f32>,
    light_dir: vec3<f32>,
    shadow_layer: u32,
) -> f32 {
    let normal_light = clamp(dot(face_normal, light_dir), 0.0, 1.0);
    let offset_normal_light = clamp(dot(offset_normal, light_dir), 0.0, 1.0);
    let normal_bias = 0.015 * (1.0 - offset_normal_light);
    let light_clip = spot_shadow_matrices.matrices[shadow_layer]
        * vec4<f32>(world_pos + offset_normal * normal_bias, 1.0);
    let projected = light_clip.xyz / light_clip.w;
    let uv = projected.xy * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5);
    if projected.z <= 0.0 || projected.z >= 1.0
        || any(uv <= vec2<f32>(0.0)) || any(uv >= vec2<f32>(1.0)) {
        return 1.0;
    }

    let texel = 1.0 / vec2<f32>(textureDimensions(t_spot_shadow));
    let bias = max(0.0005 * (1.0 - normal_light), 0.00015);
    let pcf_samples = u32(light.render_options.x + 0.5);
    if pcf_samples == 2u {
        var visibility = 0.0;
        for (var index = 0u; index < 2u; index += 1u) {
            visibility += textureSampleCompare(
                t_spot_shadow,
                s_shadow,
                uv + SHADOW_PCF_OFFSETS_2[index] * texel,
                i32(shadow_layer),
                projected.z - bias,
            );
        }
        return visibility / 2.0;
    }

    if pcf_samples == 4u {
        var visibility = 0.0;
        for (var index = 0u; index < 4u; index += 1u) {
            visibility += textureSampleCompare(
                t_spot_shadow,
                s_shadow,
                uv + SHADOW_PCF_OFFSETS_4[index] * texel,
                i32(shadow_layer),
                projected.z - bias,
            );
        }
        return visibility / 4.0;
    }

    if pcf_samples == 8u {
        var visibility = 0.0;
        for (var index = 0u; index < 8u; index += 1u) {
            visibility += textureSampleCompare(
                t_spot_shadow,
                s_shadow,
                uv + SHADOW_PCF_OFFSETS_8[index] * texel,
                i32(shadow_layer),
                projected.z - bias,
            );
        }
        return visibility / 8.0;
    }

    var visibility = 0.0;
    for (var index = 0u; index < 16u; index += 1u) {
        visibility += textureSampleCompare(
            t_spot_shadow,
            s_shadow,
            uv + SHADOW_PCF_OFFSETS[index] * texel,
            i32(shadow_layer),
            projected.z - bias,
        );
    }
    return visibility / 16.0;
}

