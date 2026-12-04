// Part of the shared shader module; depends on declarations in common.wgsl.
struct OutlineOut {
    @builtin(position) clip: vec4<f32>,
};

@vertex
fn vs_outline(
    v: VsIn,
    instance: InstanceInput,
    @builtin(vertex_index) vertex_index: u32,
    @builtin(instance_index) instance_index: u32,
) -> OutlineOut {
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
    var local_position = skin * vec4<f32>(morphed.position, 1.0);
    var local_normal = morphed.normal;
    if instance.skin_info.y > 0u {
        local_normal = transform_skin_normal(skin, local_normal);
    }

    let world_normal = safe_normalize(normal_matrix * local_normal, vec3<f32>(0.0, 1.0, 0.0));
    let world_position = (model * local_position).xyz;
    var clip = camera.view_proj * vec4<f32>(world_position, 1.0);
    let clip_normal = camera.view_proj * vec4<f32>(world_normal, 0.0);
    let screen_direction = safe_normalize(
        vec3<f32>(clip_normal.xy, 0.0),
        vec3<f32>(1.0, 0.0, 0.0),
    ).xy;
    clip.x += screen_direction.x * 0.003 * clip.w;
    clip.y += screen_direction.y * 0.003 * clip.w;
    return OutlineOut(clip);
}

@vertex
fn vs_outline_edge(
    v: VsIn,
    instance: InstanceInput,
    @builtin(vertex_index) vertex_index: u32,
    @builtin(instance_index) instance_index: u32,
) -> OutlineOut {
    let model = mat4x4<f32>(
        instance.model_matrix_0,
        instance.model_matrix_1,
        instance.model_matrix_2,
        instance.model_matrix_3,
    );
    let world_position = (
        model * get_local_position(v, instance, vertex_index, instance_index)
    ).xyz;
    return OutlineOut(camera.view_proj * vec4<f32>(world_position, 1.0));
}

@fragment
fn fs_outline() -> @location(0) vec4<f32> {
    return vec4<f32>(1.0, 0.62, 0.3, 0.68);
}

