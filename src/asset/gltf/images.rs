use rayon::prelude::*;
use std::collections::HashSet;
use std::sync::atomic::AtomicBool;

use super::GltfMaterialData;
use crate::asset::check_cancelled;
use crate::asset::mesh::MAX_IMPORTED_TEXTURE_DIMENSION;

const MAX_IMPORTED_MIPMAP_BYTES: u64 = 128 * 1024 * 1024;

pub(super) fn converted_image_dimensions(width: u32, height: u32) -> (u32, u32) {
    let max_dimension = width.max(height);
    if max_dimension <= MAX_IMPORTED_TEXTURE_DIMENSION {
        return (width, height);
    }

    let scale = MAX_IMPORTED_TEXTURE_DIMENSION as f32 / max_dimension as f32;
    (
        ((width as f32 * scale).round() as u32).max(1),
        ((height as f32 * scale).round() as u32).max(1),
    )
}

pub(super) fn estimate_converted_image_bytes(images: &[gltf::image::Data]) -> Result<u64, String> {
    images.iter().try_fold(0_u64, |total, image| {
        let (width, height) = converted_image_dimensions(image.width, image.height);
        let image_bytes = u64::from(width)
            .checked_mul(u64::from(height))
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or_else(|| "converted image data size overflow".to_owned())?;
        total
            .checked_add(image_bytes)
            .ok_or_else(|| "converted image data size overflow".to_owned())
    })
}

#[derive(Debug)]
pub struct GltfImageData {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub binary_alpha_mask: bool,
    pub base_color_mip_levels: Option<Vec<Vec<u8>>>,
    pub metallic_roughness_mip_levels: Option<Vec<Vec<u8>>>,
    pub normal_mip_levels: Option<Vec<Vec<u8>>>,
    pub data_mip_levels: Option<Vec<Vec<u8>>>,
    pub emissive_mip_levels: Option<Vec<Vec<u8>>>,
}
pub(super) fn fit_images_to_byte_budget(
    images: &mut [GltfImageData],
    max_bytes: u64,
    cancellation: Option<&AtomicBool>,
) -> Result<(), String> {
    loop {
        check_cancelled(cancellation).map_err(|error| error.to_string())?;
        let mut total_bytes = 0_u64;
        for image in images.iter() {
            check_cancelled(cancellation).map_err(|error| error.to_string())?;
            total_bytes = total_bytes
                .checked_add(image.rgba.len() as u64)
                .ok_or_else(|| "converted image data size overflow".to_owned())?;
        }
        if total_bytes <= max_bytes {
            return Ok(());
        }
        if max_bytes < images.len() as u64 * 4 || total_bytes == 0 {
            return Err("image data budget cannot fit the imported textures".to_owned());
        }

        let scale = (max_bytes as f64 / total_bytes as f64).sqrt();
        let resized_results = images
            .par_iter_mut()
            .map(|image| {
                check_cancelled(cancellation).map_err(|error| error.to_string())?;
                let width = ((image.width as f64 * scale).floor() as u32).max(1);
                let height = ((image.height as f64 * scale).floor() as u32).max(1);
                if width != image.width || height != image.height {
                    resize_gltf_image(image, width, height)?;
                    check_cancelled(cancellation).map_err(|error| error.to_string())?;
                    Ok(true)
                } else {
                    Ok(false)
                }
            })
            .collect::<Vec<Result<bool, String>>>();
        let mut resized = false;
        for result in resized_results {
            check_cancelled(cancellation).map_err(|error| error.to_string())?;
            if result? {
                resized = true;
            }
        }
        if !resized {
            return Err("image data budget cannot fit the imported textures".to_owned());
        }
    }
}

pub(super) fn resize_gltf_image(
    image: &mut GltfImageData,
    width: u32,
    height: u32,
) -> Result<(), String> {
    if width == image.width && height == image.height {
        return Ok(());
    }
    let rgba_image =
        image::RgbaImage::from_raw(image.width, image.height, std::mem::take(&mut image.rgba))
            .ok_or_else(|| "converted image has invalid RGBA data".to_owned())?;
    let rgba = image::imageops::resize(
        &rgba_image,
        width,
        height,
        image::imageops::FilterType::Triangle,
    )
    .into_raw();
    image.binary_alpha_mask = has_binary_alpha_mask(&rgba);
    image.width = width;
    image.height = height;
    image.rgba = rgba;
    Ok(())
}

