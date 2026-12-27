// Bloom, screen-space ambient occlusion and eye adaptation.
// Part of the shared shader module; depends on declarations in common.wgsl,
// environment.wgsl and postprocess.wgsl.

struct PostFx {
    arguments: vec4<f32>, // x=bloom threshold, y=bloom intensity, z=SSAO radius, w=SSAO strength
    flags: vec4<u32>, // x=bloom enabled, y=SSAO enabled, z=auto exposure enabled
    exposure: vec4<f32>, // x=target luminance, y=adaptation speed, z=min exposure, w=max exposure
    timing: vec4<f32>, // x=frame delta seconds
    bloom: vec4<f32>, // x=soft-knee width
};

@group(3) @binding(4) var<uniform> post_fx: PostFx;
@group(3) @binding(5) var t_post_scene: texture_2d<f32>;
@group(3) @binding(6) var t_post_bloom: texture_2d<f32>;
@group(3) @binding(7) var t_post_ssao: texture_2d<f32>;
@group(3) @binding(8) var t_post_exposure: texture_2d<f32>;
@group(3) @binding(9) var s_post_fx: sampler;
@group(3) @binding(10) var t_post_depth: texture_depth_2d;

@fragment
fn fs_bloom_prefilter(input: PostProcessOut) -> @location(0) vec4<f32> {
    let uv = input.uv;
    let texel = 1.0 / vec2<f32>(textureDimensions(t_post_scene));
    let a = sanitize_hdr_color(
        textureSample(t_post_scene, s_post_fx, uv + vec2<f32>(-2.0, 2.0) * texel).rgb,
    );
    let b = sanitize_hdr_color(
        textureSample(t_post_scene, s_post_fx, uv + vec2<f32>(0.0, 2.0) * texel).rgb,
    );
    let c = sanitize_hdr_color(
        textureSample(t_post_scene, s_post_fx, uv + vec2<f32>(2.0, 2.0) * texel).rgb,
    );
    let d = sanitize_hdr_color(
        textureSample(t_post_scene, s_post_fx, uv + vec2<f32>(-2.0, 0.0) * texel).rgb,
    );
    let e = sanitize_hdr_color(textureSample(t_post_scene, s_post_fx, uv).rgb);
    let f = sanitize_hdr_color(
        textureSample(t_post_scene, s_post_fx, uv + vec2<f32>(2.0, 0.0) * texel).rgb,
    );
    let g = sanitize_hdr_color(
        textureSample(t_post_scene, s_post_fx, uv + vec2<f32>(-2.0, -2.0) * texel).rgb,
    );
    let h = sanitize_hdr_color(
        textureSample(t_post_scene, s_post_fx, uv + vec2<f32>(0.0, -2.0) * texel).rgb,
    );
    let i = sanitize_hdr_color(
        textureSample(t_post_scene, s_post_fx, uv + vec2<f32>(2.0, -2.0) * texel).rgb,
    );
    let j = sanitize_hdr_color(
        textureSample(t_post_scene, s_post_fx, uv + vec2<f32>(-1.0, 1.0) * texel).rgb,
    );
    let k = sanitize_hdr_color(
        textureSample(t_post_scene, s_post_fx, uv + vec2<f32>(1.0, 1.0) * texel).rgb,
    );
    let l = sanitize_hdr_color(
        textureSample(t_post_scene, s_post_fx, uv + vec2<f32>(-1.0, -1.0) * texel).rgb,
    );
    let m = sanitize_hdr_color(
        textureSample(t_post_scene, s_post_fx, uv + vec2<f32>(1.0, -1.0) * texel).rgb,
    );
    var color = e * 0.125
        + (a + c + g + i) * 0.03125
        + (b + d + f + h) * 0.0625
        + (j + k + l + m) * 0.125;
    // Clamp fireflies before thresholding so a single HDR pixel cannot
    // dominate a whole blurred mip level.
    color = min(color, vec3<f32>(64.0));
    let brightness = dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
    let threshold = post_fx.arguments.x;
    let knee = max(post_fx.bloom.x, 0.0001);
    let soft = clamp(brightness - threshold + knee, 0.0, 2.0 * knee);
    let soft_value = soft * soft / (4.0 * knee);
    let contribution = max(soft_value, brightness - threshold) / max(brightness, 0.0001);
    return vec4<f32>(color * contribution, 1.0);
}

