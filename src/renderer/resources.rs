use crate::config::DEPTH_FORMAT;
use crate::renderer::pipeline::HDR_FORMAT;
use crate::scene::MAX_LOCAL_SHADOW_SPOTLIGHTS;

pub(crate) const SHADOW_MAP_SIZE: u32 = 4096;
pub(crate) const LOCAL_SHADOW_MAP_SIZE: u32 = 2048;
pub(crate) const LOCAL_SHADOW_MATRIX_BUFFER_SIZE: u64 =
    (MAX_LOCAL_SHADOW_SPOTLIGHTS * std::mem::size_of::<[[f32; 4]; 4]>()) as u64;

pub(crate) struct SceneColorTargets {
    pub(crate) scene_color_texture: wgpu::Texture,
    pub(crate) scene_color_view: wgpu::TextureView,
    pub(crate) scene_color_sampler: wgpu::Sampler,
    pub(crate) scene_color_bind_group: wgpu::BindGroup,
    pub(crate) hdr_output_texture: wgpu::Texture,
    pub(crate) hdr_output_view: wgpu::TextureView,
    pub(crate) postprocess_sampler: wgpu::Sampler,
    pub(crate) postprocess_bind_group: wgpu::BindGroup,
    pub(crate) temporal_history_texture: wgpu::Texture,
    pub(crate) temporal_history_view: wgpu::TextureView,
}

impl SceneColorTargets {
    pub(crate) fn new(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> Self {
        let (temporal_history_texture, temporal_history_view) = create_scene_color_texture(
            device,
            width,
            height,
            format,
            wgpu::TextureUsages::COPY_DST,
        );
        let (scene_color_texture, scene_color_view) = create_scene_color_texture(
            device,
            width,
            height,
            format,
            wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
        );
        let (scene_color_sampler, scene_color_bind_group) = create_scene_color_bind_group(
            device,
            layout,
            &scene_color_view,
            &temporal_history_view,
        );
        let (hdr_output_texture, hdr_output_view) = create_scene_color_texture(
            device,
            width,
            height,
            format,
            wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC,
        );
        let (postprocess_sampler, postprocess_bind_group) =
            create_scene_color_bind_group(device, layout, &hdr_output_view, &temporal_history_view);

        Self {
            scene_color_texture,
            scene_color_view,
            scene_color_sampler,
            scene_color_bind_group,
            hdr_output_texture,
            hdr_output_view,
            postprocess_sampler,
            postprocess_bind_group,
            temporal_history_texture,
            temporal_history_view,
        }
    }
}

pub(crate) fn scaled_render_dimension(dimension: u32, scale: f32) -> u32 {
    ((dimension as f32 * scale).round() as u32).max(1)
}

pub(crate) fn supported_msaa_sample_counts(adapter: &wgpu::Adapter) -> Vec<u32> {
    let hdr_flags = adapter.get_texture_format_features(HDR_FORMAT).flags;
    let depth_flags = adapter.get_texture_format_features(DEPTH_FORMAT).flags;
    supported_msaa_sample_counts_for_flags(hdr_flags, depth_flags)
}

pub(crate) fn supported_msaa_sample_counts_for_flags(
    hdr_flags: wgpu::TextureFormatFeatureFlags,
    depth_flags: wgpu::TextureFormatFeatureFlags,
) -> Vec<u32> {
    [1, 2, 4, 8]
        .into_iter()
        .filter(|&count| {
            count == 1
                || (hdr_flags.sample_count_supported(count)
                    && hdr_flags.contains(wgpu::TextureFormatFeatureFlags::MULTISAMPLE_RESOLVE)
                    && depth_flags.sample_count_supported(count))
        })
        .collect()
}

pub(crate) fn default_msaa_sample_count(supported: &[u32]) -> u32 {
    [4, 2, 1]
        .into_iter()
        .find(|count| supported.contains(count))
        .unwrap_or(1)
}

pub(crate) fn select_surface_format(
    caps: &wgpu::SurfaceCapabilities,
) -> Result<wgpu::TextureFormat, String> {
    caps.formats
        .iter()
        .copied()
        .find(|format| format.is_srgb())
        .or_else(|| caps.formats.first().copied())
        .ok_or_else(|| "The GPU surface reports no supported texture formats".to_owned())
}

pub(crate) fn select_alpha_mode(
    caps: &wgpu::SurfaceCapabilities,
) -> Result<wgpu::CompositeAlphaMode, String> {
    caps.alpha_modes
        .first()
        .copied()
        .ok_or_else(|| "The GPU surface reports no supported alpha modes".to_owned())
}

pub(crate) fn select_present_mode(
    caps: &wgpu::SurfaceCapabilities,
) -> Result<wgpu::PresentMode, String> {
    [wgpu::PresentMode::Mailbox, wgpu::PresentMode::Fifo]
        .into_iter()
        .find(|mode| caps.present_modes.contains(mode))
        .or_else(|| caps.present_modes.first().copied())
        .ok_or_else(|| "The GPU surface reports no supported present modes".to_owned())
}

pub(crate) fn create_depth_view(
    device: &wgpu::Device,
    w: u32,
    h: u32,
    sample_count: u32,
) -> wgpu::TextureView {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("depth"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    texture.create_view(&Default::default())
}

pub(crate) fn create_scene_color_texture(
    device: &wgpu::Device,
    w: u32,
    h: u32,
    format: wgpu::TextureFormat,
    copy_usage: wgpu::TextureUsages,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("scene color snapshot"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | copy_usage,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

pub(crate) fn create_scene_color_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    view: &wgpu::TextureView,
    history_view: &wgpu::TextureView,
) -> (wgpu::Sampler, wgpu::BindGroup) {
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("scene color sampler"),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("scene color bind group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(&sampler),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(history_view),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::Sampler(&sampler),
            },
        ],
    });
    (sampler, bind_group)
}