pub(super) fn mipmap_request_counts(
    image_count: usize,
    materials: &[GltfMaterialData],
) -> Result<Vec<u64>, String> {
    let mut requests = HashSet::new();
    for material in materials {
        for (index, kind) in [
            (material.base_color_image, 0_u8),
            (material.metallic_roughness_image, 1),
            (material.normal_image, 2),
            (material.clearcoat_normal_image, 2),
            (material.occlusion_image, 3),
            (material.specular_image, 3),
            (material.transmission_image, 3),
            (material.thickness_image, 3),
            (material.clearcoat_image, 3),
            (material.clearcoat_roughness_image, 3),
            (material.emissive_image, 4),
            (material.specular_color_image, 4),
        ] {
            if let Some(index) = index {
                if index >= image_count {
                    return Err(format!("material references missing image {index}"));
                }
                requests.insert((index, kind));
            }
        }
    }

    let mut counts = vec![0_u64; image_count];
    for (index, _) in requests {
        counts[index] += 1;
    }
    Ok(counts)
}

pub(super) fn fit_images_to_mipmap_budget(
    images: &mut [GltfImageData],
    usage_counts: &[u64],
    max_bytes: u64,
) -> Result<(), String> {
    if images.len() != usage_counts.len() {
        return Err("mipmap usage count does not match image count".to_owned());
    }

    loop {
        let total_bytes =
            images
                .iter()
                .zip(usage_counts)
                .try_fold(0_u64, |total, (image, &usage_count)| {
                    let mip_bytes = mipmap_chain_byte_size(image.width, image.height)?;
                    total
                        .checked_add(
                            mip_bytes
                                .checked_mul(usage_count)
                                .ok_or_else(|| "mipmap size overflow".to_owned())?,
                        )
                        .ok_or_else(|| "mipmap size overflow".to_owned())
                })?;
        if total_bytes <= max_bytes {
            return Ok(());
        }
        if total_bytes == 0 {
            return Err("mipmap budget cannot be satisfied".to_owned());
        }

        let scale = (max_bytes as f64 / total_bytes as f64).sqrt() * 0.99;
        let resized_results = images
            .par_iter_mut()
            .zip(usage_counts)
            .map(|(image, &usage_count)| {
                if usage_count == 0 {
                    return Ok(false);
                }
                let width = ((image.width as f64 * scale).floor() as u32).max(1);
                let height = ((image.height as f64 * scale).floor() as u32).max(1);
                if width != image.width || height != image.height {
                    resize_gltf_image(image, width, height)?;
                    Ok(true)
                } else {
                    Ok(false)
                }
            })
            .collect::<Vec<Result<bool, String>>>();
        let mut resized = false;
        for result in resized_results {
            if result? {
                resized = true;
            }
        }
        if !resized {
            return Err("mipmap budget cannot be satisfied".to_owned());
        }
    }
}

pub(super) fn mipmap_chain_byte_size(width: u32, height: u32) -> Result<u64, String> {
    let mut width = width as u64;
    let mut height = height as u64;
    let mut image_bytes = 0_u64;
    loop {
        image_bytes = image_bytes
            .checked_add(
                width
                    .checked_mul(height)
                    .and_then(|pixels| pixels.checked_mul(4))
                    .ok_or_else(|| "mipmap size overflow".to_owned())?,
            )
            .ok_or_else(|| "mipmap size overflow".to_owned())?;
        if width == 1 && height == 1 {
            return Ok(image_bytes);
        }
        width = (width / 2).max(1);
        height = (height / 2).max(1);
    }
}

