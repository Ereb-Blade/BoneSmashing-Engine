use std::sync::atomic::{AtomicBool, Ordering};

use rayon::prelude::*;

#[cfg(test)]
pub(crate) fn generate_mip_levels(
    rgba: &[u8],
    width: u32,
    height: u32,
    is_srgb: bool,
    is_normal_map: bool,
) -> Vec<Vec<u8>> {
    generate_mip_levels_with_alpha(rgba, width, height, is_srgb, is_normal_map, true)
}

pub(crate) fn generate_mip_levels_with_alpha(
    rgba: &[u8],
    width: u32,
    height: u32,
    is_srgb: bool,
    is_normal_map: bool,
    alpha_weighted: bool,
) -> Vec<Vec<u8>> {
    generate_mip_levels_with_alpha_impl(
        rgba.to_vec(),
        width,
        height,
        is_srgb,
        is_normal_map,
        alpha_weighted,
        None,
    )
    .expect("mipmap generation without cancellation cannot fail")
}

pub(crate) fn generate_mip_levels_with_alpha_owned_cancellable(
    rgba: Vec<u8>,
    width: u32,
    height: u32,
    is_srgb: bool,
    is_normal_map: bool,
    alpha_weighted: bool,
    cancellation: Option<&AtomicBool>,
) -> Result<Vec<Vec<u8>>, String> {
    generate_mip_levels_with_alpha_impl(
        rgba,
        width,
        height,
        is_srgb,
        is_normal_map,
        alpha_weighted,
        cancellation,
    )
}

fn generate_mip_levels_with_alpha_impl(
    rgba: Vec<u8>,
    width: u32,
    height: u32,
    is_srgb: bool,
    is_normal_map: bool,
    alpha_weighted: bool,
    cancellation: Option<&AtomicBool>,
) -> Result<Vec<Vec<u8>>, String> {
    check_mipmap_cancellation(cancellation)?;
    let mut levels = vec![rgba];
    let (mut source_width, mut source_height) = (width, height);

    while source_width > 1 || source_height > 1 {
        check_mipmap_cancellation(cancellation)?;
        let source = levels.last().expect("base mip level is always present");
        let target_width = (source_width / 2).max(1);
        let target_height = (source_height / 2).max(1);
        let mut target = vec![0; target_width as usize * target_height as usize * 4];

        target
            .par_chunks_mut(4)
            .enumerate()
            .for_each(|(target_index, target_pixel)| {
                if target_index % 1024 == 0
                    && cancellation.is_some_and(|token| token.load(Ordering::Acquire))
                {
                    return;
                }
                let x = (target_index as u32) % target_width;
                let y = (target_index as u32) / target_width;
                let mut alpha_sum = 0.0;
                let mut color_sum = [0.0; 3];
                let source_x_start = x as f32 * source_width as f32 / target_width as f32;
                let source_x_end = (x + 1) as f32 * source_width as f32 / target_width as f32;
                let source_y_start = y as f32 * source_height as f32 / target_height as f32;
                let source_y_end = (y + 1) as f32 * source_height as f32 / target_height as f32;
                let mut sample_weight = 0.0;

                for source_y in source_y_start.floor() as u32..source_y_end.ceil() as u32 {
                    for source_x in source_x_start.floor() as u32..source_x_end.ceil() as u32 {
                        let overlap_x = source_x_end.min(source_x as f32 + 1.0)
                            - source_x_start.max(source_x as f32);
                        let overlap_y = source_y_end.min(source_y as f32 + 1.0)
                            - source_y_start.max(source_y as f32);
                        let weight = overlap_x * overlap_y;
                        let source_index = ((source_y * source_width + source_x) * 4) as usize;
                        let alpha = source[source_index + 3] as f32 / 255.0;
                        alpha_sum += alpha * weight;
                        for channel in 0..3 {
                            let encoded = source[source_index + channel] as f32 / 255.0;
                            let linear = if is_srgb {
                                srgb_to_linear(encoded)
                            } else {
                                encoded
                            };
                            color_sum[channel] +=
                                linear * if alpha_weighted { alpha } else { 1.0 } * weight;
                        }
                        sample_weight += weight;
                    }
                }
                let alpha = alpha_sum / sample_weight;
                let mut linear_color = [0.0; 3];
                for channel in 0..3 {
                    let color_weight = if alpha_weighted {
                        alpha_sum
                    } else {
                        sample_weight
                    };
                    let linear = if color_weight > f32::EPSILON {
                        color_sum[channel] / color_weight
                    } else {
                        0.0
                    };
                    linear_color[channel] = linear;
                }
                if is_normal_map {
                    let normal = glam::Vec3::new(
                        linear_color[0] * 2.0 - 1.0,
                        linear_color[1] * 2.0 - 1.0,
                        linear_color[2] * 2.0 - 1.0,
                    )
                    .normalize_or_zero();
                    let normal = if normal.length_squared() > f32::EPSILON {
                        normal
                    } else {
                        glam::Vec3::Z
                    };
                    linear_color = (normal * 0.5 + glam::Vec3::splat(0.5)).to_array();
                }
                for channel in 0..3 {
                    let encoded = if is_srgb && !is_normal_map {
                        linear_to_srgb(linear_color[channel])
                    } else {
                        linear_color[channel]
                    };
                    target_pixel[channel] = (encoded * 255.0).round() as u8;
                }
                target_pixel[3] = (alpha * 255.0).round() as u8;
            });

        check_mipmap_cancellation(cancellation)?;
        levels.push(target);
        source_width = target_width;
        source_height = target_height;
    }

    Ok(levels)
}

fn check_mipmap_cancellation(cancellation: Option<&AtomicBool>) -> Result<(), String> {
    if cancellation.is_some_and(|token| token.load(Ordering::Acquire)) {
        Err("Asset import cancelled".to_owned())
    } else {
        Ok(())
    }
}

fn srgb_to_linear(value: f32) -> f32 {
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(value: f32) -> f32 {
    if value <= 0.0031308 {
        value * 12.92
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    }
}
