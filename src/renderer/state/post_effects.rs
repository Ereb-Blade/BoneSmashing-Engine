use super::*;

pub(super) const BLOOM_MIP_COUNT: usize = 5;

#[repr(C)]
#[derive(Copy, Clone, Debug, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct PostFxUniform {
    pub(super) arguments: [f32; 4],
    pub(super) flags: [u32; 4],
    pub(super) exposure: [f32; 4],
    pub(super) timing: [f32; 4],
    pub(super) bloom: [f32; 4],
}

impl PostFxUniform {
    pub(super) fn from_settings(settings: RendererSettings, delta_seconds: f32) -> Self {
        Self {
            arguments: [
                settings.bloom_threshold,
                settings.bloom_intensity,
                settings.ssao_radius,
                settings.ssao_strength,
            ],
            flags: [
                u32::from(settings.bloom_enabled),
                u32::from(settings.ssao_enabled),
                u32::from(settings.auto_exposure_enabled),
                0,
            ],
            exposure: [0.18, 5.0, 0.25, 8.0],
            timing: [delta_seconds.clamp(0.0, 0.1), 0.0, 0.0, 0.0],
            bloom: [settings.bloom_knee, 0.0, 0.0, 0.0],
        }
    }
}

pub(super) struct PostFxTargets {
    _bloom_textures: Vec<wgpu::Texture>,
    pub(super) bloom_views: Vec<wgpu::TextureView>,
    _ssao_texture: wgpu::Texture,
    pub(super) ssao_view: wgpu::TextureView,
    _ssao_blur_texture: wgpu::Texture,
    pub(super) ssao_blur_view: wgpu::TextureView,
    _ssao_depth_texture: wgpu::Texture,
    pub(super) ssao_depth_view: wgpu::TextureView,
    _exposure_textures: [wgpu::Texture; 2],
    pub(super) exposure_views: [wgpu::TextureView; 2],
    pub(super) exposure_index: usize,
}

pub(super) struct PostFxBindGroups {
    pub(super) ssao: wgpu::BindGroup,
    pub(super) ssao_blur: wgpu::BindGroup,
    pub(super) bloom_prefilter: wgpu::BindGroup,
    pub(super) bloom_downsample: Vec<wgpu::BindGroup>,
    pub(super) bloom_upsample: Vec<wgpu::BindGroup>,
    pub(super) auto_exposure: [wgpu::BindGroup; 2],
    pub(super) final_composite: [wgpu::BindGroup; 2],
}

impl PostFxTargets {
    pub(super) fn new(device: &wgpu::Device, queue: &wgpu::Queue, width: u32, height: u32) -> Self {
        let half_width = (width / 2).max(1);
        let half_height = (height / 2).max(1);
        let mut bloom_textures = Vec::with_capacity(BLOOM_MIP_COUNT);
        let mut bloom_views = Vec::with_capacity(BLOOM_MIP_COUNT);
        for index in 0..BLOOM_MIP_COUNT {
            let mip_width = (width >> (index + 1)).max(1);
            let mip_height = (height >> (index + 1)).max(1);
            let (texture, view) =
                create_post_effect_texture(device, "bloom mip", mip_width, mip_height, HDR_FORMAT);
            bloom_textures.push(texture);
            bloom_views.push(view);
        }
        let (ssao_texture, ssao_view) = create_post_effect_texture(
            device,
            "screen-space ambient occlusion",
            half_width,
            half_height,
            wgpu::TextureFormat::Rgba8Unorm,
        );
        let (ssao_blur_texture, ssao_blur_view) = create_post_effect_texture(
            device,
            "filtered screen-space ambient occlusion",
            half_width,
            half_height,
            wgpu::TextureFormat::Rgba8Unorm,
        );
        let (ssao_depth_texture, ssao_depth_view) =
            create_ssao_depth_texture(device, width, height);
        let (exposure_a_texture, exposure_a_view) =
            create_post_effect_texture(device, "exposure history", 1, 1, HDR_FORMAT);
        let (exposure_b_texture, exposure_b_view) =
            create_post_effect_texture(device, "exposure result", 1, 1, HDR_FORMAT);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("initialize exposure textures"),
        });
        for view in [&exposure_a_view, &exposure_b_view] {
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("initialize exposure texture"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
        }
        queue.submit(Some(encoder.finish()));
        Self {
            _bloom_textures: bloom_textures,
            bloom_views,
            _ssao_texture: ssao_texture,
            ssao_view,
            _ssao_blur_texture: ssao_blur_texture,
            ssao_blur_view,
            _ssao_depth_texture: ssao_depth_texture,
            ssao_depth_view,
            _exposure_textures: [exposure_a_texture, exposure_b_texture],
            exposure_views: [exposure_a_view, exposure_b_view],
            exposure_index: 0,
        }
    }
}