@fragment
fn fs_bloom_downsample(input: PostProcessOut) -> @location(0) vec4<f32> {
    let uv = input.uv;
    let texel = 1.0 / vec2<f32>(textureDimensions(t_post_bloom));
    let a = sanitize_hdr_color(
        textureSample(t_post_bloom, s_post_fx, uv + vec2<f32>(-2.0, 2.0) * texel).rgb,
    );
    let b = sanitize_hdr_color(
        textureSample(t_post_bloom, s_post_fx, uv + vec2<f32>(0.0, 2.0) * texel).rgb,
    );
    let c = sanitize_hdr_color(
        textureSample(t_post_bloom, s_post_fx, uv + vec2<f32>(2.0, 2.0) * texel).rgb,
    );
    let d = sanitize_hdr_color(
        textureSample(t_post_bloom, s_post_fx, uv + vec2<f32>(-2.0, 0.0) * texel).rgb,
    );
    let e = sanitize_hdr_color(textureSample(t_post_bloom, s_post_fx, uv).rgb);
    let f = sanitize_hdr_color(
        textureSample(t_post_bloom, s_post_fx, uv + vec2<f32>(2.0, 0.0) * texel).rgb,
    );
    let g = sanitize_hdr_color(
        textureSample(t_post_bloom, s_post_fx, uv + vec2<f32>(-2.0, -2.0) * texel).rgb,
    );
    let h = sanitize_hdr_color(
        textureSample(t_post_bloom, s_post_fx, uv + vec2<f32>(0.0, -2.0) * texel).rgb,
    );
    let i = sanitize_hdr_color(
        textureSample(t_post_bloom, s_post_fx, uv + vec2<f32>(2.0, -2.0) * texel).rgb,
    );
    let j = sanitize_hdr_color(
        textureSample(t_post_bloom, s_post_fx, uv + vec2<f32>(-1.0, 1.0) * texel).rgb,
    );
    let k = sanitize_hdr_color(
        textureSample(t_post_bloom, s_post_fx, uv + vec2<f32>(1.0, 1.0) * texel).rgb,
    );
    let l = sanitize_hdr_color(
        textureSample(t_post_bloom, s_post_fx, uv + vec2<f32>(-1.0, -1.0) * texel).rgb,
    );
    let m = sanitize_hdr_color(
        textureSample(t_post_bloom, s_post_fx, uv + vec2<f32>(1.0, -1.0) * texel).rgb,
    );
    let color = e * 0.125
        + (a + c + g + i) * 0.03125
        + (b + d + f + h) * 0.0625
        + (j + k + l + m) * 0.125;
    return vec4<f32>(color, 1.0);
}

@fragment
fn fs_bloom_upsample(input: PostProcessOut) -> @location(0) vec4<f32> {
    let uv = input.uv;
    let texel = 1.0 / vec2<f32>(textureDimensions(t_post_bloom));
    let center = textureSample(t_post_bloom, s_post_fx, uv).rgb;
    let left = textureSample(t_post_bloom, s_post_fx, uv - vec2<f32>(texel.x, 0.0)).rgb;
    let right = textureSample(t_post_bloom, s_post_fx, uv + vec2<f32>(texel.x, 0.0)).rgb;
    let top = textureSample(t_post_bloom, s_post_fx, uv - vec2<f32>(0.0, texel.y)).rgb;
    let bottom = textureSample(t_post_bloom, s_post_fx, uv + vec2<f32>(0.0, texel.y)).rgb;
    let top_left = textureSample(
        t_post_bloom,
        s_post_fx,
        uv + vec2<f32>(-texel.x, -texel.y),
    ).rgb;
    let top_right = textureSample(
        t_post_bloom,
        s_post_fx,
        uv + vec2<f32>(texel.x, -texel.y),
    ).rgb;
    let bottom_left = textureSample(
        t_post_bloom,
        s_post_fx,
        uv + vec2<f32>(-texel.x, texel.y),
    ).rgb;
    let bottom_right = textureSample(
        t_post_bloom,
        s_post_fx,
        uv + vec2<f32>(texel.x, texel.y),
    ).rgb;
    let color = center * 4.0
        + (left + right + top + bottom) * 2.0
        + (top_left + top_right + bottom_left + bottom_right);
    return vec4<f32>(color / 16.0, 1.0);
}

