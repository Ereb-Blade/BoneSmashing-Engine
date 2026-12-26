use super::*;

#[repr(C)]
#[derive(Copy, Clone, Debug, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct PostFxUniform {
    pub(super) arguments: [f32; 4],
    pub(super) flags: [u32; 4],
    pub(super) exposure: [f32; 4],
    pub(super) timing: [f32; 4],
}

impl PostFxUniform {
    pub(super) fn from_settings(
        settings: RendererSettings,
        ssao_available: bool,
        delta_seconds: f32,
    ) -> Self {
        Self {
            arguments: [
                settings.bloom_threshold,
                settings.bloom_intensity,
                settings.ssao_radius,
                settings.ssao_strength,
            ],
            flags: [
                u32::from(settings.bloom_enabled),
                u32::from(settings.ssao_enabled && ssao_available),
                u32::from(settings.auto_exposure_enabled),
                0,
            ],
            exposure: [0.18, 5.0, 0.25, 8.0],
            timing: [delta_seconds.clamp(0.0, 0.1), 0.0, 0.0, 0.0],
        }
    }
}

pub(super) struct PostFxTargets {
    _bloom_a_texture: wgpu::Texture,
    pub(super) bloom_a_view: wgpu::TextureView,
    _bloom_b_texture: wgpu::Texture,
    pub(super) bloom_b_view: wgpu::TextureView,
    _ssao_texture: wgpu::Texture,
    pub(super) ssao_view: wgpu::TextureView,
    _ssao_blur_texture: wgpu::Texture,
    pub(super) ssao_blur_view: wgpu::TextureView,
    _exposure_textures: [wgpu::Texture; 2],
    pub(super) exposure_views: [wgpu::TextureView; 2],
    pub(super) exposure_index: usize,
}

impl PostFxTargets {
    pub(super) fn new(device: &wgpu::Device, width: u32, height: u32) -> Self {
        let bloom_width = (width / 2).max(1);
        let bloom_height = (height / 2).max(1);
        let (bloom_a_texture, bloom_a_view) = create_post_effect_texture(
            device,
            "bloom extract and vertical blur",
            bloom_width,
            bloom_height,
            HDR_FORMAT,
        );
        let (bloom_b_texture, bloom_b_view) = create_post_effect_texture(
            device,
            "bloom horizontal blur",
            bloom_width,
            bloom_height,
            HDR_FORMAT,
        );
        let (ssao_texture, ssao_view) = create_post_effect_texture(
            device,
            "screen-space ambient occlusion",
            bloom_width,
            bloom_height,
            wgpu::TextureFormat::Rgba8Unorm,
        );
        let (ssao_blur_texture, ssao_blur_view) = create_post_effect_texture(
            device,
            "filtered screen-space ambient occlusion",
            bloom_width,
            bloom_height,
            wgpu::TextureFormat::Rgba8Unorm,
        );
        let (exposure_a_texture, exposure_a_view) =
            create_post_effect_texture(device, "exposure history", 1, 1, HDR_FORMAT);
        let (exposure_b_texture, exposure_b_view) =
            create_post_effect_texture(device, "exposure result", 1, 1, HDR_FORMAT);
        Self {
            _bloom_a_texture: bloom_a_texture,
            bloom_a_view,
            _bloom_b_texture: bloom_b_texture,
            bloom_b_view,
            _ssao_texture: ssao_texture,
            ssao_view,
            _ssao_blur_texture: ssao_blur_texture,
            ssao_blur_view,
            _exposure_textures: [exposure_a_texture, exposure_b_texture],
            exposure_views: [exposure_a_view, exposure_b_view],
            exposure_index: 0,
        }
    }
}

fn create_post_effect_texture(
    device: &wgpu::Device,
    label: &'static str,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

pub(super) fn create_post_fx_sampler(device: &wgpu::Device) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("post effect sampler"),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        address_mode_w: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::FilterMode::Nearest,
        ..Default::default()
    })
}

