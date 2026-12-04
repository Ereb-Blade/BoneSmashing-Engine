// Part of the shared shader module; depends on declarations in common.wgsl.
struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec3<f32>,
    @location(3) uv_01: vec4<f32>,
    @location(14) tangent: vec4<f32>,
    @location(4) joints: vec4<u32>,
    @location(5) weights: vec4<f32>,
    @location(15) uv_23: vec4<f32>,
};

struct InstanceInput {
    @location(6) model_matrix_0: vec4<f32>,
    @location(7) model_matrix_1: vec4<f32>,
    @location(8) model_matrix_2: vec4<f32>,
    @location(9) model_matrix_3: vec4<f32>,
    @location(10) normal_matrix_0: vec4<f32>,
    @location(11) normal_matrix_1: vec4<f32>,
    @location(12) normal_matrix_2: vec4<f32>,
    @location(13) skin_info: vec2<u32>,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec3<f32>,
    @location(1) tex_coords: vec2<f32>,
    @location(2) world_normal: vec3<f32>,
    @location(3) world_pos: vec3<f32>,
    @location(4) world_tangent: vec4<f32>,
    @location(5) tex_coords_1: vec2<f32>,
    @location(6) tex_coords_2: vec2<f32>,
    @location(7) tex_coords_3: vec2<f32>,
};

fn get_uv(uv_set: u32, uv0: vec2<f32>, uv1: vec2<f32>, uv2: vec2<f32>, uv3: vec2<f32>) -> vec2<f32> {
    switch uv_set {
        case 1u: { return uv1; }
        case 2u: { return uv2; }
        case 3u: { return uv3; }
        default: { return uv0; }
    }
}

@vertex
fn vs_main(
    v: VsIn,
    instance: InstanceInput,
    @builtin(vertex_index) vertex_index: u32,
    @builtin(instance_index) instance_index: u32,
) -> VsOut {
    let model = mat4x4<f32>(
        instance.model_matrix_0,
        instance.model_matrix_1,
        instance.model_matrix_2,
        instance.model_matrix_3,
    );

    let normal_matrix = mat3x3<f32>(
        instance.normal_matrix_0.xyz,
        instance.normal_matrix_1.xyz,
        instance.normal_matrix_2.xyz,
    );

    let morphed = apply_morph_targets(v, vertex_index, instance_index);
    let skin = get_skin_matrix(v, instance);
    let local_position = skin * vec4<f32>(morphed.position, 1.0);
    var local_normal = morphed.normal;
    var local_tangent = morphed.tangent.xyz;
    var skin_handedness = 1.0;
    if instance.skin_info.y > 0u {
        skin_handedness = select(
            1.0,
            -1.0,
            dot(skin[0].xyz, cross(skin[1].xyz, skin[2].xyz)) < 0.0,
        );
        local_normal = transform_skin_normal(skin, local_normal);
        local_tangent = mat3x3<f32>(skin[0].xyz, skin[1].xyz, skin[2].xyz) * local_tangent;
    }

    let world_pos = (model * local_position).xyz;
    let world_normal =
        safe_normalize(normal_matrix * local_normal, vec3<f32>(0.0, 1.0, 0.0));
    let world_tangent_raw =
        mat3x3<f32>(model[0].xyz, model[1].xyz, model[2].xyz) * local_tangent;
    let world_tangent = orthogonalize_tangent(world_normal, world_tangent_raw);
    let model_handedness = select(
        1.0,
        -1.0,
        dot(model[0].xyz, cross(model[1].xyz, model[2].xyz)) < 0.0,
    );

    var out: VsOut;
    out.clip = camera.view_proj * vec4<f32>(world_pos, 1.0);
    out.color = v.color;
    out.tex_coords = v.uv_01.xy;
    out.tex_coords_1 = v.uv_01.zw;
    out.tex_coords_2 = v.uv_23.xy;
    out.tex_coords_3 = v.uv_23.zw;
    out.world_normal = world_normal;
    out.world_pos = world_pos;
    out.world_tangent = vec4<f32>(
        world_tangent,
        v.tangent.w * model_handedness * skin_handedness,
    );
    return out;
}