fn post_depth_at(uv: vec2<f32>) -> f32 {
    let dimensions = textureDimensions(t_post_depth);
    let limit = vec2<f32>(f32(dimensions.x) - 1.0, f32(dimensions.y) - 1.0);
    let coordinate = clamp(uv * vec2<f32>(f32(dimensions.x), f32(dimensions.y)), vec2<f32>(0.0), limit);
    let pixel = vec2<i32>(i32(coordinate.x), i32(coordinate.y));
    return textureLoad(t_post_depth, pixel, 0);
}

fn post_world_from_depth(uv: vec2<f32>, depth: f32) -> vec3<f32> {
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let clip = camera.inverse_view_proj * vec4<f32>(ndc, depth, 1.0);
    return clip.xyz / clip.w;
}

@fragment
fn fs_ssao(input: PostProcessOut) -> @location(0) vec4<f32> {
    if post_fx.flags.y == 0u {
        return vec4<f32>(1.0);
    }
    let depth = post_depth_at(input.uv);
    if depth >= 0.99999 {
        return vec4<f32>(1.0);
    }

    let camera_position = camera.view_pos.xyz;
    let world = post_world_from_depth(input.uv, depth);
    let view = world - camera_position;
    var normal = safe_normalize(
        cross(dpdx(view), dpdy(view)),
        vec3<f32>(0.0, 1.0, 0.0),
    );
    if dot(normal, view) > 0.0 {
        normal = -normal;
    }

    // Rotate the kernel per pixel instead of using a repeating screen tile:
    // a tile can leave visible square cells after a finite blur kernel.
    let pixel = input.uv * vec2<f32>(textureDimensions(t_post_depth));
    let noise = fract(
        52.9829189
            * fract(
                dot(
                    pixel,
                    vec2<f32>(0.06711056, 0.00583715),
                ),
            ),
    );
    let angle = noise * 6.2831853;
    let helper = select(
        vec3<f32>(1.0, 0.0, 0.0),
        vec3<f32>(0.0, 1.0, 0.0),
        abs(normal.x) > 0.9,
    );
    let tangent = normalize(cross(helper, normal));
    let bitangent = cross(normal, tangent);
    let rotated_tangent = tangent * cos(angle) + bitangent * sin(angle);
    let rotated_bitangent = cross(normal, rotated_tangent);

    let kernel = array<vec3<f32>, 12>(
        vec3<f32>(0.098, 0.082, 0.020),
        vec3<f32>(-0.151, 0.006, 0.035),
        vec3<f32>(0.126, -0.125, 0.054),
        vec3<f32>(-0.009, 0.203, 0.078),
        vec3<f32>(-0.146, -0.175, 0.108),
        vec3<f32>(0.248, 0.033, 0.143),
        vec3<f32>(-0.221, 0.154, 0.184),
        vec3<f32>(0.062, -0.276, 0.231),
        vec3<f32>(0.143, 0.250, 0.283),
        vec3<f32>(-0.271, -0.086, 0.342),
        vec3<f32>(0.241, -0.112, 0.407),
        vec3<f32>(-0.086, 0.207, 0.479),
    );
    let radius = post_fx.arguments.z;
    let center_w = (camera.view_proj * vec4<f32>(world, 1.0)).w;
    let bias = max(0.015, center_w * 0.0025);
    var occlusion = 0.0;
    for (var index = 0; index < 12; index = index + 1) {
        let sample_view = view
            + (rotated_tangent * kernel[index].x
                + rotated_bitangent * kernel[index].y
                + normal * kernel[index].z) * radius;
        let sample_world = camera_position + sample_view;
        let projected = camera.view_proj * vec4<f32>(sample_world, 1.0);
        if projected.w <= 0.001 {
            continue;
        }
        let sample_uv = vec2<f32>(
            projected.x / projected.w * 0.5 + 0.5,
            0.5 - projected.y / projected.w * 0.5,
        );
        if any(sample_uv < vec2<f32>(0.0)) || any(sample_uv > vec2<f32>(1.0)) {
            continue;
        }
        let sample_depth = post_depth_at(sample_uv);
        if sample_depth >= 0.99999 {
            continue;
        }
        let actual_world = post_world_from_depth(sample_uv, sample_depth);
        let actual_w = (camera.view_proj * vec4<f32>(actual_world, 1.0)).w;
        let range_check = smoothstep(
            0.0,
            1.0,
            radius / max(abs(center_w - actual_w), 0.0001),
        );
        let blocked = select(0.0, 1.0, actual_w + bias < projected.w);
        occlusion += blocked * range_check;
    }
    let ao = clamp(1.0 - (occlusion / 12.0) * post_fx.arguments.w, 0.0, 1.0);
    return vec4<f32>(ao, ao, ao, 1.0);
}

