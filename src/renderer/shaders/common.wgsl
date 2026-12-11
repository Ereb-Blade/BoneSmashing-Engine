// Part of the shared shader module; shared declarations are defined here.
const SHADOW_PCF_OFFSETS = array<vec2<f32>, 16>(
    vec2<f32>(-1.5, -1.5),
    vec2<f32>(-0.5, -1.5),
    vec2<f32>(0.5, -1.5),
    vec2<f32>(1.5, -1.5),
    vec2<f32>(-1.5, -0.5),
    vec2<f32>(-0.5, -0.5),
    vec2<f32>(0.5, -0.5),
    vec2<f32>(1.5, -0.5),
    vec2<f32>(-1.5, 0.5),
    vec2<f32>(-0.5, 0.5),
    vec2<f32>(0.5, 0.5),
    vec2<f32>(1.5, 0.5),
    vec2<f32>(-1.5, 1.5),
    vec2<f32>(-0.5, 1.5),
    vec2<f32>(0.5, 1.5),
    vec2<f32>(1.5, 1.5),
);

const SHADOW_PCF_OFFSETS_8 = array<vec2<f32>, 8>(
    vec2<f32>(-1.5, -1.5),
    vec2<f32>(0.5, -1.5),
    vec2<f32>(-0.5, -0.5),
    vec2<f32>(1.5, -0.5),
    vec2<f32>(-1.5, 0.5),
    vec2<f32>(0.5, 0.5),
    vec2<f32>(-0.5, 1.5),
    vec2<f32>(1.5, 1.5),
);

const SHADOW_PCF_OFFSETS_4 = array<vec2<f32>, 4>(
    vec2<f32>(-1.0, -1.0),
    vec2<f32>(1.0, -1.0),
    vec2<f32>(-1.0, 1.0),
    vec2<f32>(1.0, 1.0),
);

const SHADOW_PCF_OFFSETS_2 = array<vec2<f32>, 2>(
    vec2<f32>(-0.5, -0.5),
    vec2<f32>(0.5, 0.5),
);

struct Camera {
    view_proj: mat4x4<f32>,
    inverse_view_proj: mat4x4<f32>,
    view_pos: vec4<f32>,
    previous_view_proj: mat4x4<f32>,
};

struct LocalLight {
    position_range: vec4<f32>,
    color_intensity: vec4<f32>,
    direction_type: vec4<f32>,
    spot_angles: vec4<f32>,
};

struct Light {
    direction_intensity: vec4<f32>,
    color: vec4<f32>,
    fill_direction_intensity: vec4<f32>,
    fill_color: vec4<f32>,
    ambient_top: vec4<f32>,
    render_options: vec4<f32>,
    local_light_info: vec4<u32>,
    local_lights: array<LocalLight, 16>,
};

struct MaterialParams {
    base_color: vec4<f32>,
    roughness: f32,
    metallic: f32,
    unlit: f32,
    alpha_mode: u32,
    alpha_cutoff: f32,
    normal_scale: f32,
    transmission_factor: f32,
    ior: f32,
    specular_factor: f32,
    double_sided: u32,
    occlusion_strength: f32,
    emissive_strength: f32,
    specular_color_factor: vec3<f32>,
    base_color_tex_coord: u32,
    metallic_roughness_tex_coord: u32,
    normal_tex_coord: u32,
    occlusion_tex_coord: u32,
    emissive_tex_coord: u32,
    emissive_factor: vec3<f32>,
    specular_tex_coord: u32,
    specular_color_tex_coord: u32,
    transmission_tex_coord: u32,
    pbr_workflow: u32,
    texture_flags: u32,
    thickness_factor: f32,
    attenuation_distance: f32,
    thickness_tex_coord: u32,
    _volume_pad0: u32,
    attenuation_color: vec3<f32>,
    _volume_pad1: u32,
    thickness_uv_transform: array<vec4<f32>, 2>,
    base_color_uv_transform: array<vec4<f32>, 2>,
    metallic_roughness_uv_transform: array<vec4<f32>, 2>,
    normal_uv_transform: array<vec4<f32>, 2>,
    occlusion_uv_transform: array<vec4<f32>, 2>,
    emissive_uv_transform: array<vec4<f32>, 2>,
    specular_uv_transform: array<vec4<f32>, 2>,
    specular_color_uv_transform: array<vec4<f32>, 2>,
    transmission_uv_transform: array<vec4<f32>, 2>,
    clearcoat_factor: f32,
    clearcoat_roughness_factor: f32,
    clearcoat_normal_scale: f32,
    clearcoat_tex_coord: u32,
    clearcoat_roughness_tex_coord: u32,
    clearcoat_normal_tex_coord: u32,
    _clearcoat_pad0: u32,
    _clearcoat_pad1: u32,
    clearcoat_uv_transform: array<vec4<f32>, 2>,
    clearcoat_roughness_uv_transform: array<vec4<f32>, 2>,
    clearcoat_normal_uv_transform: array<vec4<f32>, 2>,
};