impl Renderer {
    fn post_fx_bind_group(
        &self,
        scene: &wgpu::TextureView,
        bloom: &wgpu::TextureView,
        ssao: &wgpu::TextureView,
        exposure: &wgpu::TextureView,
        depth: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("post effect bind group"),
            layout: &self.postprocess_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(scene),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.post_fx_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&self._temporal_history_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&self.post_fx_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: self.post_fx_uniform_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(scene),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(bloom),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::TextureView(ssao),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::TextureView(exposure),
                },
                wgpu::BindGroupEntry {
                    binding: 9,
                    resource: wgpu::BindingResource::Sampler(&self.post_fx_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 10,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
            ],
        })
    }

    fn depth_for_post_fx(&self) -> &wgpu::TextureView {
        if self.settings.msaa_samples == 1 {
            &self.depth_view
        } else {
            // The final composite only needs a valid non-multisampled depth
            // binding (SSAO is skipped while MSAA is enabled).
            &self.shadow_view
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_fullscreen_pass(
        encoder: &mut wgpu::CommandEncoder,
        label: &'static str,
        pipeline: &wgpu::RenderPipeline,
        target: &wgpu::TextureView,
        shared: &wgpu::BindGroup,
        texture: &wgpu::BindGroup,
        environment: &wgpu::BindGroup,
        scene_color: &wgpu::BindGroup,
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(label),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, shared, &[]);
        pass.set_bind_group(1, texture, &[]);
        pass.set_bind_group(2, environment, &[]);
        pass.set_bind_group(3, scene_color, &[]);
        pass.draw(0..3, 0..1);
    }

    pub(super) fn encode_post_process(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        capture_gpu_frame: bool,
    ) {
        if capture_gpu_frame && let Some(profiler) = self.gpu_timestamp_profiler.as_ref() {
            profiler.write_timestamp(encoder, GPU_TIMESTAMP_POSTPROCESS_START);
        }

        let ssao_active = self.settings.ssao_enabled && self.settings.msaa_samples == 1;
        let shared = &self.shared_bind_group;
        let texture = &self.materials[0].bind_group;
        let environment = &self.environment_bind_group;
        let depth = if ssao_active {
            &self.depth_view
        } else {
            &self.shadow_view
        };

        if ssao_active {
            let bind_group = self.post_fx_bind_group(
                &self.hdr_output_view,
                &self.post_fx_targets.bloom_a_view,
                &self.post_fx_targets.bloom_b_view,
                &self.post_fx_targets.exposure_views[self.post_fx_targets.exposure_index],
                depth,
            );
            Self::encode_fullscreen_pass(
                encoder,
                "SSAO pass",
                &self.ssao_pipeline,
                &self.post_fx_targets.ssao_view,
                shared,
                texture,
                environment,
                &bind_group,
            );
            let blur_bind_group = self.post_fx_bind_group(
                &self.hdr_output_view,
                &self.post_fx_targets.bloom_a_view,
                &self.post_fx_targets.ssao_view,
                &self.post_fx_targets.exposure_views[self.post_fx_targets.exposure_index],
                depth,
            );
            Self::encode_fullscreen_pass(
                encoder,
                "SSAO depth-aware blur pass",
                &self.ssao_blur_pipeline,
                &self.post_fx_targets.ssao_blur_view,
                shared,
                texture,
                environment,
                &blur_bind_group,
            );
        }

        if self.settings.bloom_enabled {
            let extract_bind_group = self.post_fx_bind_group(
                &self.hdr_output_view,
                &self.post_fx_targets.bloom_b_view,
                &self.post_fx_targets.ssao_view,
                &self.post_fx_targets.exposure_views[self.post_fx_targets.exposure_index],
                depth,
            );
            Self::encode_fullscreen_pass(
                encoder,
                "bloom extract pass",
                &self.bloom_extract_pipeline,
                &self.post_fx_targets.bloom_a_view,
                shared,
                texture,
                environment,
                &extract_bind_group,
            );

            let horizontal_bind_group = self.post_fx_bind_group(
                &self.hdr_output_view,
                &self.post_fx_targets.bloom_a_view,
                &self.post_fx_targets.ssao_view,
                &self.post_fx_targets.exposure_views[self.post_fx_targets.exposure_index],
                depth,
            );
            Self::encode_fullscreen_pass(
                encoder,
                "bloom horizontal blur pass",
                &self.bloom_blur_horizontal_pipeline,
                &self.post_fx_targets.bloom_b_view,
                shared,
                texture,
                environment,
                &horizontal_bind_group,
            );

            let vertical_bind_group = self.post_fx_bind_group(
                &self.hdr_output_view,
                &self.post_fx_targets.bloom_b_view,
                &self.post_fx_targets.ssao_view,
                &self.post_fx_targets.exposure_views[self.post_fx_targets.exposure_index],
                depth,
            );
            Self::encode_fullscreen_pass(
                encoder,
                "bloom vertical blur pass",
                &self.bloom_blur_vertical_pipeline,
                &self.post_fx_targets.bloom_a_view,
                shared,
                texture,
                environment,
                &vertical_bind_group,
            );
        }

        if self.settings.auto_exposure_enabled {
            let previous_index = self.post_fx_targets.exposure_index;
            let next_index = 1 - previous_index;
            let exposure_bind_group = self.post_fx_bind_group(
                &self.hdr_output_view,
                &self.post_fx_targets.bloom_a_view,
                &self.post_fx_targets.ssao_view,
                &self.post_fx_targets.exposure_views[previous_index],
                depth,
            );
            Self::encode_fullscreen_pass(
                encoder,
                "auto exposure pass",
                &self.auto_exposure_pipeline,
                &self.post_fx_targets.exposure_views[next_index],
                shared,
                texture,
                environment,
                &exposure_bind_group,
            );
            self.post_fx_targets.exposure_index = next_index;
        }

        let final_bind_group = self.post_fx_bind_group(
            &self.hdr_output_view,
            &self.post_fx_targets.bloom_a_view,
            &self.post_fx_targets.ssao_blur_view,
            &self.post_fx_targets.exposure_views[self.post_fx_targets.exposure_index],
            self.depth_for_post_fx(),
        );
        Self::encode_fullscreen_pass(
            encoder,
            "HDR tone mapping pass",
            &self.postprocess_pipeline,
            output,
            shared,
            texture,
            environment,
            &final_bind_group,
        );

        if self.settings.temporal_upscaling {
            encoder.copy_texture_to_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self._hdr_output_texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyTextureInfo {
                    texture: &self._temporal_history_texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::Extent3d {
                    width: scaled_render_dimension(self.config.width, self.settings.render_scale),
                    height: scaled_render_dimension(self.config.height, self.settings.render_scale),
                    depth_or_array_layers: 1,
                },
            );
        }
        if capture_gpu_frame && let Some(profiler) = self.gpu_timestamp_profiler.as_ref() {
            profiler.write_timestamp(encoder, GPU_TIMESTAMP_POSTPROCESS_END);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn post_fx_uniform_maps_settings_and_disables_ssao_without_single_sample_depth() {
        let settings = RendererSettings {
            bloom_enabled: false,
            bloom_threshold: 1.5,
            bloom_intensity: 0.25,
            ssao_enabled: true,
            ssao_radius: 1.25,
            ssao_strength: 0.5,
            auto_exposure_enabled: false,
            ..RendererSettings::default()
        };

        let uniform = PostFxUniform::from_settings(settings, false, 0.016);

        assert_eq!(uniform.arguments, [1.5, 0.25, 1.25, 0.5]);
        assert_eq!(uniform.flags, [0, 0, 0, 0]);
        assert_eq!(uniform.timing[0], 0.016);

        let uniform = PostFxUniform::from_settings(settings, true, 0.016);
        assert_eq!(uniform.flags[1], 1);
    }

    #[test]
    fn post_fx_uniform_keeps_auto_exposure_and_bloom_flags() {
        let settings = RendererSettings {
            bloom_enabled: true,
            ssao_enabled: false,
            auto_exposure_enabled: true,
            ..RendererSettings::default()
        };

        let uniform = PostFxUniform::from_settings(settings, true, 0.016);

        assert_eq!(uniform.flags, [1, 0, 1, 0]);
        assert_eq!(uniform.exposure[0], 0.18);
        assert!(uniform.exposure[1] > 0.0);
        assert!(uniform.exposure[2] < uniform.exposure[3]);
    }
}