@fragment
fn fs_ssao_blur(input: PostProcessOut) -> @location(0) vec4<f32> {
    if post_fx.flags.y == 0u {
        return vec4<f32>(1.0);
    }
    let dimensions = vec2<i32>(textureDimensions(t_post_ssao));
    let center_pixel = vec2<i32>(
        i32(input.uv.x * f32(dimensions.x)),
        i32(input.uv.y * f32(dimensions.y)),
    );
    let center_raw_depth = post_depth_at(input.uv);
    let center_is_sky = center_raw_depth >= 0.99999;
    let center_world = post_world_from_depth(input.uv, center_raw_depth);
    let center_distance = length(center_world - camera.view_pos.xyz);
    let depth_scale = max(center_distance * 0.02, 0.01);
    var total = 0.0;
    var weight_sum = 0.0;
    for (var y = -2; y <= 2; y = y + 1) {
        for (var x = -2; x <= 2; x = x + 1) {
            let coordinate = clamp(
                center_pixel + vec2<i32>(x, y),
                vec2<i32>(0),
                dimensions - vec2<i32>(1),
            );
            let sample_uv = (vec2<f32>(f32(coordinate.x), f32(coordinate.y)) + vec2<f32>(0.5))
                / vec2<f32>(f32(dimensions.x), f32(dimensions.y));
            let sample_raw_depth = post_depth_at(sample_uv);
            let sample_is_sky = sample_raw_depth >= 0.99999;
            var weight = 1.0;
            if center_is_sky && sample_is_sky {
                weight = 1.0;
            } else if center_is_sky || sample_is_sky {
                weight = 0.0;
            } else {
                let sample_world = post_world_from_depth(sample_uv, sample_raw_depth);
                let world_difference = length(sample_world - center_world);
                weight = exp(
                    -(world_difference * world_difference) / (depth_scale * depth_scale),
                );
            }
            total += textureLoad(t_post_ssao, coordinate, 0).r * weight;
            weight_sum += weight;
        }
    }
    let ao = total / max(weight_sum, 0.0001);
    return vec4<f32>(ao, ao, ao, 1.0);
}

@fragment
fn fs_auto_exposure(_input: PostProcessOut) -> @location(0) vec4<f32> {
    if post_fx.flags.z == 0u {
        return vec4<f32>(1.0);
    }
    let previous = textureLoad(t_post_exposure, vec2<i32>(0, 0), 0).x;
    var log_luminance = 0.0;
    for (var y = 0; y < 8; y = y + 1) {
        for (var x = 0; x < 8; x = x + 1) {
            let uv = (vec2<f32>(f32(x) + 0.5, f32(y) + 0.5)) / 8.0;
            let color = sanitize_hdr_color(
                textureSampleLevel(t_post_scene, s_post_fx, uv, 0.0).rgb,
            );
            let luminance = dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
            log_luminance += log2(max(luminance, 0.0001));
        }
    }
    let average_luminance = exp2(log_luminance / 64.0);
    let target_exposure = clamp(
        post_fx.exposure.x / max(average_luminance, 0.0001),
        post_fx.exposure.z,
        post_fx.exposure.w,
    );
    var adapted = target_exposure;
    if previous > 0.0001 {
        let blend = 1.0 - exp(-post_fx.timing.x * post_fx.exposure.y);
        adapted = exp2(
            mix(log2(previous), log2(target_exposure), blend),
        );
    }
    return vec4<f32>(adapted, 0.0, 0.0, 1.0);
}