pub(crate) fn create_msaa_color_view(
    device: &wgpu::Device,
    w: u32,
    h: u32,
    format: wgpu::TextureFormat,
    sample_count: u32,
) -> Option<wgpu::TextureView> {
    if sample_count == 1 {
        return None;
    }
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("msaa_color"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    Some(texture.create_view(&Default::default()))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn create_shared_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    camera_buffer: &wgpu::Buffer,
    light_buffer: &wgpu::Buffer,
    skin_buffer: &wgpu::Buffer,
    morph_delta_buffer: &wgpu::Buffer,
    morph_weight_buffer: &wgpu::Buffer,
    instance_buffer: &wgpu::Buffer,
    shadow_matrix_buffer: &wgpu::Buffer,
    shadow_view: &wgpu::TextureView,
    spot_shadow_matrix_buffer: &wgpu::Buffer,
    spot_shadow_view: &wgpu::TextureView,
    shadow_sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("shared bind group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: camera_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: light_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: skin_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: shadow_matrix_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(shadow_view),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::Sampler(shadow_sampler),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: spot_shadow_matrix_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 7,
                resource: wgpu::BindingResource::TextureView(spot_shadow_view),
            },
            wgpu::BindGroupEntry {
                binding: 8,
                resource: morph_delta_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 9,
                resource: morph_weight_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 10,
                resource: instance_buffer.as_entire_binding(),
            },
        ],
    })
}

pub(crate) fn create_shadow_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    skin_buffer: &wgpu::Buffer,
    morph_delta_buffer: &wgpu::Buffer,
    morph_weight_buffer: &wgpu::Buffer,
    instance_buffer: &wgpu::Buffer,
    shadow_matrix_buffer: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("shadow shared bind group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 2,
                resource: skin_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: shadow_matrix_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 8,
                resource: morph_delta_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 9,
                resource: morph_weight_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 10,
                resource: instance_buffer.as_entire_binding(),
            },
        ],
    })
}

