// Part of the shared shader module; depends on declarations in common.wgsl.
struct ShadowOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv_01: vec4<f32>,
    @location(1) uv_23: vec4<f32>,
};

@vertex
fn vs_shadow(
    v: VsIn,
    instance: InstanceInput,
    @builtin(vertex_index) vertex_index: u32,
    @builtin(instance_index) instance_index: u32,
) -> ShadowOut {
    let model = mat4x4<f32>(
        instance.model_matrix_0,
        instance.model_matrix_1,
        instance.model_matrix_2,
        instance.model_matrix_3,
    );
    let world_pos = model * get_local_position(v, instance, vertex_index, instance_index);
    var out: ShadowOut;
    out.clip = shadow_matrix * world_pos;
    out.uv_01 = v.uv_01;
    out.uv_23 = v.uv_23;
    return out;
}

@fragment
fn fs_shadow(v: ShadowOut) {
    let uv = transform_uv(get_uv(
        material.base_color_tex_coord,
        v.uv_01.xy,
        v.uv_01.zw,
        v.uv_23.xy,
        v.uv_23.zw,
    ), material.base_color_uv_transform);
    let alpha = textureSample(t_diffuse, s_diffuse, uv).a * material.base_color.a;
    if material.alpha_mode != 0u && alpha < material.alpha_cutoff {
        discard;
    }
}

