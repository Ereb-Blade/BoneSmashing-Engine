use std::path::Path;
use std::sync::atomic::AtomicBool;

use super::GltfImageData;
use super::images::is_binary_cutout_texture;
use crate::asset::check_cancelled;

#[derive(Debug)]
pub struct GltfMaterialData {
    pub base_color_factor: [f32; 4],
    pub roughness_factor: f32,
    pub metallic_factor: f32,
    pub specular_glossiness: bool,
    pub unlit: bool,
    pub alpha_mode: u32,
    pub alpha_cutoff: f32,
    pub double_sided: bool,
    pub transmission_factor: f32,
    pub ior: f32,
    pub specular_factor: f32,
    pub specular_color_factor: [f32; 3],
    pub clearcoat_factor: f32,
    pub clearcoat_roughness_factor: f32,
    pub clearcoat_image: Option<usize>,
    pub clearcoat_tex_coord: u32,
    pub clearcoat_transform: [[f32; 4]; 2],
    pub clearcoat_roughness_image: Option<usize>,
    pub clearcoat_roughness_tex_coord: u32,
    pub clearcoat_roughness_transform: [[f32; 4]; 2],
    pub clearcoat_normal_image: Option<usize>,
    pub clearcoat_normal_tex_coord: u32,
    pub clearcoat_normal_scale: f32,
    pub clearcoat_normal_transform: [[f32; 4]; 2],
    pub emissive_factor: [f32; 3],
    pub emissive_strength: f32,
    pub occlusion_strength: f32,
    pub base_color_image: Option<usize>,
    pub base_color_tex_coord: u32,
    pub base_color_transform: [[f32; 4]; 2],
    pub metallic_roughness_image: Option<usize>,
    pub metallic_roughness_tex_coord: u32,
    pub metallic_roughness_transform: [[f32; 4]; 2],
    pub normal_image: Option<usize>,
    pub normal_tex_coord: u32,
    pub normal_scale: f32,
    pub normal_transform: [[f32; 4]; 2],
    pub occlusion_image: Option<usize>,
    pub occlusion_tex_coord: u32,
    pub occlusion_transform: [[f32; 4]; 2],
    pub emissive_image: Option<usize>,
    pub emissive_tex_coord: u32,
    pub emissive_transform: [[f32; 4]; 2],
    pub specular_image: Option<usize>,
    pub specular_tex_coord: u32,
    pub specular_transform: [[f32; 4]; 2],
    pub specular_color_image: Option<usize>,
    pub specular_color_tex_coord: u32,
    pub specular_color_transform: [[f32; 4]; 2],
    pub transmission_image: Option<usize>,
    pub transmission_tex_coord: u32,
    pub transmission_transform: [[f32; 4]; 2],
    pub thickness_factor: f32,
    pub thickness_image: Option<usize>,
    pub thickness_tex_coord: u32,
    pub thickness_transform: [[f32; 4]; 2],
    pub attenuation_distance: f32,
    pub attenuation_color: [f32; 3],
}
pub(super) const IDENTITY_UV_TRANSFORM: [[f32; 4]; 2] =
    [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0]];

pub(super) fn texture_transform(
    extension: Option<&gltf::json::Value>,
) -> Result<([[f32; 4]; 2], Option<u32>), String> {
    let Some(transform) = extension.and_then(|value| value.get("KHR_texture_transform")) else {
        return Ok((IDENTITY_UV_TRANSFORM, None));
    };
    let parse_vec2 = |name: &str, default| -> Result<[f32; 2], String> {
        let Some(value) = transform.get(name) else {
            return Ok(default);
        };
        let values = value
            .as_array()
            .filter(|values| values.len() == 2)
            .ok_or_else(|| format!("texture transform {name} must contain two numbers"))?;
        let x = values[0]
            .as_f64()
            .ok_or_else(|| format!("texture transform {name} contains a non-number"))?
            as f32;
        let y = values[1]
            .as_f64()
            .ok_or_else(|| format!("texture transform {name} contains a non-number"))?
            as f32;
        if !x.is_finite() || !y.is_finite() {
            return Err(format!(
                "texture transform {name} contains a non-finite value"
            ));
        }
        Ok([x, y])
    };
    let offset = parse_vec2("offset", [0.0; 2])?;
    let scale = parse_vec2("scale", [1.0; 2])?;
    let rotation = transform
        .get("rotation")
        .map(|value| {
            value
                .as_f64()
                .map(|value| value as f32)
                .filter(|value| value.is_finite())
                .ok_or_else(|| "texture transform rotation must be finite".to_owned())
        })
        .transpose()?
        .unwrap_or(0.0);
    let tex_coord = transform
        .get("texCoord")
        .map(|value| {
            value
                .as_u64()
                .and_then(|value| u32::try_from(value).ok())
                .ok_or_else(|| "texture transform texCoord must be an unsigned integer".to_owned())
        })
        .transpose()?;
    let (sin, cos) = rotation.sin_cos();
    let transform = [
        [cos * scale[0], -sin * scale[1], offset[0], 0.0],
        [sin * scale[0], cos * scale[1], offset[1], 0.0],
    ];
    if transform.iter().flatten().any(|value| !value.is_finite()) {
        return Err("texture transform produces a non-finite UV coordinate".to_owned());
    }
    Ok((transform, tex_coord))
}