@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var<uniform> light: Light;
struct SkinMatrices {
    matrices: array<mat4x4<f32>>,
};
@group(0) @binding(2) var<storage, read> skin_matrices: SkinMatrices;
struct MorphDelta {
    position: vec4<f32>,
    normal: vec4<f32>,
    tangent: vec4<f32>,
};
struct MorphDeltas {
    values: array<MorphDelta>,
};
struct MorphWeights {
    values: array<f32>,
};
struct InstanceData {
    model_matrix: array<vec4<f32>, 4>,
    normal_matrix: array<vec4<f32>, 3>,
    skin_info: vec2<u32>,
    _padding: vec2<u32>,
    morph_info: vec4<u32>,
};
struct InstanceDataBuffer {
    values: array<InstanceData>,
};
@group(0) @binding(8) var<storage, read> morph_deltas: MorphDeltas;
@group(0) @binding(9) var<storage, read> morph_weights: MorphWeights;
@group(0) @binding(10) var<storage, read> instance_data: InstanceDataBuffer;
@group(0) @binding(3) var<uniform> shadow_matrix: mat4x4<f32>;
@group(0) @binding(4) var t_shadow: texture_depth_2d;
@group(0) @binding(5) var s_shadow: sampler_comparison;
struct SpotShadowMatrices {
    matrices: array<mat4x4<f32>, 4>,
};
@group(0) @binding(6) var<uniform> spot_shadow_matrices: SpotShadowMatrices;
@group(0) @binding(7) var t_spot_shadow: texture_depth_2d_array;

@group(1) @binding(0) var t_diffuse: texture_2d<f32>;
@group(1) @binding(1) var s_diffuse: sampler;
@group(1) @binding(2) var<uniform> material: MaterialParams;
@group(1) @binding(3) var t_metallic_roughness: texture_2d<f32>;
@group(1) @binding(4) var s_metallic_roughness: sampler;
@group(1) @binding(5) var t_normal: texture_2d<f32>;
@group(1) @binding(6) var t_occlusion: texture_2d<f32>;
@group(1) @binding(7) var t_emissive: texture_2d<f32>;
@group(1) @binding(8) var t_specular: texture_2d<f32>;
@group(1) @binding(9) var t_specular_color: texture_2d<f32>;
@group(1) @binding(10) var t_transmission: texture_2d<f32>;
@group(1) @binding(11) var t_thickness: texture_2d<f32>;
@group(1) @binding(12) var t_clearcoat: texture_2d<f32>;
@group(1) @binding(13) var t_clearcoat_roughness: texture_2d<f32>;
@group(1) @binding(14) var t_clearcoat_normal: texture_2d<f32>;
@group(2) @binding(0) var t_environment: texture_2d<f32>;
@group(2) @binding(1) var s_environment: sampler;
@group(2) @binding(2) var t_irradiance: texture_2d<f32>;
@group(2) @binding(3) var t_prefiltered_environment: texture_2d<f32>;
@group(2) @binding(4) var t_brdf_lut: texture_2d<f32>;
@group(3) @binding(0) var t_scene_color: texture_2d<f32>;
@group(3) @binding(1) var s_scene_color: sampler;

const PI: f32 = 3.14159265359;
const MATERIAL_TEXTURE_SPECULAR = 1u;
const MATERIAL_TEXTURE_SPECULAR_COLOR = 2u;
const MATERIAL_TEXTURE_BASE_COLOR = 4u;
const MATERIAL_TEXTURE_METALLIC_ROUGHNESS = 8u;
const MATERIAL_TEXTURE_OCCLUSION = 16u;

fn safe_normalize(value: vec3<f32>, fallback: vec3<f32>) -> vec3<f32> {
    let length_squared = dot(value, value);
    if length_squared > 1e-12 {
        return value * inverseSqrt(length_squared);
    }
    return fallback;
}

fn pow5(value: f32) -> f32 {
    let squared = value * value;
    return squared * squared * value;
}

fn transform_skin_normal(skin: mat4x4<f32>, normal: vec3<f32>) -> vec3<f32> {
    let c0 = skin[0].xyz;
    let c1 = skin[1].xyz;
    let c2 = skin[2].xyz;
    let determinant = dot(c0, cross(c1, c2));
    if abs(determinant) > 1e-8 {
        let inverse_transpose = mat3x3<f32>(
            cross(c1, c2),
            cross(c2, c0),
            cross(c0, c1),
        ) * (1.0 / determinant);
        return inverse_transpose * normal;
    }
    return mat3x3<f32>(c0, c1, c2) * normal;
}