fn create_ssao_depth_texture(
    device: &wgpu::Device,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("SSAO single-sample scene depth"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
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

    fn build_post_fx_bind_groups(&self) -> PostFxBindGroups {
        let scene = &self.hdr_output_view;
        let bloom = &self.post_fx_targets.bloom_views;
        let ssao_blur_view = &self.post_fx_targets.ssao_blur_view;
        let exposure = &self.post_fx_targets.exposure_views;
        let depth = if self.settings.msaa_samples == 1 {
            &self.depth_view
        } else {
            &self.post_fx_targets.ssao_depth_view
        };
        let ssao = self.post_fx_bind_group(scene, &bloom[0], ssao_blur_view, &exposure[0], depth);
        let ssao_blur_group = self.post_fx_bind_group(
            scene,
            &bloom[0],
            &self.post_fx_targets.ssao_view,
            &exposure[0],
            depth,
        );
        let bloom_prefilter =
            self.post_fx_bind_group(scene, &bloom[1], ssao_blur_view, &exposure[0], depth);
        let bloom_downsample = (1..BLOOM_MIP_COUNT)
            .map(|index| {
                self.post_fx_bind_group(
                    scene,
                    &bloom[index - 1],
                    ssao_blur_view,
                    &exposure[0],
                    depth,
                )
            })
            .collect();
        let bloom_upsample = (0..BLOOM_MIP_COUNT - 1)
            .map(|index| {
                self.post_fx_bind_group(
                    scene,
                    &bloom[index + 1],
                    ssao_blur_view,
                    &exposure[0],
                    depth,
                )
            })
            .collect();
        let auto_exposure = std::array::from_fn(|index| {
            self.post_fx_bind_group(scene, &bloom[0], ssao_blur_view, &exposure[index], depth)
        });
        let final_composite = std::array::from_fn(|index| {
            self.post_fx_bind_group(scene, &bloom[0], ssao_blur_view, &exposure[index], depth)
        });
        PostFxBindGroups {
            ssao,
            ssao_blur: ssao_blur_group,
            bloom_prefilter,
            bloom_downsample,
            bloom_upsample,
            auto_exposure,
            final_composite,
        }
    }

    fn ensure_post_fx_bind_groups(&mut self) {
        if self.post_fx_bind_groups.is_none() {
            let groups = self.build_post_fx_bind_groups();
            self.post_fx_bind_groups = Some(groups);
        }
    }

    fn encode_ssao_depth_prepass(&self, encoder: &mut wgpu::CommandEncoder) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("SSAO depth prepass"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.post_fx_targets.ssao_depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(&self.ssao_depth_pipeline);
        pass.set_bind_group(0, &self.shared_bind_group, &[]);
        pass.set_bind_group(2, &self.environment_bind_group, &[]);
        pass.set_vertex_buffer(1, self.instance_buffer.slice(..));
        for (mesh_id, material_id, range, transparent, lod) in &self.draw_batches {
            if *transparent {
                continue;
            }
            let (Some(mesh), Some(material)) = (
                self.meshes.get(mesh_id.0),
                self.materials.get(material_id.0),
            ) else {
                continue;
            };
            pass.set_bind_group(1, &material.bind_group, &[]);
            pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
            pass.set_vertex_buffer(2, mesh.skin_buffer.slice(..));
            pass.set_vertex_buffer(3, mesh.tangent_buffer.slice(..));
            pass.set_vertex_buffer(4, mesh.uv_sets_buffer.slice(..));
            pass.set_index_buffer(
                mesh.lod_index_buffer(*lod).slice(..),
                wgpu::IndexFormat::Uint32,
            );
            pass.draw_indexed(0..mesh.lod_index_count(*lod), 0, range.clone());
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
        preserve_target: bool,
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(label),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: if preserve_target {
                        wgpu::LoadOp::Load
                    } else {
                        wgpu::LoadOp::Clear(wgpu::Color::BLACK)
                    },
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

        let ssao_active = self.settings.ssao_enabled;
        let needs_depth_prepass =
            self.settings.msaa_samples > 1 && (ssao_active || self.settings.temporal_upscaling);
        if needs_depth_prepass {
            self.encode_ssao_depth_prepass(encoder);
        }
        self.ensure_post_fx_bind_groups();
        let groups = self
            .post_fx_bind_groups
            .as_ref()
            .expect("post effect bind groups were just ensured");

        let previous_exposure_index = self.post_fx_targets.exposure_index;
        let final_exposure_index = if self.settings.auto_exposure_enabled {
            1 - previous_exposure_index
        } else {
            previous_exposure_index
        };
        let shared = &self.shared_bind_group;
        let texture = &self.materials[0].bind_group;
        let environment = &self.environment_bind_group;

        if ssao_active {
            Self::encode_fullscreen_pass(
                encoder,
                "SSAO pass",
                &self.ssao_pipeline,
                &self.post_fx_targets.ssao_view,
                shared,
                texture,
                environment,
                &groups.ssao,
                false,
            );
            Self::encode_fullscreen_pass(
                encoder,
                "SSAO depth-aware blur pass",
                &self.ssao_blur_pipeline,
                &self.post_fx_targets.ssao_blur_view,
                shared,
                texture,
                environment,
                &groups.ssao_blur,
                false,
            );
        }

        if self.settings.bloom_enabled {
            Self::encode_fullscreen_pass(
                encoder,
                "bloom prefilter pass",
                &self.bloom_prefilter_pipeline,
                &self.post_fx_targets.bloom_views[0],
                shared,
                texture,
                environment,
                &groups.bloom_prefilter,
                false,
            );
            for index in 1..BLOOM_MIP_COUNT {
                Self::encode_fullscreen_pass(
                    encoder,
                    "bloom downsample pass",
                    &self.bloom_downsample_pipeline,
                    &self.post_fx_targets.bloom_views[index],
                    shared,
                    texture,
                    environment,
                    &groups.bloom_downsample[index - 1],
                    false,
                );
            }
            for index in (0..BLOOM_MIP_COUNT - 1).rev() {
                Self::encode_fullscreen_pass(
                    encoder,
                    "bloom upsample pass",
                    &self.bloom_upsample_pipeline,
                    &self.post_fx_targets.bloom_views[index],
                    shared,
                    texture,
                    environment,
                    &groups.bloom_upsample[index],
                    true,
                );
            }
        }

        if self.settings.auto_exposure_enabled {
            Self::encode_fullscreen_pass(
                encoder,
                "auto exposure pass",
                &self.auto_exposure_pipeline,
                &self.post_fx_targets.exposure_views[final_exposure_index],
                shared,
                texture,
                environment,
                &groups.auto_exposure[previous_exposure_index],
                false,
            );
        }

        Self::encode_fullscreen_pass(
            encoder,
            "HDR tone mapping pass",
            &self.postprocess_pipeline,
            output,
            shared,
            texture,
            environment,
            &groups.final_composite[final_exposure_index],
            false,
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
        self.post_fx_targets.exposure_index = final_exposure_index;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn post_fx_uniform_maps_effect_settings() {
        let settings = RendererSettings {
            bloom_enabled: false,
            bloom_threshold: 1.5,
            bloom_intensity: 0.25,
            ssao_enabled: true,
            ssao_radius: 1.25,
            ssao_strength: 0.5,
            auto_exposure_enabled: false,
            bloom_knee: 0.35,
            ..RendererSettings::default()
        };

        let uniform = PostFxUniform::from_settings(settings, 0.016);

        assert_eq!(uniform.arguments, [1.5, 0.25, 1.25, 0.5]);
        assert_eq!(uniform.flags, [0, 1, 0, 0]);
        assert_eq!(uniform.timing[0], 0.016);
        assert_eq!(uniform.bloom[0], 0.35);
    }

    #[test]
    fn post_fx_uniform_keeps_auto_exposure_and_bloom_flags() {
        let settings = RendererSettings {
            bloom_enabled: true,
            ssao_enabled: false,
            auto_exposure_enabled: true,
            ..RendererSettings::default()
        };

        let uniform = PostFxUniform::from_settings(settings, 0.016);

        assert_eq!(uniform.flags, [1, 0, 1, 0]);
        assert_eq!(uniform.exposure[0], 0.18);
        assert!(uniform.exposure[1] > 0.0);
        assert!(uniform.exposure[2] < uniform.exposure[3]);
    }
}
