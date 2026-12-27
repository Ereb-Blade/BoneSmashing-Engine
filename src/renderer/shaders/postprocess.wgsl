// Part of the shared shader module; depends on declarations in common.wgsl.
fn tonemap_aces(color: vec3<f32>) -> vec3<f32> {
    let safe_color = sanitize_hdr_color(color);
    let a = 2.51;
    let b = 0.03;
    let c = 2.43;
    let d = 0.59;
    let e = 0.14;
    return clamp(
        (safe_color * (a * safe_color + b)) / (safe_color * (c * safe_color + d) + e),
        vec3<f32>(0.0),
        vec3<f32>(1.0),
    );
}

struct PostProcessOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@group(3) @binding(0) var t_postprocess: texture_2d<f32>;
@group(3) @binding(1) var s_postprocess: sampler;
@group(3) @binding(2) var t_temporal_history: texture_2d<f32>;
@group(3) @binding(3) var s_temporal_history: sampler;

@vertex
fn vs_postprocess(@builtin(vertex_index) vertex_index: u32) -> PostProcessOut {
    let positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    let position = positions[vertex_index];
    var output: PostProcessOut;
    output.clip_position = vec4<f32>(position, 0.0, 1.0);
    output.uv = position * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5);
    return output;
}

@fragment
fn fs_postprocess(input: PostProcessOut) -> @location(0) vec4<f32> {
    let current = sanitize_hdr_color(textureSample(t_postprocess, s_postprocess, input.uv).rgb);
    let debug_view = u32(light.fill_color.a + 0.5);
    if debug_view >= 1u && debug_view <= 3u {
        return vec4<f32>(clamp(current, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
    }

    // Temporal history contains raw scene HDR, so resolve it before applying
    // spatial post effects. Mixing raw history into AO/bloom would soften and
    // even brighten occluded pixels from neighbouring pixels.
    var hdr = current;
    var history_available = camera.view_pos.w > 0.5;
    var history_uv = input.uv;
    if history_available {
        let depth = post_depth_at(input.uv);
        if depth >= 0.99999 {
            history_available = false;
        } else {
            let world = post_world_from_depth(input.uv, depth);
            let previous_clip = camera.previous_view_proj * vec4<f32>(world, 1.0);
            if previous_clip.w <= 0.001 {
                history_available = false;
            } else {
                let previous_uv = vec2<f32>(
                    previous_clip.x / previous_clip.w * 0.5 + 0.5,
                    0.5 - previous_clip.y / previous_clip.w * 0.5,
                );
                if any(previous_uv < vec2<f32>(0.0)) || any(previous_uv > vec2<f32>(1.0)) {
                    history_available = false;
                } else {
                    history_uv = previous_uv;
                }
            }
        }
    }
    if history_available {
        let history = sanitize_hdr_color(
            textureSampleLevel(t_temporal_history, s_temporal_history, history_uv, 0.0).rgb,
        );
        let texel = 1.0 / vec2<f32>(textureDimensions(t_postprocess));
        let left = sanitize_hdr_color(
            textureSample(t_postprocess, s_postprocess, input.uv - vec2<f32>(texel.x, 0.0)).rgb,
        );
        let right = sanitize_hdr_color(
            textureSample(t_postprocess, s_postprocess, input.uv + vec2<f32>(texel.x, 0.0)).rgb,
        );
        let top = sanitize_hdr_color(
            textureSample(t_postprocess, s_postprocess, input.uv - vec2<f32>(0.0, texel.y)).rgb,
        );
        let bottom = sanitize_hdr_color(
            textureSample(t_postprocess, s_postprocess, input.uv + vec2<f32>(0.0, texel.y)).rgb,
        );
        let neighborhood_min = min(min(min(current, left), min(right, top)), bottom);
        let neighborhood_max = max(max(max(current, left), max(right, top)), bottom);
        let clamped_history = clamp(history, neighborhood_min, neighborhood_max);
        hdr = mix(current, clamped_history, 0.35);
    }

    if post_fx.flags.y != 0u {
        hdr *= textureSample(t_post_ssao, s_post_fx, input.uv).r;
    }
    if post_fx.flags.x != 0u {
        hdr += textureSample(t_post_bloom, s_post_fx, input.uv).rgb
            * post_fx.arguments.y;
    }
    let auto_exposure = select(
        1.0,
        textureLoad(t_post_exposure, vec2<i32>(0, 0), 0).x,
        post_fx.flags.z != 0u,
    );
    let exposure = auto_exposure * exp2(light.render_options.a);
    return vec4<f32>(tonemap_aces(sanitize_hdr_color(hdr * exposure)), 1.0);
}