pub(super) fn texture_info_transform(
    info: Option<&gltf::texture::Info<'_>>,
) -> Result<([[f32; 4]; 2], Option<u32>), String> {
    let Some(transform) = info.and_then(|info| info.texture_transform()) else {
        return Ok((IDENTITY_UV_TRANSFORM, None));
    };
    let offset = transform.offset();
    let scale = transform.scale();
    let rotation = transform.rotation();
    if offset
        .iter()
        .chain(scale.iter())
        .any(|value| !value.is_finite())
        || !rotation.is_finite()
    {
        return Err("texture transform contains a non-finite value".to_owned());
    }
    let tex_coord = transform.tex_coord();
    let (sin, cos) = rotation.sin_cos();
    let transform = [
        [cos * scale[0], -sin * scale[1], offset[0], 0.0],
        [sin * scale[0], cos * scale[1], offset[1], 0.0],
    ];
    if transform.iter().flatten().any(|value| !value.is_finite()) {
        return Err("texture transform produces a non-finite UV coordinate".to_owned());
    }
    Ok((transform, tex_coord))
}

pub(super) fn parse_clearcoat_factor(
    extension: Option<&gltf::json::Value>,
    field: &str,
    default: f32,
) -> Result<f32, String> {
    let Some(value) = extension.and_then(|extension| extension.get(field)) else {
        return Ok(default);
    };
    value
        .as_f64()
        .map(|value| value as f32)
        .filter(|value| value.is_finite())
        .ok_or_else(|| format!("KHR_materials_clearcoat {field} must be finite"))
}

type ClearcoatTextureInfo = (Option<usize>, u32, [[f32; 4]; 2]);

pub(super) fn clearcoat_texture_info(
    document: &gltf::Document,
    extension: Option<&gltf::json::Value>,
    field: &str,
) -> Result<ClearcoatTextureInfo, String> {
    let Some(info) = extension.and_then(|extension| extension.get(field)) else {
        return Ok((None, 0, IDENTITY_UV_TRANSFORM));
    };
    let texture_index = info
        .get("index")
        .and_then(gltf::json::Value::as_u64)
        .and_then(|index| usize::try_from(index).ok())
        .ok_or_else(|| format!("KHR_materials_clearcoat {field} has an invalid texture index"))?;
    let texture = document
        .textures()
        .find(|texture| texture.index() == texture_index)
        .ok_or_else(|| format!("KHR_materials_clearcoat {field} references a missing texture"))?;
    let tex_coord = info
        .get("texCoord")
        .map(|value| {
            value
                .as_u64()
                .and_then(|value| u32::try_from(value).ok())
                .ok_or_else(|| {
                    format!("KHR_materials_clearcoat {field} texCoord must be an unsigned integer")
                })
        })
        .transpose()?
        .unwrap_or(0);
    let (transform, transform_tex_coord) = texture_transform(info.get("extensions"))?;
    Ok((
        Some(texture.source().index()),
        transform_tex_coord.unwrap_or(tex_coord),
        transform,
    ))
}

pub(super) fn adjust_named_material_roughness(name: Option<&str>, roughness: f32) -> f32 {
    if name == Some("detail_glass_clear") {
        roughness.max(0.35)
    } else {
        roughness
    }
}

pub(super) fn is_supported_material_extension(name: &str) -> bool {
    matches!(
        name,
        "KHR_materials_unlit"
            | "KHR_materials_pbrSpecularGlossiness"
            | "KHR_materials_ior"
            | "KHR_materials_transmission"
            | "KHR_materials_volume"
            | "KHR_materials_specular"
            | "KHR_materials_emissive_strength"
            | "KHR_materials_clearcoat"
    )
}

