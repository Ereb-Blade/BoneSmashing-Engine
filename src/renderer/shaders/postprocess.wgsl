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
    let hdr = sanitize_hdr_color(textureSample(t_postprocess, s_postprocess, input.uv).rgb);
    let debug_view = u32(light.fill_color.a + 0.5);
    if debug_view >= 1u && debug_view <= 3u {
        return vec4<f32>(clamp(hdr, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
    }
    return vec4<f32>(tonemap_aces(sanitize_hdr_color(hdr * exp2(light.render_options.a))), 1.0);
}

