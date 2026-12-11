// Part of the shared shader module; depends on declarations in common.wgsl.
@fragment
fn fs_main(
    v: VsOut,
    @builtin(front_facing) front_facing: bool,
) -> @location(0) vec4<f32> {
    var tex_color = vec4<f32>(1.0);
    if (material.texture_flags & MATERIAL_TEXTURE_BASE_COLOR) != 0u {
        let base_uv = transform_uv(get_uv(
            material.base_color_tex_coord,
            v.tex_coords,
            v.tex_coords_1,
            v.tex_coords_2,
            v.tex_coords_3,
        ), material.base_color_uv_transform);
        tex_color = textureSample(t_diffuse, s_diffuse, base_uv);
    }
    let surface_color = tex_color * vec4<f32>(v.color, 1.0) * material.base_color;
    var metallic_roughness = vec4<f32>(1.0);
    if (material.texture_flags & MATERIAL_TEXTURE_METALLIC_ROUGHNESS) != 0u {
        let metallic_roughness_uv = transform_uv(get_uv(
            material.metallic_roughness_tex_coord,
            v.tex_coords,
            v.tex_coords_1,
            v.tex_coords_2,
            v.tex_coords_3,
        ), material.metallic_roughness_uv_transform);
        metallic_roughness = textureSample(
            t_metallic_roughness,
            s_metallic_roughness,
            metallic_roughness_uv,
        );
    }
    if material.alpha_mode == 1u && surface_color.a < material.alpha_cutoff {
        discard;
    }
    if !front_facing && material.double_sided == 0u {
        discard;
    }

    var normal = safe_normalize(v.world_normal, vec3<f32>(0.0, 1.0, 0.0));
    if !front_facing {
        normal = -normal;
    }
    let shadow_offset_normal = normal;
    let geometric_normal = get_face_normal(v.world_pos, normal);
    if material.normal_scale != 0.0 {
        let normal_uv = transform_uv(get_uv(
            material.normal_tex_coord,
            v.tex_coords,
            v.tex_coords_1,
            v.tex_coords_2,
            v.tex_coords_3,
        ), material.normal_uv_transform);
        normal = apply_normal_map(
            normal,
            v.world_tangent,
            textureSample(t_normal, s_diffuse, normal_uv).xyz * 2.0 - vec3<f32>(1.0),
            material.normal_scale,
            material.normal_uv_transform,
        );
    }
    var clearcoat_factor = 0.0;
    if material.clearcoat_factor > 0.0 {
        let clearcoat_uv = transform_uv(get_uv(
            material.clearcoat_tex_coord,
            v.tex_coords,
            v.tex_coords_1,
            v.tex_coords_2,
            v.tex_coords_3,
        ), material.clearcoat_uv_transform);
        clearcoat_factor = clamp(
            material.clearcoat_factor * textureSample(t_clearcoat, s_diffuse, clearcoat_uv).r,
            0.0,
            1.0,
        );
    }
    var clearcoat_normal = normal;
    var clearcoat_roughness = 1.0;
    if clearcoat_factor > 0.0 {
        if material.clearcoat_normal_scale != 0.0 {
            let clearcoat_normal_uv = transform_uv(get_uv(
                material.clearcoat_normal_tex_coord,
                v.tex_coords,
                v.tex_coords_1,
                v.tex_coords_2,
                v.tex_coords_3,
            ), material.clearcoat_normal_uv_transform);
            clearcoat_normal = apply_normal_map(
                normal,
                v.world_tangent,
                textureSample(t_clearcoat_normal, s_diffuse, clearcoat_normal_uv).xyz
                    * 2.0 - vec3<f32>(1.0),
                material.clearcoat_normal_scale,
                material.clearcoat_normal_uv_transform,
            );
        }
        let clearcoat_roughness_uv = transform_uv(get_uv(
            material.clearcoat_roughness_tex_coord,
            v.tex_coords,
            v.tex_coords_1,
            v.tex_coords_2,
            v.tex_coords_3,
        ), material.clearcoat_roughness_uv_transform);
        clearcoat_roughness = clamp(
            material.clearcoat_roughness_factor
                * textureSample(t_clearcoat_roughness, s_diffuse, clearcoat_roughness_uv).g,
            0.045,
            1.0,
        );
    }
    let debug_view = u32(light.fill_color.a + 0.5);
    if debug_view == 1u {
        return vec4<f32>(sanitize_hdr_color(normal * 0.5 + 0.5), surface_color.a);
    }
    if debug_view == 2u {
        return vec4<f32>(sanitize_hdr_color(surface_color.rgb), surface_color.a);
    }
    let view_dir = safe_normalize(camera.view_pos.xyz - v.world_pos, normal);
    let metallic = clamp(material.metallic * metallic_roughness.b, 0.0, 1.0);
    var roughness = clamp(material.roughness * metallic_roughness.g, 0.045, 1.0);
    var specular_glossiness = vec4<f32>(1.0);
    if (material.texture_flags & MATERIAL_TEXTURE_SPECULAR_COLOR) != 0u {
        let specular_color_uv = transform_uv(get_uv(
            material.specular_color_tex_coord,
            v.tex_coords,
            v.tex_coords_1,
            v.tex_coords_2,
            v.tex_coords_3,
        ), material.specular_color_uv_transform);
        specular_glossiness = textureSample(t_specular_color, s_diffuse, specular_color_uv);
    }
    var specular_texture = vec4<f32>(1.0);
    if material.pbr_workflow == 0u
        && (material.texture_flags & MATERIAL_TEXTURE_SPECULAR) != 0u
    {
        let specular_uv = transform_uv(get_uv(
            material.specular_tex_coord,
            v.tex_coords,
            v.tex_coords_1,
            v.tex_coords_2,
            v.tex_coords_3,
        ), material.specular_uv_transform);
        specular_texture = textureSample(t_specular, s_diffuse, specular_uv);
    }
    if material.pbr_workflow == 1u {
        roughness = clamp(
            1.0 - (1.0 - material.roughness) * specular_glossiness.a,
            0.045,
            1.0,
        );
    }
    if debug_view == 3u {
        return vec4<f32>(
            sanitize_hdr_color(vec3<f32>(roughness, metallic, 0.0)),
            surface_color.a,
        );
    }
    if material.unlit > 0.5 {
        return vec4<f32>(sanitize_hdr_color(surface_color.rgb), surface_color.a);
    }
    let ior_ratio = (material.ior - 1.0) / (material.ior + 1.0);
    let ior_f0 = ior_ratio * ior_ratio;
    var dielectric_f0 = vec3<f32>(ior_f0);
    var dielectric_specular_weight = clamp(
        material.specular_color_factor
            * specular_glossiness.rgb
            * (material.specular_factor * specular_texture.a),
        vec3<f32>(0.0),
        vec3<f32>(1.0),
    );
    if material.pbr_workflow == 1u {
        dielectric_f0 = material.specular_color_factor * specular_glossiness.rgb;
        dielectric_specular_weight = vec3<f32>(1.0);
    }
    let f0 = mix(dielectric_f0, surface_color.rgb, metallic);
    let specular_weight = mix(dielectric_specular_weight, vec3<f32>(1.0), metallic);

    let key_dir = safe_normalize(-light.direction_intensity.xyz, normal);
    let fill_dir = safe_normalize(-light.fill_direction_intensity.xyz, normal);
    let key_radiance = light.color.rgb * light.direction_intensity.w;
    let fill_radiance = light.fill_color.rgb * light.fill_direction_intensity.w;

    var key_visibility = 1.0;
    if light.color.a > 0.5 {
        key_visibility = shadow_visibility(
            v.world_pos,
            shadow_offset_normal,
            geometric_normal,
            key_dir,
        );
    }
    var radiance = evaluate_direct_light(
        normal,
        view_dir,
        key_dir,
        key_radiance,
        surface_color.rgb,
        metallic,
        roughness,
        f0,
        specular_weight,
    ) * key_visibility;
    radiance += evaluate_direct_light(
        normal,
        view_dir,
        fill_dir,
        fill_radiance,
        surface_color.rgb,
        metallic,
        roughness,
        f0,
        specular_weight,
    );
    radiance += evaluate_local_lights(
        v.world_pos,
        normal,
        shadow_offset_normal,
        geometric_normal,
        view_dir,
        surface_color.rgb,
        metallic,
        roughness,
        f0,
        specular_weight,
    );
    var clearcoat_fresnel = vec3<f32>(0.0);
    var direct_clearcoat = vec3<f32>(0.0);
    if clearcoat_factor > 0.0 {
        clearcoat_fresnel = fresnel_schlick(
            max(dot(clearcoat_normal, view_dir), 0.0),
            vec3<f32>(0.04),
        ) * clearcoat_factor;
        direct_clearcoat = clearcoat_factor * (
            evaluate_direct_light(
                clearcoat_normal,
                view_dir,
                key_dir,
                key_radiance,
                vec3<f32>(0.0),
                1.0,
                clearcoat_roughness,
                vec3<f32>(0.04),
                vec3<f32>(1.0),
            ) * key_visibility
            + evaluate_direct_light(
                clearcoat_normal,
                view_dir,
                fill_dir,
                fill_radiance,
                vec3<f32>(0.0),
                1.0,
                clearcoat_roughness,
                vec3<f32>(0.04),
                vec3<f32>(1.0),
            )
        );
        direct_clearcoat += clearcoat_factor * evaluate_local_lights(
            v.world_pos,
            clearcoat_normal,
            shadow_offset_normal,
            geometric_normal,
            view_dir,
            vec3<f32>(0.0),
            1.0,
            clearcoat_roughness,
            vec3<f32>(0.04),
            vec3<f32>(1.0),
        );
    }

    let n_dot_v = clamp(dot(normal, view_dir), 0.0, 1.0);
    let fresnel_roughness = (
        f0 + (max(vec3<f32>(1.0 - roughness), f0) - f0)
            * pow5(1.0 - n_dot_v)
    ) * specular_weight;
    let diffuse_weight = (vec3<f32>(1.0) - fresnel_roughness) * (1.0 - metallic);
    let env_intensity = light.ambient_top.a;
    var ambient_occlusion = 1.0;
    if material.occlusion_strength != 0.0
        && (material.texture_flags & MATERIAL_TEXTURE_OCCLUSION) != 0u
    {
        let occlusion_uv = transform_uv(get_uv(
            material.occlusion_tex_coord,
            v.tex_coords,
            v.tex_coords_1,
            v.tex_coords_2,
            v.tex_coords_3,
        ), material.occlusion_uv_transform);
        ambient_occlusion = mix(
            1.0,
            textureSample(t_occlusion, s_diffuse, occlusion_uv).r,
            material.occlusion_strength,
        );
    }
    let diffuse_ambient = diffuse_weight * surface_color.rgb
        * diffuse_irradiance(normal) * env_intensity
        * ambient_occlusion;
    let reflection_dir = reflect(-view_dir, normal);
    let environment = sample_prefiltered_environment(reflection_dir, roughness);
    let brdf = textureSampleLevel(t_brdf_lut, s_environment, vec2<f32>(n_dot_v, roughness), 0.0).rg;
    let single_scatter = (f0 * brdf.x + vec3<f32>(brdf.y)) * specular_weight;
    let single_scatter_energy = vec3<f32>(brdf.x + brdf.y) * specular_weight;
    let average_fresnel =
        (f0 + (vec3<f32>(1.0) - f0) * 0.047619) * specular_weight;
    let multiple_scatter = single_scatter
        * average_fresnel
        * (vec3<f32>(1.0) - single_scatter_energy)
        / max(
            vec3<f32>(1.0)
                - average_fresnel * (vec3<f32>(1.0) - single_scatter_energy),
            vec3<f32>(1e-4),
        );
    let specular_ambient =
        environment * (single_scatter + multiple_scatter) * env_intensity
            * clamp(
                pow(max(n_dot_v + ambient_occlusion, 1e-5), exp2(-16.0 * roughness - 1.0))
                    - 1.0 + ambient_occlusion,
                0.0,
                1.0,
            );
    var clearcoat_environment = vec3<f32>(0.0);
    if clearcoat_factor > 0.0 {
        let clearcoat_n_dot_v = max(dot(clearcoat_normal, view_dir), 0.0);
        let clearcoat_brdf = textureSampleLevel(
            t_brdf_lut,
            s_environment,
            vec2<f32>(clearcoat_n_dot_v, clearcoat_roughness),
            0.0,
        ).rg;
        clearcoat_environment = sample_prefiltered_environment(
            reflect(-view_dir, clearcoat_normal),
            clearcoat_roughness,
        ) * (vec3<f32>(0.04) * clearcoat_brdf.x + vec3<f32>(clearcoat_brdf.y))
            * clearcoat_factor * env_intensity;
    }
    if debug_view == 4u {
        return vec4<f32>(sanitize_hdr_color(diffuse_ambient), surface_color.a);
    }
    if debug_view == 5u {
        return vec4<f32>(sanitize_hdr_color(specular_ambient), surface_color.a);
    }

    var emissive = vec3<f32>(0.0);
    if material.emissive_strength != 0.0
        && any(material.emissive_factor != vec3<f32>(0.0))
    {
        let emissive_uv = transform_uv(get_uv(
            material.emissive_tex_coord,
            v.tex_coords,
            v.tex_coords_1,
            v.tex_coords_2,
            v.tex_coords_3,
        ), material.emissive_uv_transform);
        emissive = material.emissive_factor * material.emissive_strength
            * textureSample(t_emissive, s_diffuse, emissive_uv).rgb;
    }
    let color = (radiance + diffuse_ambient + specular_ambient)
        * (vec3<f32>(1.0) - clearcoat_fresnel)
        + direct_clearcoat
        + clearcoat_environment
        + emissive;
    return vec4<f32>(sanitize_hdr_color(color), surface_color.a);
}