pub(super) fn read_materials(
    document: &gltf::Document,
    images: &[GltfImageData],
    path: &Path,
    cancellation: Option<&AtomicBool>,
) -> Result<(Vec<GltfMaterialData>, usize), String> {
    let mut materials = document
        .materials()
        .map(|material| {
            check_cancelled(cancellation).map_err(|error| error.to_string())?;
            if let Some(extension) = material.extensions().and_then(|extensions| {
                extensions
                    .keys()
                    .filter(|name| name.starts_with("KHR_materials_"))
                    .find(|name| !is_supported_material_extension(name))
            }) {
                eprintln!(
                    "glTF material '{}' ignores unsupported extension '{extension}'; importing base PBR material",
                    material.name().unwrap_or("unnamed")
                );
            }
            let pbr = material.pbr_metallic_roughness();
            let specular_glossiness = material.pbr_specular_glossiness();
            let base_color_texture = match specular_glossiness.as_ref() {
                Some(extension) => extension.diffuse_texture(),
                None => pbr.base_color_texture(),
            };
            let metallic_roughness_texture = pbr.metallic_roughness_texture();
            let normal_texture = material.normal_texture();
            let occlusion_texture = material.occlusion_texture();
            let emissive_texture = material.emissive_texture();
            let transmission = material.transmission();
            let clearcoat = material.extension_value("KHR_materials_clearcoat");
            let ior = material.ior().unwrap_or(1.5);
            let specular = material.specular();
            let transmission_texture = transmission
                .as_ref()
                .and_then(|extension| extension.transmission_texture());
            let volume = material.volume();
            let thickness_texture = volume
                .as_ref()
                .and_then(|extension| extension.thickness_texture());
            let (clearcoat_image, clearcoat_tex_coord, clearcoat_transform) =
                clearcoat_texture_info(document, clearcoat, "clearcoatTexture")?;
            let (
                clearcoat_roughness_image,
                clearcoat_roughness_tex_coord,
                clearcoat_roughness_transform,
            ) = clearcoat_texture_info(document, clearcoat, "clearcoatRoughnessTexture")?;
            let (
                clearcoat_normal_image,
                clearcoat_normal_tex_coord,
                clearcoat_normal_transform,
            ) = clearcoat_texture_info(document, clearcoat, "clearcoatNormalTexture")?;
            let specular_texture =
                specular.as_ref().and_then(|extension| extension.specular_texture());
            let specular_color_texture = specular
                .as_ref()
                .and_then(|extension| extension.specular_color_texture());
            let specular_glossiness_texture = specular_glossiness
                .as_ref()
                .and_then(|extension| extension.specular_glossiness_texture());
            if specular_glossiness.is_some() && specular.is_some() {
                return Err(format!(
                    "material '{}' cannot combine KHR_materials_pbrSpecularGlossiness with KHR_materials_specular",
                    material.name().unwrap_or("unnamed")
                ));
            }

            let (base_color_transform, base_color_transform_uv) =
                texture_info_transform(base_color_texture.as_ref())?;
            let (metallic_roughness_transform, metallic_roughness_transform_uv) =
                texture_info_transform(metallic_roughness_texture.as_ref())?;
            let (normal_transform, normal_transform_uv) = texture_transform(
                normal_texture
                    .as_ref()
                    .and_then(|texture| texture.extension_value("KHR_texture_transform")),
            )?;
            let (occlusion_transform, occlusion_transform_uv) = texture_transform(
                occlusion_texture
                    .as_ref()
                    .and_then(|texture| texture.extension_value("KHR_texture_transform")),
            )?;
            let (emissive_transform, emissive_transform_uv) =
                texture_info_transform(emissive_texture.as_ref())?;
            let (specular_transform, specular_transform_uv) =
                texture_info_transform(specular_texture.as_ref())?;
            let (specular_color_transform, specular_color_transform_uv) =
                texture_info_transform(
                    specular_glossiness_texture
                        .as_ref()
                        .or(specular_color_texture.as_ref()),
                )?;
            let (transmission_transform, transmission_transform_uv) =
                texture_info_transform(transmission_texture.as_ref())?;
            let (thickness_transform, thickness_transform_uv) =
                texture_info_transform(thickness_texture.as_ref())?;
            let texture_coords = [
                base_color_transform_uv
                    .unwrap_or_else(|| base_color_texture.as_ref().map_or(0, |info| info.tex_coord())),
                metallic_roughness_transform_uv.unwrap_or_else(|| {
                    metallic_roughness_texture.as_ref().map_or(0, |info| info.tex_coord())
                }),
                normal_transform_uv.unwrap_or_else(|| {
                    normal_texture.as_ref().map_or(0, |info| info.tex_coord())
                }),
                occlusion_transform_uv.unwrap_or_else(|| {
                    occlusion_texture.as_ref().map_or(0, |info| info.tex_coord())
                }),
                emissive_transform_uv
                    .unwrap_or_else(|| emissive_texture.as_ref().map_or(0, |info| info.tex_coord())),
                specular_transform_uv.unwrap_or_else(|| {
                    specular_texture.as_ref().map_or(0, |info| info.tex_coord())
                }),
                specular_color_transform_uv.unwrap_or_else(|| {
                    specular_glossiness_texture
                        .as_ref()
                        .or(specular_color_texture.as_ref())
                        .map_or(0, |info| info.tex_coord())
                }),
                transmission_transform_uv.unwrap_or_else(|| {
                    transmission_texture.as_ref().map_or(0, |info| info.tex_coord())
                }),
                thickness_transform_uv.unwrap_or_else(|| {
                    thickness_texture.as_ref().map_or(0, |info| info.tex_coord())
                }),
                clearcoat_tex_coord,
                clearcoat_roughness_tex_coord,
                clearcoat_normal_tex_coord,
            ];
            if texture_coords.iter().any(|&tex_coord| tex_coord > 3) {
                return Err(format!(
                    "material '{}' uses an unsupported texture coordinate set (supported: TEXCOORD_0 through TEXCOORD_3)",
                    material.name().unwrap_or("unnamed")
                ));
            }

            let base_color_factor = specular_glossiness
                .as_ref()
                .map_or_else(|| pbr.base_color_factor(), |extension| extension.diffuse_factor());
            let roughness_factor = adjust_named_material_roughness(
                material.name(),
                specular_glossiness.as_ref().map_or_else(
                    || pbr.roughness_factor(),
                    |extension| 1.0 - extension.glossiness_factor(),
                ),
            );
            let metallic_factor = if specular_glossiness.is_some() {
                0.0
            } else {
                pbr.metallic_factor()
            };
            let alpha_cutoff = material.alpha_cutoff().unwrap_or(0.5);
            let normal_scale = normal_texture
                .as_ref()
                .map_or(1.0, |texture| texture.scale());
            let transmission_factor = transmission
                .as_ref()
                .map_or(0.0, |extension| extension.transmission_factor());
            let specular_factor = specular
                .as_ref()
                .map_or(1.0, |extension| extension.specular_factor());
            let specular_color_factor = specular_glossiness.as_ref().map_or_else(
                || {
                    specular
                        .as_ref()
                        .map_or([1.0; 3], |extension| extension.specular_color_factor())
                },
                |extension| extension.specular_factor(),
            );
            let emissive_factor = material.emissive_factor();
            let emissive_strength = material.emissive_strength().unwrap_or(1.0);
            let occlusion_strength = occlusion_texture
                .as_ref()
                .map_or(1.0, |texture| texture.strength());
            let thickness_factor = volume
                .as_ref()
                .map_or(0.0, |extension| extension.thickness_factor());
            let attenuation_distance = volume
                .as_ref()
                .map_or(f32::INFINITY, |extension| {
                    extension.attenuation_distance()
                });
            let attenuation_color = volume
                .as_ref()
                .map_or([1.0; 3], |extension| extension.attenuation_color());
            let clearcoat_factor = parse_clearcoat_factor(clearcoat, "clearcoatFactor", 0.0)?;
            let clearcoat_roughness_factor =
                parse_clearcoat_factor(clearcoat, "clearcoatRoughnessFactor", 0.0)?;
            let clearcoat_normal_scale = clearcoat
                .and_then(|extension| extension.get("clearcoatNormalTexture"))
                .and_then(|info| info.get("scale"))
                .map(|value| {
                    value
                        .as_f64()
                        .map(|value| value as f32)
                        .filter(|value| value.is_finite())
                        .ok_or_else(|| {
                            "KHR_materials_clearcoat clearcoatNormalTexture scale must be finite"
                                .to_owned()
                        })
                })
                .transpose()?
                .unwrap_or(1.0);
            let alpha_mode = match material.alpha_mode() {
                gltf::material::AlphaMode::Opaque => 0,
                gltf::material::AlphaMode::Mask => 1,
                gltf::material::AlphaMode::Blend => {
                    let is_binary_cutout = base_color_texture
                        .as_ref()
                        .and_then(|texture| images.get(texture.texture().source().index()))
                        .is_some_and(is_binary_cutout_texture);
                    if is_binary_cutout { 1 } else { 2 }
                }
            };
            if base_color_factor.iter().any(|value| !value.is_finite())
                || !roughness_factor.is_finite()
                || !metallic_factor.is_finite()
                || !alpha_cutoff.is_finite()
                || !normal_scale.is_finite()
                || !transmission_factor.is_finite()
                || !ior.is_finite()
                || !specular_factor.is_finite()
                || !clearcoat_factor.is_finite()
                || !clearcoat_roughness_factor.is_finite()
                || !clearcoat_normal_scale.is_finite()
                || !emissive_strength.is_finite()
                || !occlusion_strength.is_finite()
                || !thickness_factor.is_finite()
                || attenuation_distance.is_nan()
                || attenuation_distance <= 0.0
                    && attenuation_distance != f32::INFINITY
                || attenuation_color.iter().any(|value| !value.is_finite())
                || emissive_factor.iter().any(|value| !value.is_finite())
                || specular_color_factor.iter().any(|value| !value.is_finite())
            {
                return Err(format!(
                    "material '{}' contains non-finite PBR values",
                    material.name().unwrap_or("unnamed")
                ));
            }
            if base_color_factor
                .iter()
                .any(|value| !(0.0..=1.0).contains(value))
                || !(0.0..=1.0).contains(&roughness_factor)
                || !(0.0..=1.0).contains(&metallic_factor)
                || !(0.0..=1.0).contains(&alpha_cutoff)
                || !(0.0..=1.0).contains(&transmission_factor)
                || ior < 1.0
                || !(0.0..=1.0).contains(&specular_factor)
                || !(0.0..=1.0).contains(&clearcoat_factor)
                || !(0.0..=1.0).contains(&clearcoat_roughness_factor)
                || !(0.0..=1.0).contains(&occlusion_strength)
                || emissive_strength < 0.0
                || thickness_factor < 0.0
                || attenuation_color
                    .iter()
                    .any(|value| !(0.0..=1.0).contains(value))
                || emissive_factor
                    .iter()
                    .any(|value| !(0.0..=1.0).contains(value))
                || specular_color_factor
                    .iter()
                    .any(|value| !(0.0..=1.0).contains(value))
            {
                return Err(format!(
                    "material '{}' has PBR factors outside the glTF range",
                    material.name().unwrap_or("unnamed")
                ));
            }

            Ok(GltfMaterialData {
                base_color_factor,
                roughness_factor,
                metallic_factor,
                specular_glossiness: specular_glossiness.is_some(),
                unlit: material.unlit(),
                alpha_mode,
                alpha_cutoff,
                double_sided: material.double_sided(),
                transmission_factor,
                ior,
                specular_factor,
                specular_color_factor,
                clearcoat_factor,
                clearcoat_roughness_factor,
                clearcoat_image,
                clearcoat_tex_coord,
                clearcoat_transform,
                clearcoat_roughness_image,
                clearcoat_roughness_tex_coord,
                clearcoat_roughness_transform,
                clearcoat_normal_image,
                clearcoat_normal_tex_coord,
                clearcoat_normal_scale,
                clearcoat_normal_transform,
                emissive_factor,
                emissive_strength,
                occlusion_strength,
                base_color_image: base_color_texture
                    .as_ref()
                    .map(|info| info.texture().source().index()),
                base_color_tex_coord: texture_coords[0],
                base_color_transform,
                metallic_roughness_image: metallic_roughness_texture
                    .as_ref()
                    .map(|info| info.texture().source().index()),
                metallic_roughness_tex_coord: texture_coords[1],
                metallic_roughness_transform,
                normal_image: normal_texture
                    .as_ref()
                    .map(|info| info.texture().source().index()),
                normal_tex_coord: texture_coords[2],
                normal_scale,
                normal_transform,
                occlusion_image: occlusion_texture
                    .as_ref()
                    .map(|info| info.texture().source().index()),
                occlusion_tex_coord: texture_coords[3],
                occlusion_transform,
                emissive_image: emissive_texture
                    .as_ref()
                    .map(|info| info.texture().source().index()),
                emissive_tex_coord: texture_coords[4],
                emissive_transform,
                specular_image: specular_texture
                    .as_ref()
                    .map(|info| info.texture().source().index()),
                specular_tex_coord: texture_coords[5],
                specular_transform,
                specular_color_image: specular_glossiness_texture
                    .as_ref()
                    .or(specular_color_texture.as_ref())
                    .map(|info| info.texture().source().index()),
                specular_color_tex_coord: texture_coords[6],
                specular_color_transform,
                transmission_image: transmission_texture
                    .as_ref()
                    .map(|info| info.texture().source().index()),
                transmission_tex_coord: texture_coords[7],
                transmission_transform,
                thickness_factor,
                thickness_image: thickness_texture
                    .as_ref()
                    .map(|info| info.texture().source().index()),
                thickness_tex_coord: texture_coords[8],
                thickness_transform,
                attenuation_distance: if attenuation_distance.is_infinite() {
                    0.0
                } else {
                    attenuation_distance
                },
                attenuation_color,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;

    let default_material_index = materials.len();
    materials.push(GltfMaterialData {
        base_color_factor: [1.0; 4],
        roughness_factor: 1.0,
        metallic_factor: 1.0,
        specular_glossiness: false,
        unlit: false,
        alpha_mode: 0,
        alpha_cutoff: 0.5,
        double_sided: false,
        transmission_factor: 0.0,
        ior: 1.5,
        specular_factor: 1.0,
        specular_color_factor: [1.0; 3],
        clearcoat_factor: 0.0,
        clearcoat_roughness_factor: 0.0,
        clearcoat_image: None,
        clearcoat_tex_coord: 0,
        clearcoat_transform: IDENTITY_UV_TRANSFORM,
        clearcoat_roughness_image: None,
        clearcoat_roughness_tex_coord: 0,
        clearcoat_roughness_transform: IDENTITY_UV_TRANSFORM,
        clearcoat_normal_image: None,
        clearcoat_normal_tex_coord: 0,
        clearcoat_normal_scale: 1.0,
        clearcoat_normal_transform: IDENTITY_UV_TRANSFORM,
        emissive_factor: [0.0; 3],
        emissive_strength: 1.0,
        occlusion_strength: 1.0,
        base_color_image: None,
        base_color_tex_coord: 0,
        base_color_transform: IDENTITY_UV_TRANSFORM,
        metallic_roughness_image: None,
        metallic_roughness_tex_coord: 0,
        metallic_roughness_transform: IDENTITY_UV_TRANSFORM,
        normal_image: None,
        normal_tex_coord: 0,
        normal_scale: 1.0,
        normal_transform: IDENTITY_UV_TRANSFORM,
        occlusion_image: None,
        occlusion_tex_coord: 0,
        occlusion_transform: IDENTITY_UV_TRANSFORM,
        emissive_image: None,
        emissive_tex_coord: 0,
        emissive_transform: IDENTITY_UV_TRANSFORM,
        specular_image: None,
        specular_tex_coord: 0,
        specular_transform: IDENTITY_UV_TRANSFORM,
        specular_color_image: None,
        specular_color_tex_coord: 0,
        specular_color_transform: IDENTITY_UV_TRANSFORM,
        transmission_image: None,
        transmission_tex_coord: 0,
        transmission_transform: IDENTITY_UV_TRANSFORM,
        thickness_factor: 0.0,
        thickness_image: None,
        thickness_tex_coord: 0,
        thickness_transform: IDENTITY_UV_TRANSFORM,
        attenuation_distance: 0.0,
        attenuation_color: [1.0; 3],
    });
    if materials.iter().any(|material| {
        material
            .base_color_image
            .is_some_and(|image| image >= images.len())
            || material
                .clearcoat_image
                .is_some_and(|image| image >= images.len())
            || material
                .clearcoat_roughness_image
                .is_some_and(|image| image >= images.len())
            || material
                .clearcoat_normal_image
                .is_some_and(|image| image >= images.len())
            || material
                .metallic_roughness_image
                .is_some_and(|image| image >= images.len())
            || material
                .normal_image
                .is_some_and(|image| image >= images.len())
            || material
                .occlusion_image
                .is_some_and(|image| image >= images.len())
            || material
                .emissive_image
                .is_some_and(|image| image >= images.len())
            || material
                .specular_image
                .is_some_and(|image| image >= images.len())
            || material
                .specular_color_image
                .is_some_and(|image| image >= images.len())
            || material
                .transmission_image
                .is_some_and(|image| image >= images.len())
    }) {
        return Err(format!(
            "{}: material references an image that was not imported",
            path.display()
        ));
    }
    Ok((materials, default_material_index))
}