pub(super) fn prepare_image_mip_levels(
    images: &mut [GltfImageData],
    materials: &[GltfMaterialData],
) -> Result<(), String> {
    let usage_counts = mipmap_request_counts(images.len(), materials)?;
    fit_images_to_mipmap_budget(images, &usage_counts, MAX_IMPORTED_MIPMAP_BYTES)?;

    let mut needed = vec![[false; 5]; images.len()];
    for material in materials {
        for (index, kind) in [
            (material.base_color_image, 0),
            (material.metallic_roughness_image, 1),
            (material.normal_image, 2),
            (material.clearcoat_normal_image, 2),
            (material.occlusion_image, 3),
            (material.specular_image, 3),
            (material.transmission_image, 3),
            (material.thickness_image, 3),
            (material.clearcoat_image, 3),
            (material.clearcoat_roughness_image, 3),
            (material.emissive_image, 4),
            (material.specular_color_image, 4),
        ] {
            if let Some(index) = index {
                let slot = needed
                    .get_mut(index)
                    .ok_or_else(|| format!("material references missing image {index}"))?;
                slot[kind] = true;
            }
        }
    }

    let mut mipmap_bytes = 0_u64;
    for (image, needed) in images.iter().zip(&needed) {
        for _ in needed.iter().filter(|&&needed| needed) {
            reserve_mipmap_budget(image, &mut mipmap_bytes)?;
        }
    }

    images
        .par_iter_mut()
        .zip(needed)
        .for_each(|(image, needed)| {
            if needed[0] && image.base_color_mip_levels.is_none() {
                image.base_color_mip_levels =
                    Some(crate::asset::image::generate_mip_levels_with_alpha(
                        &image.rgba,
                        image.width,
                        image.height,
                        true,
                        false,
                        true,
                    ));
            }
            if needed[1] && image.metallic_roughness_mip_levels.is_none() {
                image.metallic_roughness_mip_levels =
                    Some(crate::asset::image::generate_mip_levels_with_alpha(
                        &image.rgba,
                        image.width,
                        image.height,
                        false,
                        false,
                        false,
                    ));
            }
            if needed[2] && image.normal_mip_levels.is_none() {
                image.normal_mip_levels =
                    Some(crate::asset::image::generate_mip_levels_with_alpha(
                        &image.rgba,
                        image.width,
                        image.height,
                        false,
                        true,
                        false,
                    ));
            }
            if needed[3] && image.data_mip_levels.is_none() {
                image.data_mip_levels = Some(crate::asset::image::generate_mip_levels_with_alpha(
                    &image.rgba,
                    image.width,
                    image.height,
                    false,
                    false,
                    false,
                ));
            }
            if needed[4] && image.emissive_mip_levels.is_none() {
                image.emissive_mip_levels =
                    Some(crate::asset::image::generate_mip_levels_with_alpha(
                        &image.rgba,
                        image.width,
                        image.height,
                        true,
                        false,
                        false,
                    ));
            }
        });
    Ok(())
}

pub(super) fn reserve_mipmap_budget(
    image: &GltfImageData,
    total_bytes: &mut u64,
) -> Result<(), String> {
    let mut width = image.width as u64;
    let mut height = image.height as u64;
    let mut image_bytes = 0_u64;
    loop {
        image_bytes = image_bytes
            .checked_add(
                width
                    .checked_mul(height)
                    .and_then(|pixels| pixels.checked_mul(4))
                    .ok_or_else(|| "mipmap size overflow".to_owned())?,
            )
            .ok_or_else(|| "mipmap size overflow".to_owned())?;
        if width == 1 && height == 1 {
            break;
        }
        width = (width / 2).max(1);
        height = (height / 2).max(1);
    }

    let next_total = total_bytes
        .checked_add(image_bytes)
        .ok_or_else(|| "mipmap size overflow".to_owned())?;
    if next_total > MAX_IMPORTED_MIPMAP_BYTES {
        return Err(format!(
            "material textures exceed the {} MiB mipmap import budget",
            MAX_IMPORTED_MIPMAP_BYTES / (1024 * 1024)
        ));
    }
    *total_bytes = next_total;
    Ok(())
}

pub(super) fn is_binary_cutout_texture(image: &GltfImageData) -> bool {
    image.binary_alpha_mask
}