pub(crate) fn create_shadow_view(
    device: &wgpu::Device,
    label: &'static str,
    size: u32,
) -> wgpu::TextureView {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

pub(crate) fn create_local_shadow_views(
    device: &wgpu::Device,
) -> (
    wgpu::Texture,
    wgpu::TextureView,
    [wgpu::TextureView; MAX_LOCAL_SHADOW_SPOTLIGHTS],
) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("local spotlight shadow map array"),
        size: wgpu::Extent3d {
            width: LOCAL_SHADOW_MAP_SIZE,
            height: LOCAL_SHADOW_MAP_SIZE,
            depth_or_array_layers: MAX_LOCAL_SHADOW_SPOTLIGHTS as u32,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let sample_view = texture.create_view(&wgpu::TextureViewDescriptor {
        label: Some("local spotlight shadow map array view"),
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    });
    let render_views = std::array::from_fn(|layer| {
        texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some("local spotlight shadow layer view"),
            dimension: Some(wgpu::TextureViewDimension::D2),
            base_array_layer: layer as u32,
            array_layer_count: Some(1),
            ..Default::default()
        })
    });
    (texture, sample_view, render_views)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_scale_reduces_internal_resolution_and_keeps_small_sizes_valid() {
        assert_eq!(scaled_render_dimension(1680, 1.0), 1680);
        assert_eq!(scaled_render_dimension(1680, 0.75), 1260);
        assert_eq!(scaled_render_dimension(1, 0.5), 1);
    }

    #[test]
    fn msaa_modes_require_color_resolve_and_depth_support() {
        let hdr_flags = wgpu::TextureFormatFeatureFlags::MULTISAMPLE_RESOLVE
            | wgpu::TextureFormatFeatureFlags::MULTISAMPLE_X2
            | wgpu::TextureFormatFeatureFlags::MULTISAMPLE_X4;
        let depth_flags = wgpu::TextureFormatFeatureFlags::MULTISAMPLE_X2
            | wgpu::TextureFormatFeatureFlags::MULTISAMPLE_X4
            | wgpu::TextureFormatFeatureFlags::MULTISAMPLE_X8;

        assert_eq!(
            supported_msaa_sample_counts_for_flags(hdr_flags, depth_flags),
            [1, 2, 4]
        );
        assert_eq!(
            supported_msaa_sample_counts_for_flags(
                wgpu::TextureFormatFeatureFlags::MULTISAMPLE_X4,
                depth_flags,
            ),
            [1]
        );
    }

    #[test]
    fn default_msaa_prefers_four_samples_and_never_exceeds_it() {
        assert_eq!(default_msaa_sample_count(&[1, 2, 4, 8]), 4);
        assert_eq!(default_msaa_sample_count(&[1, 2]), 2);
        assert_eq!(default_msaa_sample_count(&[1]), 1);
    }

    #[test]
    fn surface_format_selection_requires_a_capability() {
        let capabilities = wgpu::SurfaceCapabilities {
            formats: vec![wgpu::TextureFormat::Bgra8UnormSrgb],
            present_modes: vec![wgpu::PresentMode::Fifo],
            alpha_modes: vec![wgpu::CompositeAlphaMode::Opaque],
            usages: wgpu::TextureUsages::RENDER_ATTACHMENT,
        };

        assert_eq!(
            select_surface_format(&capabilities).unwrap(),
            wgpu::TextureFormat::Bgra8UnormSrgb
        );
        assert_eq!(
            select_present_mode(&capabilities).unwrap(),
            wgpu::PresentMode::Fifo
        );
        assert_eq!(
            select_alpha_mode(&capabilities).unwrap(),
            wgpu::CompositeAlphaMode::Opaque
        );

        let empty = wgpu::SurfaceCapabilities {
            formats: vec![],
            present_modes: vec![],
            alpha_modes: vec![],
            usages: wgpu::TextureUsages::RENDER_ATTACHMENT,
        };
        assert!(select_surface_format(&empty).is_err());
        assert!(select_present_mode(&empty).is_err());
        assert!(select_alpha_mode(&empty).is_err());
    }
}
