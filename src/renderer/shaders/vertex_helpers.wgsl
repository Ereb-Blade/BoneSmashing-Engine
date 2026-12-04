// Part of the shared shader module; depends on declarations in common.wgsl.
struct MorphedVertex {
    position: vec3<f32>,
    normal: vec3<f32>,
    tangent: vec4<f32>,
};

fn orthogonalize_tangent(normal: vec3<f32>, tangent: vec3<f32>) -> vec3<f32> {
    let fallback_axis = select(
        vec3<f32>(0.0, 0.0, 1.0),
        vec3<f32>(0.0, 1.0, 0.0),
        abs(normal.z) > 0.999,
    );
    let fallback_tangent = safe_normalize(
        cross(normal, fallback_axis),
        vec3<f32>(1.0, 0.0, 0.0),
    );
    return safe_normalize(
        tangent - normal * dot(normal, tangent),
        fallback_tangent,
    );
}

fn apply_morph_targets(
    v: VsIn,
    vertex_index: u32,
    instance_index: u32,
) -> MorphedVertex {
    var position = v.pos;
    var normal = v.normal;
    var tangent = v.tangent.xyz;
    let morph_info = instance_data.values[instance_index].morph_info;
    for (var target_index = 0u; target_index < morph_info.y; target_index += 1u) {
        let weight = morph_weights.values[morph_info.z + target_index];
        if weight == 0.0 {
            continue;
        }
        let delta_index = morph_info.x + target_index * morph_info.w + vertex_index;
        let delta = morph_deltas.values[delta_index];
        position += delta.position.xyz * weight;
        normal += delta.normal.xyz * weight;
        tangent += delta.tangent.xyz * weight;
    }

    normal = safe_normalize(normal, vec3<f32>(0.0, 1.0, 0.0));
    tangent = orthogonalize_tangent(normal, tangent);
    return MorphedVertex(position, normal, vec4<f32>(tangent, v.tangent.w));
}

fn get_skin_matrix(v: VsIn, instance: InstanceInput) -> mat4x4<f32> {
    if instance.skin_info.y == 0u {
        return mat4x4<f32>(
            vec4<f32>(1.0, 0.0, 0.0, 0.0),
            vec4<f32>(0.0, 1.0, 0.0, 0.0),
            vec4<f32>(0.0, 0.0, 1.0, 0.0),
            vec4<f32>(0.0, 0.0, 0.0, 1.0),
        );
    }

    var skin = mat4x4<f32>(
        vec4<f32>(0.0),
        vec4<f32>(0.0),
        vec4<f32>(0.0),
        vec4<f32>(0.0),
    );
    for (var index = 0u; index < 4u; index += 1u) {
        let weight = v.weights[index];
        if weight > 0.0 {
            let joint_index = instance.skin_info.x + v.joints[index];
            skin += skin_matrices.matrices[joint_index] * weight;
        }
    }
    return skin;
}

fn get_local_position(
    v: VsIn,
    instance: InstanceInput,
    vertex_index: u32,
    instance_index: u32,
) -> vec4<f32> {
    let morphed = apply_morph_targets(v, vertex_index, instance_index);
    return get_skin_matrix(v, instance) * vec4<f32>(morphed.position, 1.0);
}

fn get_face_normal(world_pos: vec3<f32>, shading_normal: vec3<f32>) -> vec3<f32> {
    var face_normal = safe_normalize(cross(dpdx(world_pos), dpdy(world_pos)), shading_normal);
    if dot(face_normal, shading_normal) < 0.0 {
        face_normal = -face_normal;
    }
    return face_normal;
}