pub(super) fn has_binary_alpha_mask(rgba: &[u8]) -> bool {
    let mut transparent_pixels = 0;
    let mut opaque_pixels = 0;
    let mut partially_transparent_pixels = 0;

    for alpha in rgba.iter().skip(3).step_by(4) {
        match alpha {
            0 => transparent_pixels += 1,
            255 => opaque_pixels += 1,
            _ => partially_transparent_pixels += 1,
        }
    }

    let pixel_count = transparent_pixels + opaque_pixels + partially_transparent_pixels;
    pixel_count > 0
        && transparent_pixels > 0
        && opaque_pixels > 0
        && partially_transparent_pixels * 100 <= pixel_count
}
pub(super) fn convert_image(image: &gltf::image::Data) -> Result<GltfImageData, String> {
    use gltf::image::Format;

    let (channels, bytes_per_channel) = match image.format {
        Format::R8 => (1, 1),
        Format::R8G8 => (2, 1),
        Format::R8G8B8 => (3, 1),
        Format::R8G8B8A8 => (4, 1),
        Format::R16 => (1, 2),
        Format::R16G16 => (2, 2),
        Format::R16G16B16 => (3, 2),
        Format::R16G16B16A16 => (4, 2),
        Format::R32G32B32FLOAT => (3, 4),
        Format::R32G32B32A32FLOAT => (4, 4),
    };
    let pixel_count = (image.width as usize)
        .checked_mul(image.height as usize)
        .ok_or_else(|| "image dimensions overflow".to_owned())?;
    let expected_len = pixel_count
        .checked_mul(channels * bytes_per_channel)
        .ok_or_else(|| "image byte count overflow".to_owned())?;
    if image.width == 0 || image.height == 0 || image.pixels.len() != expected_len {
        return Err("image has invalid dimensions or pixel data".to_owned());
    }

    let rgba_len = pixel_count
        .checked_mul(4)
        .ok_or_else(|| "converted image byte count overflow".to_owned())?;
    let mut rgba = Vec::with_capacity(rgba_len);
    for pixel in image.pixels.chunks_exact(channels * bytes_per_channel) {
        let mut values = [0.0; 4];
        for (channel, value) in values[..channels].iter_mut().enumerate() {
            let offset = channel * bytes_per_channel;
            *value = match bytes_per_channel {
                1 => pixel[offset] as f32 / 255.0,
                2 => {
                    u16::from_le_bytes([pixel[offset], pixel[offset + 1]]) as f32 / u16::MAX as f32
                }
                4 => {
                    let value = f32::from_le_bytes([
                        pixel[offset],
                        pixel[offset + 1],
                        pixel[offset + 2],
                        pixel[offset + 3],
                    ]);
                    if !value.is_finite() {
                        return Err("image contains non-finite pixel data".to_owned());
                    }
                    value.clamp(0.0, 1.0)
                }
                _ => unreachable!(),
            };
        }

        let color = match channels {
            1 => [values[0], values[0], values[0], 1.0],
            2 => [values[0], values[0], values[0], values[1]],
            3 => [values[0], values[1], values[2], 1.0],
            4 => values,
            _ => unreachable!(),
        };
        rgba.extend(color.map(|value| (value * 255.0).round() as u8));
    }

    let (mut width, mut height) = (image.width, image.height);
    let binary_alpha_mask = has_binary_alpha_mask(&rgba);
    let (target_width, target_height) = converted_image_dimensions(width, height);
    if (target_width, target_height) != (width, height) {
        width = target_width;
        height = target_height;
        let rgba_image = image::RgbaImage::from_raw(image.width, image.height, rgba)
            .ok_or_else(|| "converted image has invalid RGBA data".to_owned())?;
        rgba = image::imageops::resize(
            &rgba_image,
            width,
            height,
            image::imageops::FilterType::Triangle,
        )
        .into_raw();
    }

    Ok(GltfImageData {
        width,
        height,
        rgba,
        binary_alpha_mask,
        base_color_mip_levels: None,
        metallic_roughness_mip_levels: None,
        normal_mip_levels: None,
        data_mip_levels: None,
        emissive_mip_levels: None,
    })
}
