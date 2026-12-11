use super::*;
use crate::core::MESH_PLANE;

impl Renderer {
    pub(super) fn encode_scene_passes(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        shadow_matrix: Mat4,
        spot_shadow_matrices: [Option<Mat4>; MAX_LOCAL_SHADOW_SPOTLIGHTS],
        render_directional_shadow: bool,
        render_spot_shadows: [bool; MAX_LOCAL_SHADOW_SPOTLIGHTS],
        render_any_shadow: bool,
        capture_gpu_frame: bool,
    ) {
        if capture_gpu_frame {
            if let Some(profiler) = self.gpu_timestamp_profiler.as_ref() {
                profiler.write_timestamp(encoder, GPU_TIMESTAMP_SHADOW_START);
            }
        }
        if render_directional_shadow {
            self.queue.write_buffer(
                &self.shadow_matrix_buffer,
                0,
                bytemuck::bytes_of(&shadow_matrix.to_cols_array_2d()),
            );
            self.timings.draw_calls += self.encode_shadow_map_pass(
                encoder,
                &self.shadow_view,
                &self.shadow_shared_bind_group,
                "directional shadow pass",
            );
            self.cached_shadow_matrix = shadow_matrix;
            self.shadow_cache_valid = true;
        }
        for slot in 0..MAX_LOCAL_SHADOW_SPOTLIGHTS {
            if !render_spot_shadows[slot] {
                continue;
            }
            let spot_matrix = spot_shadow_matrices[slot]
                .expect("a spotlight shadow pass requires a valid matrix");
            let matrix_columns = spot_matrix.to_cols_array_2d();
            let matrix_bytes = bytemuck::bytes_of(&matrix_columns);
            self.queue.write_buffer(
                &self.spot_shadow_matrix_buffer,
                (slot * std::mem::size_of::<[[f32; 4]; 4]>()) as u64,
                matrix_bytes,
            );
            self.queue.write_buffer(
                &self.spot_shadow_render_matrix_buffers[slot],
                0,
                matrix_bytes,
            );
            self.timings.draw_calls += self.encode_shadow_map_pass(
                encoder,
                &self.spot_shadow_render_views[slot],
                &self.spot_shadow_render_bind_groups[slot],
                "spotlight shadow pass",
            );
            self.cached_spot_shadow_matrices[slot] = spot_matrix;
            self.spot_shadow_cache_valid[slot] = true;
        }
        if render_any_shadow {
            self.cached_shadow_instances.clear();
            self.cached_shadow_instances
                .extend_from_slice(&self.shadow_instances);
            self.cached_shadow_skin_matrices
                .clone_from(&self.skin_matrices);
            self.cached_shadow_morph_weights
                .clone_from(&self.morph_weights);
            self.cached_shadow_batches.clear();
            self.cached_shadow_batches
                .clone_from(&self.shadow_draw_batches);
            self.shadow_content_cache_valid = true;
        }

        if capture_gpu_frame {
            if let Some(profiler) = self.gpu_timestamp_profiler.as_ref() {
                profiler.write_timestamp(encoder, GPU_TIMESTAMP_SHADOW_END);
                profiler.write_timestamp(encoder, GPU_TIMESTAMP_OPAQUE_START);
            }
        }
        let multisampled = self.settings.msaa_samples > 1;
        {
            let (color_view, resolve_target) = if multisampled {
                (
                    self.msaa_view
                        .as_ref()
                        .expect("MSAA color target exists for multisampled rendering"),
                    Some(&self.scene_color_view),
                )
            } else {
                (&self.scene_color_view, None)
            };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("opaque scene pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: color_view,
                    resolve_target,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.05,
                            g: 0.05,
                            b: 0.1,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });

            pass.set_bind_group(0, &self.shared_bind_group, &[]);
            pass.set_bind_group(2, &self.environment_bind_group, &[]);
            pass.set_pipeline(&self.skybox_pipeline);
            pass.set_bind_group(1, &self.materials[0].bind_group, &[]);
            pass.draw(0..3, 0..1);
            pass.set_pipeline(&self.pipeline);
            pass.set_vertex_buffer(1, self.instance_buffer.slice(..));

            for (mesh_id, material_id, range, transparent, lod) in &self.draw_batches {
                if *transparent {
                    continue;
                }
                let mesh_opt = self.meshes.get(mesh_id.0);
                let mat_opt = self.materials.get(material_id.0);

                match (mesh_opt, mat_opt) {
                    (Some(mesh), Some(material)) => {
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
                    (None, _) => {
                        if self.missing_mesh_warnings.insert(*mesh_id) {
                            eprintln!(
                                "[ПРЕДУПРЕЖДЕНИЕ] Объект не отрисован: отсутствует MeshId({})!",
                                mesh_id.0
                            );
                        }
                    }
                    (_, None) => {
                        if self.missing_material_warnings.insert(*material_id) {
                            eprintln!(
                                "[ПРЕДУПРЕЖДЕНИЕ] Объект не отрисован: отсутствует MaterialId({})!",
                                material_id.0
                            );
                        }
                    }
                }
            }
        }

        if capture_gpu_frame {
            if let Some(profiler) = self.gpu_timestamp_profiler.as_ref() {
                profiler.write_timestamp(encoder, GPU_TIMESTAMP_OPAQUE_END);
            }
        }
        if !multisampled {
            encoder.copy_texture_to_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self._scene_color_texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyTextureInfo {
                    texture: &self._hdr_output_texture,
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
            profiler.write_timestamp(encoder, GPU_TIMESTAMP_TRANSPARENT_START);
        }
        {
            let (color_view, resolve_target) = if multisampled {
                (
                    self.msaa_view
                        .as_ref()
                        .expect("MSAA color target exists for multisampled rendering"),
                    Some(&self.hdr_output_view),
                )
            } else {
                (&self.hdr_output_view, None)
            };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("transparent scene pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: color_view,
                    resolve_target,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_bind_group(0, &self.shared_bind_group, &[]);
            pass.set_bind_group(2, &self.environment_bind_group, &[]);
            pass.set_vertex_buffer(1, self.instance_buffer.slice(..));

            for (mesh_id, material_id, range, transparent, lod) in &self.draw_batches {
                if !transparent {
                    continue;
                }
                let mesh_opt = self.meshes.get(mesh_id.0);
                let mat_opt = self.materials.get(material_id.0);

                match (mesh_opt, mat_opt) {
                    (Some(mesh), Some(material)) => {
                        if uses_glass_pipeline(material.params.transmission_factor) {
                            continue;
                        }
                        pass.set_pipeline(&self.transparent_pipeline);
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
                    (None, _) => {
                        if self.missing_mesh_warnings.insert(*mesh_id) {
                            eprintln!(
                                "[ПРЕДУПРЕЖДЕНИЕ] Объект не отрисован: отсутствует MeshId({})!",
                                mesh_id.0
                            );
                        }
                    }
                    (_, None) => {
                        if self.missing_material_warnings.insert(*material_id) {
                            eprintln!(
                                "[ПРЕДУПРЕЖДЕНИЕ] Объект не отрисован: отсутствует MaterialId({})!",
                                material_id.0
                            );
                        }
                    }
                }
            }
        }
        if capture_gpu_frame && let Some(profiler) = self.gpu_timestamp_profiler.as_ref() {
            profiler.write_timestamp(encoder, GPU_TIMESTAMP_TRANSPARENT_END);
            profiler.write_timestamp(encoder, GPU_TIMESTAMP_GLASS_START);
        }

        let has_glass = self
            .draw_batches
            .iter()
            .any(|(_, material_id, _, transparent, _)| {
                *transparent
                    && self.materials.get(material_id.0).is_some_and(|material| {
                        uses_glass_pipeline(material.params.transmission_factor)
                    })
            });
        if has_glass {
            // Glass must sample the opaque scene plus alpha-blended cabin geometry.
            encoder.copy_texture_to_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self._hdr_output_texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyTextureInfo {
                    texture: &self._scene_color_texture,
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

            let (color_view, resolve_target) = if multisampled {
                (
                    self.msaa_view
                        .as_ref()
                        .expect("MSAA color target exists for multisampled rendering"),
                    Some(&self.hdr_output_view),
                )
            } else {
                (&self.hdr_output_view, None)
            };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("glass refraction pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: color_view,
                    resolve_target,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_bind_group(0, &self.shared_bind_group, &[]);
            pass.set_bind_group(2, &self.environment_bind_group, &[]);
            pass.set_bind_group(3, &self.scene_color_bind_group, &[]);
            pass.set_pipeline(&self.glass_pipeline);
            pass.set_vertex_buffer(1, self.instance_buffer.slice(..));

            for (mesh_id, material_id, range, transparent, lod) in &self.draw_batches {
                if !transparent {
                    continue;
                }
                let (Some(mesh), Some(material)) = (
                    self.meshes.get(mesh_id.0),
                    self.materials.get(material_id.0),
                ) else {
                    continue;
                };
                if !uses_glass_pipeline(material.params.transmission_factor) {
                    continue;
                }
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
        if !self.outline_batches.is_empty() {
            let (color_view, resolve_target) = if multisampled {
                (
                    self.msaa_view
                        .as_ref()
                        .expect("MSAA color target exists for multisampled rendering"),
                    Some(&self.hdr_output_view),
                )
            } else {
                (&self.hdr_output_view, None)
            };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("selected object outline pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: color_view,
                    resolve_target,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&self.outline_pipeline);
            pass.set_bind_group(0, &self.shared_bind_group, &[]);
            pass.set_bind_group(1, &self.materials[0].bind_group, &[]);
            pass.set_bind_group(2, &self.environment_bind_group, &[]);
            pass.set_vertex_buffer(1, self.instance_buffer.slice(..));
            for (mesh_id, range) in &self.outline_batches {
                if *mesh_id == MESH_PLANE {
                    continue;
                }
                let Some(mesh) = self.meshes.get(mesh_id.0) else {
                    continue;
                };
                pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
                pass.set_vertex_buffer(2, mesh.skin_buffer.slice(..));
                pass.set_vertex_buffer(3, mesh.tangent_buffer.slice(..));
                pass.set_vertex_buffer(4, mesh.uv_sets_buffer.slice(..));
                pass.set_index_buffer(mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..mesh.num_indices, 0, range.clone());
            }
            if let Some((_, range)) = self
                .outline_batches
                .iter()
                .find(|(mesh_id, _)| *mesh_id == MESH_PLANE)
                && let Some(mesh) = self.meshes.get(MESH_PLANE.0)
            {
                pass.set_pipeline(&self.outline_edge_pipeline);
                pass.set_bind_group(0, &self.shared_bind_group, &[]);
                pass.set_bind_group(1, &self.materials[0].bind_group, &[]);
                pass.set_bind_group(2, &self.environment_bind_group, &[]);
                pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
                pass.set_vertex_buffer(1, self.instance_buffer.slice(..));
                pass.set_vertex_buffer(2, mesh.skin_buffer.slice(..));
                pass.set_vertex_buffer(3, mesh.tangent_buffer.slice(..));
                pass.set_vertex_buffer(4, mesh.uv_sets_buffer.slice(..));
                pass.set_index_buffer(
                    self.plane_outline_index_buffer.slice(..),
                    wgpu::IndexFormat::Uint32,
                );
                pass.draw_indexed(0..8, 0, range.clone());
            }
        }
        if capture_gpu_frame && let Some(profiler) = self.gpu_timestamp_profiler.as_ref() {
            profiler.write_timestamp(encoder, GPU_TIMESTAMP_GLASS_END);
            profiler.write_timestamp(encoder, GPU_TIMESTAMP_POSTPROCESS_START);
        }

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("HDR tone mapping pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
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
            pass.set_pipeline(&self.postprocess_pipeline);
            pass.set_bind_group(0, &self.shared_bind_group, &[]);
            pass.set_bind_group(1, &self.materials[0].bind_group, &[]);
            pass.set_bind_group(2, &self.environment_bind_group, &[]);
            pass.set_bind_group(3, &self.postprocess_bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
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
