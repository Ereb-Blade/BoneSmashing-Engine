// Part of the shared shader module; depends on declarations in common.wgsl.
struct SkyboxOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) direction: vec3<f32>,
};

@vertex
fn vs_skybox(@builtin(vertex_index) vertex_index: u32) -> SkyboxOut {
    let positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    let position = positions[vertex_index];
    let far_world = camera.inverse_view_proj * vec4<f32>(position, 1.0, 1.0);
    var output: SkyboxOut;
    output.clip_position = vec4<f32>(position, 1.0, 1.0);
    output.direction = far_world.xyz / far_world.w - camera.view_pos.xyz;
    return output;
}

@fragment
fn fs_skybox(input: SkyboxOut) -> @location(0) vec4<f32> {
    let environment = sample_environment(input.direction, 0.0);
    return vec4<f32>(sanitize_hdr_color(environment), 1.0);
}

