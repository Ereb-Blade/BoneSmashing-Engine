// Part of the shared shader module; depends on declarations in common.wgsl.
@fragment
fn fs_glass(
    v: VsOut,
    @builtin(front_facing) front_facing: bool,
) -> @location(0) vec4<f32> {
    let base_uv = transform_uv(get_uv(
        material.base_color_tex_coord,
        v.tex_coords,
        v.tex_coords_1,
        v.tex_coords_2,
        v.tex_coords_3,
    ), material.base_color_uv_transform);
    let metallic_roughness_uv = transform_uv(get_uv(
        material.metallic_roughness_tex_coord,
        v.tex_coords,
        v.tex_coords_1,
        v.tex_coords_2,
        v.tex_coords_3,
    ), material.metallic_roughness_uv_transform);
    let normal_uv = transform_uv(get_uv(
        material.normal_tex_coord,
        v.tex_coords,
        v.tex_coords_1,
        v.tex_coords_2,
        v.tex_coords_3,
    ), material.normal_uv_transform);
    let transmission_uv = transform_uv(get_uv(
        material.transmission_tex_coord,
        v.tex_coords,
        v.tex_coords_1,
        v.tex_coords_2,
        v.tex_coords_3,
    ), material.transmission_uv_transform);
    let specular_uv = transform_uv(get_uv(
        material.specular_tex_coord,
        v.tex_coords,
        v.tex_coords_1,
        v.tex_coords_2,
        v.tex_coords_3,
    ), material.specular_uv_transform);
    let specular_color_uv = transform_uv(get_uv(
        material.specular_color_tex_coord,
        v.tex_coords,
        v.tex_coords_1,
        v.tex_coords_2,
        v.tex_coords_3,
    ), material.specular_color_uv_transform);
    let clearcoat_uv = transform_uv(get_uv(
        material.clearcoat_tex_coord,
        v.tex_coords,
        v.tex_coords_1,
        v.tex_coords_2,
        v.tex_coords_3,
    ), material.clearcoat_uv_transform);
    let clearcoat_roughness_uv = transform_uv(get_uv(
        material.clearcoat_roughness_tex_coord,
        v.tex_coords,
        v.tex_coords_1,
        v.tex_coords_2,
        v.tex_coords_3,
    ), material.clearcoat_roughness_uv_transform);
    let clearcoat_normal_uv = transform_uv(get_uv(
        material.clearcoat_normal_tex_coord,
        v.tex_coords,
        v.tex_coords_1,
        v.tex_coords_2,
        v.tex_coords_3,
    ), material.clearcoat_normal_uv_transform);
    let emissive_uv = transform_uv(get_uv(
        material.emissive_tex_coord,
        v.tex_coords,
        v.tex_coords_1,
        v.tex_coords_2,
        v.tex_coords_3,
    ), material.emissive_uv_transform);
    let thickness_uv = transform_uv(get_uv(
        material.thickness_tex_coord,
        v.tex_coords,
        v.tex_coords_1,
        v.tex_coords_2,
        v.tex_coords_3,
    ), material.thickness_uv_transform);
    let tex_color = textureSample(t_diffuse, s_diffuse, base_uv);
    let surface_color = tex_color * vec4<f32>(v.color, 1.0) * material.base_color;
    let metallic_roughness = textureSample(
        t_metallic_roughness,
        s_metallic_roughness,
        metallic_roughness_uv,
    );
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
            clearcoat_normal = apply_normal_map(
                normal,
                v.world_tangent,
                textureSample(t_clearcoat_normal, s_diffuse, clearcoat_normal_uv).xyz
                    * 2.0 - vec3<f32>(1.0),
                material.clearcoat_normal_scale,
                material.clearcoat_normal_uv_transform,
            );
        }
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
    let roughness = clamp(material.roughness * metallic_roughness.g, 0.045, 1.0);
    if debug_view == 3u {
        return vec4<f32>(
            sanitize_hdr_color(vec3<f32>(roughness, material.metallic, 0.0)),
            surface_color.a,
        );
    }
    let specular_texture = textureSample(t_specular, s_diffuse, specular_uv);
    let specular_color_texture = textureSample(t_specular_color, s_diffuse, specular_color_uv);
    let dielectric_ratio = (material.ior - 1.0) / (material.ior + 1.0);
    let dielectric_f0 = dielectric_ratio * dielectric_ratio;
    let f0 = vec3<f32>(dielectric_f0);
    let specular_weight = clamp(
        material.specular_color_factor
            * specular_color_texture.rgb
            * (material.specular_factor * specular_texture.a),
        vec3<f32>(0.0),
        vec3<f32>(1.0),
    );
    let glass_fresnel =
        fresnel_schlick(max(dot(normal, view_dir), 0.0), f0) * specular_weight;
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
    let direct_reflection = evaluate_direct_light(
        normal,
        view_dir,
        key_dir,
        key_radiance,
        vec3<f32>(0.0),
        0.0,
        roughness,
        f0,
        specular_weight,
    ) * key_visibility
        + evaluate_direct_light(
            normal,
            view_dir,
            fill_dir,
            fill_radiance,
            vec3<f32>(0.0),
            0.0,
            roughness,
            f0,
            specular_weight,
        )
        + evaluate_local_lights(
            v.world_pos,
            normal,
            shadow_offset_normal,
            geometric_normal,
            view_dir,
            vec3<f32>(0.0),
            0.0,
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
    let reflected_environment =
        sample_prefiltered_environment(reflect(-view_dir, normal), roughness) * light.ambient_top.a;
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
            * clearcoat_factor * light.ambient_top.a;
    }
    let refraction_ratio = select(material.ior, 1.0 / material.ior, front_facing);
    let refracted_direction = refract(-view_dir, normal, refraction_ratio);
    let projected_origin = camera.view_proj * vec4<f32>(v.world_pos, 1.0);
    let projected_refracted = camera.view_proj
        * vec4<f32>(v.world_pos + refracted_direction * 0.65, 1.0);
    let screen_size = vec2<f32>(textureDimensions(t_scene_color));
    let screen_uv = v.clip.xy / screen_size;
    var refraction_offset = vec2<f32>(0.0);
    if projected_origin.w > 1e-5 && projected_refracted.w > 1e-5 {
        refraction_offset = (
            projected_refracted.xy / projected_refracted.w
                - projected_origin.xy / projected_origin.w
        ) * vec2<f32>(0.5, -0.5);
    }
    let edge_distance = min(
        min(screen_uv.x, screen_uv.y),
        min(1.0 - screen_uv.x, 1.0 - screen_uv.y),
    );
    let edge_fade = smoothstep(0.0, 0.04, edge_distance);
    let max_refraction_offset = vec2<f32>(2.0) / screen_size;
    let limited_refraction_offset =
        clamp(refraction_offset, -max_refraction_offset, max_refraction_offset) * edge_fade;
    let refracted_uv = clamp(
        screen_uv + limited_refraction_offset,
        vec2<f32>(0.5) / screen_size,
        vec2<f32>(1.0) - vec2<f32>(0.5) / screen_size,
    );
    let background = textureSample(t_scene_color, s_scene_color, refracted_uv).rgb;
    let thickness = material.thickness_factor * textureSample(
        t_thickness,
        s_diffuse,
        thickness_uv,
    ).g;
    var volume_attenuation = vec3<f32>(1.0);
    if material.attenuation_distance > 0.0 && thickness > 0.0 {
        volume_attenuation = pow(
            max(material.attenuation_color, vec3<f32>(1e-4)),
            vec3<f32>(thickness / material.attenuation_distance),
        );
    }
    let transmitted = background * surface_color.rgb * volume_attenuation;
    let opaque_surface = surface_color.rgb;
    let transmission = clamp(
        material.transmission_factor * textureSample(t_transmission, s_diffuse, transmission_uv).r,
        0.0,
        1.0,
    );
    let body = mix(opaque_surface, transmitted, transmission);
    let emissive = material.emissive_factor * material.emissive_strength
        * textureSample(t_emissive, s_diffuse, emissive_uv).rgb;
    let color = (body * (vec3<f32>(1.0) - glass_fresnel)
        + reflected_environment * glass_fresnel
        + direct_reflection) * (vec3<f32>(1.0) - clearcoat_fresnel)
        + clearcoat_environment
        + direct_clearcoat
        + emissive;
    let coverage = select(1.0, surface_color.a, material.alpha_mode == 2u);
    return vec4<f32>(sanitize_hdr_color(mix(background, color, coverage)), 1.0);
}

