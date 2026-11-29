use super::*;

pub(super) struct PreparedFrame {
    pub(super) shadow_matrix: Mat4,
    pub(super) spot_shadow_matrices: [Option<Mat4>; MAX_LOCAL_SHADOW_SPOTLIGHTS],
    pub(super) render_directional_shadow: bool,
    pub(super) render_spot_shadows: [bool; MAX_LOCAL_SHADOW_SPOTLIGHTS],
    pub(super) render_any_shadow: bool,
}

impl Renderer {
    pub(super) fn prepare_frame(
        &mut self,
        camera: &Camera,
        world: &mut World,
        selected_objects: &[ObjectId],
        ui_cpu_ms: f32,
    ) -> Option<PreparedFrame> {
        self.timings.ui_cpu_ms = ui_cpu_ms;
        let objects = world.objects();
        for object in objects {
            if !object.morph_weights().is_empty()
                && let Some(mesh) = self.meshes.get_mut(object.mesh_id.0)
            {
                mesh.update_morph_weights(&self.queue, object.morph_weights());
            }
        }
        let scene_started = Instant::now();
        let light_uniform = build_light_uniform(self.settings, world);
        self.queue
            .write_buffer(&self._light_buffer, 0, bytemuck::bytes_of(&light_uniform));
        let mut camera_uniform = CameraUniform::new();
        camera_uniform.update_view_proj(camera);
        self.queue
            .write_buffer(&self.camera_buffer, 0, bytemuck::bytes_of(&camera_uniform));

        for instances in self.batches.values_mut() {
            instances.clear();
        }
        for instances in self.shadow_batches.values_mut() {
            instances.clear();
        }
        self.shadow_bounds.clear();
        let mut has_skinned_shadow_object = false;
        self.transparent_objects.clear();
        self.skin_matrices.clear();
        self.skin_matrices.push(Mat4::IDENTITY);
        self.object_model_matrices.clear();
        let transform_started = Instant::now();
        for (object_index, object) in objects.iter().enumerate() {
            self.object_model_matrices
                .push(object_model_matrix(world, object_index, object));
        }
        self.timings.world_transform_cpu_ms = transform_started.elapsed().as_secs_f32() * 1000.0;
        let view_projection = camera.build_view_projection_matrix();
        let view_frustum = view_frustum_planes(view_projection);
        let spot_shadow_light_indices = shadow_casting_spotlight_indices(world);
        let shadow_maps_enabled =
            self.settings.shadows_enabled || spot_shadow_light_indices.iter().any(Option::is_some);
        let camera_forward = Vec3::new(
            camera.yaw.cos() * camera.pitch.cos(),
            camera.pitch.sin(),
            camera.yaw.sin() * camera.pitch.cos(),
        )
        .normalize();
        let selected_objects: HashSet<_> = selected_objects.iter().copied().collect();
        for instances in self.outline_instances_by_mesh.values_mut() {
            instances.clear();
        }
        let traversal_started = Instant::now();
        for (object_index, obj) in objects.iter().enumerate() {
            let model_matrix = self.object_model_matrices[object_index];
            let mesh = self.meshes.get(obj.mesh_id.0);
            let bounds = mesh.map(|mesh| (mesh.bounds_center, mesh.bounds_radius));
            let skin_matrices = obj.skin_matrices();
            let is_skinned = !skin_matrices.is_empty();
            let world_bounds = if is_skinned {
                None
            } else {
                object_world_sphere(bounds, model_matrix)
            };
            let camera_visible =
                object_visible_in_frustum(world_bounds, is_skinned, view_frustum.as_ref());
            let material = self.materials.get(obj.material_id.0);
            let is_transparent = material.is_some_and(|material| {
                is_transparent_material(material.alpha_mode, material.params.transmission_factor)
            });
            let casts_shadow = shadow_maps_enabled
                && material.is_some_and(|material| {
                    material_casts_shadow(material.params.transmission_factor)
                });
            if !should_prepare_instance(camera_visible, casts_shadow) {
                continue;
            }
            if casts_shadow {
                if is_skinned {
                    has_skinned_shadow_object = true;
                } else if let Some(world_bounds) = world_bounds {
                    self.shadow_bounds.push(world_bounds);
                }
            }
            let Ok(skin_offset) = u32::try_from(self.skin_matrices.len()) else {
                eprintln!("Не удалось отрисовать объект: превышен диапазон индексов скелета");
                continue;
            };
            let Ok(skin_count) = u32::try_from(skin_matrices.len()) else {
                eprintln!("Не удалось отрисовать объект: слишком большой скелет");
                continue;
            };
            self.skin_matrices.extend_from_slice(skin_matrices);
            let instance = InstanceRaw::from_model(model_matrix, skin_offset, skin_count);
            if camera_visible
                && mesh.is_some()
                && world
                    .object_id_at(object_index)
                    .is_some_and(|id| selected_objects.contains(&id))
            {
                self.outline_instances_by_mesh
                    .entry(obj.mesh_id)
                    .or_default()
                    .push(instance);
            }
            if casts_shadow {
                self.shadow_batches
                    .entry((obj.mesh_id, obj.material_id))
                    .or_default()
                    .push(instance);
            }
            if !camera_visible {
                continue;
            }
            if is_transparent {
                let local_center = mesh.map_or(Vec3::ZERO, |mesh| mesh.bounds_center);
                let world_center = model_matrix.transform_point3(local_center);
                let view_depth = transparent_depth(world_center, camera.eye, camera_forward);
                self.transparent_objects.push((
                    view_depth,
                    object_index,
                    obj.mesh_id,
                    obj.material_id,
                    instance,
                ));
            } else {
                self.batches
                    .entry((obj.mesh_id, obj.material_id))
                    .or_default()
                    .push(instance);
            }
        }
        sort_transparent_objects(&mut self.transparent_objects);
        self.timings.scene_traversal_cpu_ms = traversal_started.elapsed().as_secs_f32() * 1000.0;

        let batch_started = Instant::now();
        let (all_instances, shadow_instances, draw_batches, shadow_draw_batches) =
            rebuild_draw_batches(
                &self.batches,
                &self.shadow_batches,
                &self.transparent_objects,
                shadow_maps_enabled,
            );
        self.all_instances = all_instances;
        self.shadow_instances = shadow_instances;
        self.draw_batches = draw_batches;
        self.shadow_draw_batches = shadow_draw_batches;
        let visible_instance_count = self.all_instances.len();
        self.outline_batches.clear();
        self.outline_mesh_order.clear();
        self.outline_mesh_order.extend(
            self.outline_instances_by_mesh
                .iter()
                .filter_map(|(&mesh_id, instances)| (!instances.is_empty()).then_some(mesh_id)),
        );
        self.outline_mesh_order
            .sort_unstable_by_key(|mesh_id| mesh_id.0);
        for mesh_id in self.outline_mesh_order.iter().copied() {
            let instances = self
                .outline_instances_by_mesh
                .get(&mesh_id)
                .expect("outline mesh order contains only prepared meshes");
            let start = self.all_instances.len() as u32;
            self.all_instances.extend_from_slice(instances);
            let end = self.all_instances.len() as u32;
            self.outline_batches.push((mesh_id, start..end));
        }
        self.timings.batch_rebuild_cpu_ms = batch_started.elapsed().as_secs_f32() * 1000.0;

        let draw_prep_started = Instant::now();
        self.active_mesh_ids.clear();
        self.active_material_ids.clear();
        for (mesh_id, material_id, _, _) in &self.draw_batches {
            self.active_mesh_ids.insert(*mesh_id);
            self.active_material_ids.insert(*material_id);
        }
        let triangle_count = self
            .draw_batches
            .iter()
            .filter_map(|(mesh_id, _, range, _)| {
                self.meshes
                    .get(mesh_id.0)
                    .map(|mesh| mesh.num_indices as usize / 3 * range.len())
            })
            .sum();
        let opaque_draw_calls = self
            .draw_batches
            .iter()
            .filter(|(mesh_id, material_id, _, transparent)| {
                !transparent
                    && self.meshes.get(mesh_id.0).is_some()
                    && self.materials.get(material_id.0).is_some()
            })
            .count();
        let transparent_draw_calls = self
            .draw_batches
            .iter()
            .filter(|(mesh_id, material_id, _, transparent)| {
                *transparent
                    && self.meshes.get(mesh_id.0).is_some()
                    && self.materials.get(material_id.0).is_some_and(|material| {
                        !uses_glass_pipeline(material.params.transmission_factor)
                    })
            })
            .count();
        let glass_draw_calls = self
            .draw_batches
            .iter()
            .filter(|(mesh_id, material_id, _, transparent)| {
                *transparent
                    && self.meshes.get(mesh_id.0).is_some()
                    && self.materials.get(material_id.0).is_some_and(|material| {
                        uses_glass_pipeline(material.params.transmission_factor)
                    })
            })
            .count();
        self.timings.draw_calls = 2
            + opaque_draw_calls
            + transparent_draw_calls
            + glass_draw_calls
            + self.outline_batches.len();
        self.timings.triangle_count = triangle_count;
        self.timings.active_meshes = self.active_mesh_ids.len();
        self.timings.active_materials = self.active_material_ids.len();
        self.timings.render_batches = self.draw_batches.len();
        self.timings.active_instances = visible_instance_count;
        self.timings.draw_prep_cpu_ms = draw_prep_started.elapsed().as_secs_f32() * 1000.0;

        let skin_buffer_bytes = self.skin_matrices.len() * std::mem::size_of::<Mat4>();
        let max_storage_binding_size =
            self.device.limits().max_storage_buffer_binding_size as usize;
        if skin_buffer_bytes > max_storage_binding_size {
            eprintln!(
                "Не удалось отрисовать кадр: буфер матриц скелетов превышает лимит устройства ({max_storage_binding_size} байт)"
            );
            return None;
        }
        if self.skin_matrices.len() > self.skin_matrix_capacity {
            self.skin_matrix_capacity = self
                .skin_matrices
                .len()
                .checked_next_power_of_two()
                .unwrap_or(self.skin_matrices.len())
                .min(max_storage_binding_size / std::mem::size_of::<Mat4>());
            self.skin_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("skin matrix buffer"),
                size: (self.skin_matrix_capacity * std::mem::size_of::<Mat4>()) as u64,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.shared_bind_group = create_shared_bind_group(
                &self.device,
                &self.shared_bind_group_layout,
                &self.camera_buffer,
                &self._light_buffer,
                &self.skin_buffer,
                &self.shadow_matrix_buffer,
                &self.shadow_view,
                &self.spot_shadow_matrix_buffer,
                &self.spot_shadow_view,
                &self.shadow_sampler,
            );
            self.shadow_shared_bind_group = create_shadow_bind_group(
                &self.device,
                &self.shadow_bind_group_layout,
                &self.skin_buffer,
                &self.shadow_matrix_buffer,
            );
            self.spot_shadow_render_bind_groups = std::array::from_fn(|slot| {
                create_shadow_bind_group(
                    &self.device,
                    &self.shadow_bind_group_layout,
                    &self.skin_buffer,
                    &self.spot_shadow_render_matrix_buffers[slot],
                )
            });
        }
        self.queue.write_buffer(
            &self.skin_buffer,
            0,
            bytemuck::cast_slice(&self.skin_matrices),
        );

        if self.all_instances.len() > self.instance_capacity {
            self.instance_capacity = self
                .all_instances
                .len()
                .checked_next_power_of_two()
                .unwrap_or(self.all_instances.len());
            self.instance_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("instance buffer"),
                size: (self.instance_capacity * std::mem::size_of::<InstanceRaw>())
                    as wgpu::BufferAddress,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }

        if !self.all_instances.is_empty() {
            self.queue.write_buffer(
                &self.instance_buffer,
                0,
                bytemuck::cast_slice(&self.all_instances),
            );
        }

        let key_direction = self.settings.key_light_direction();
        let shadow_matrix = if has_skinned_shadow_object {
            directional_shadow_matrix(key_direction)
        } else {
            directional_shadow_matrix_for_bounds(key_direction, &self.shadow_bounds)
        };
        let spot_shadow_matrices: [Option<Mat4>; MAX_LOCAL_SHADOW_SPOTLIGHTS] =
            std::array::from_fn(|slot| {
                spot_shadow_light_indices[slot]
                    .and_then(|index| spotlight_shadow_matrix_for_world(world, index))
            });
        let shadow_content_changed = !self.shadow_content_cache_valid
            || self.cached_shadow_instances != self.shadow_instances
            || self.cached_shadow_skin_matrices != self.skin_matrices
            || self.shadow_draw_batches != self.cached_shadow_batches;
        if !self.settings.shadows_enabled {
            self.shadow_cache_valid = false;
        }
        let render_directional_shadow = self.settings.shadows_enabled
            && (!self.shadow_cache_valid
                || shadow_content_changed
                || self.cached_shadow_matrix != shadow_matrix);
        let render_spot_shadows: [bool; MAX_LOCAL_SHADOW_SPOTLIGHTS] =
            std::array::from_fn(|slot| {
                let Some(matrix) = spot_shadow_matrices[slot] else {
                    self.spot_shadow_cache_valid[slot] = false;
                    return false;
                };
                !self.spot_shadow_cache_valid[slot]
                    || shadow_content_changed
                    || self.cached_spot_shadow_matrices[slot] != matrix
            });
        let render_any_shadow =
            render_directional_shadow || render_spot_shadows.iter().any(|render| *render);
        if render_any_shadow {
            if self.shadow_instances.len() > self.shadow_instance_capacity {
                self.shadow_instance_capacity = self
                    .shadow_instances
                    .len()
                    .checked_next_power_of_two()
                    .unwrap_or(self.shadow_instances.len());
                self.shadow_instance_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("shadow instance buffer"),
                    size: (self.shadow_instance_capacity * std::mem::size_of::<InstanceRaw>())
                        as wgpu::BufferAddress,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
            }
            if !self.shadow_instances.is_empty() {
                self.queue.write_buffer(
                    &self.shadow_instance_buffer,
                    0,
                    bytemuck::cast_slice(&self.shadow_instances),
                );
            }
        }

        self.timings.scene_cpu_ms = scene_started.elapsed().as_secs_f32() * 1000.0;
        Some(PreparedFrame {
            shadow_matrix,
            spot_shadow_matrices,
            render_directional_shadow,
            render_spot_shadows,
            render_any_shadow,
        })
    }
}
