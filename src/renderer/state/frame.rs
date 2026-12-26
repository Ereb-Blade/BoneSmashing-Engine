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
        let scene_started = Instant::now();
        let light_uniform = build_light_uniform(self.settings, world);
        self.queue
            .write_buffer(&self._light_buffer, 0, bytemuck::bytes_of(&light_uniform));
        let now = Instant::now();
        let delta_seconds = now.duration_since(self.last_post_fx_instant).as_secs_f32();
        self.last_post_fx_instant = now;
        let post_fx_uniform = post_effects::PostFxUniform::from_settings(
            self.settings,
            self.settings.msaa_samples == 1,
            delta_seconds,
        );
        self.queue.write_buffer(
            &self.post_fx_uniform_buffer,
            0,
            bytemuck::bytes_of(&post_fx_uniform),
        );
        let mut camera_uniform = CameraUniform::new();
        let current_view_projection = camera.build_view_projection_matrix();
        camera_uniform.update_view_proj_with_previous(
            camera,
            self.previous_camera_view_projection,
            self.settings.temporal_upscaling && self.temporal_history_valid,
        );
        self.previous_camera_view_projection = current_view_projection;
        self.temporal_history_valid = self.settings.temporal_upscaling;
        self.queue
            .write_buffer(&self.camera_buffer, 0, bytemuck::bytes_of(&camera_uniform));

        for instances in self.batches.values_mut() {
            instances.clear();
        }
        for instances in self.shadow_batches.values_mut() {
            instances.clear();
        }
        self.shadow_bounds.clear();
        let mut has_deformed_shadow_object = false;
        self.transparent_objects.clear();
        self.skin_matrices.clear();
        self.skin_matrices.push(Mat4::IDENTITY);
        self.morph_weights.clear();
        self.object_model_matrices.clear();
        let transform_started = Instant::now();
        for (object_index, object) in objects.iter().enumerate() {
            self.object_model_matrices
                .push(object_model_matrix(world, object_index, object));
        }
        self.timings.world_transform_cpu_ms = transform_started.elapsed().as_secs_f32() * 1000.0;
        let view_projection = camera.build_view_projection_matrix();
        let view_frustum = view_frustum_planes(view_projection);
        let mut occluder_screen_bounds = Vec::new();
        if self.settings.occlusion_culling {
            for &object_id in world.occluder_object_ids() {
                let Some(object_index) = world.object_index(object_id) else {
                    continue;
                };
                let Some(object) = world.get_object(object_id) else {
                    continue;
                };
                if !world.is_object_active(object_id) || !object.skin_matrices().is_empty() {
                    continue;
                }
                let mesh = self.meshes.get(object.mesh_id.0);
                let has_morph_targets = mesh.is_some_and(|mesh| {
                    mesh.morph_target_count() > 0
                        && object
                            .morph_weights()
                            .iter()
                            .take(mesh.morph_target_count())
                            .any(|weight| *weight != 0.0)
                });
                if has_morph_targets {
                    continue;
                }
                let material_is_opaque =
                    self.materials
                        .get(object.material_id.0)
                        .is_some_and(|material| {
                            !is_transparent_material(
                                material.alpha_mode,
                                material.params.transmission_factor,
                            )
                        });
                if !material_is_opaque {
                    continue;
                }
                let world_bounds = object_world_sphere(
                    mesh.map(|mesh| (mesh.bounds_center, mesh.bounds_radius)),
                    self.object_model_matrices[object_index],
                );
                if let Some(screen_bounds) =
                    project_world_sphere_to_screen(world_bounds, view_projection)
                {
                    occluder_screen_bounds.push(screen_bounds);
                }
            }
        }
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
        let (_, render_height) = self.render_dimensions();
        let mut lod_levels = [LodLevelStats::default(); 3];
        for instances in self.outline_instances_by_mesh.values_mut() {
            instances.clear();
        }
        let traversal_started = Instant::now();
        for (object_index, obj) in objects.iter().enumerate() {
            if !world.is_object_active_at(object_index) {
                continue;
            }
            let Some(object_id) = world.object_id_at(object_index) else {
                continue;
            };
            let model_matrix = self.object_model_matrices[object_index];
            let mesh = self.meshes.get(obj.mesh_id.0);
            let bounds = mesh.map(|mesh| (mesh.bounds_center, mesh.bounds_radius));
            let skin_matrices = obj.skin_matrices();
            let is_skinned = !skin_matrices.is_empty();
            let has_morph_targets = mesh.is_some_and(|mesh| {
                mesh.morph_target_count() > 0
                    && obj
                        .morph_weights()
                        .iter()
                        .take(mesh.morph_target_count())
                        .any(|weight| *weight != 0.0)
            });
            let has_deformation = is_skinned || has_morph_targets;
            let world_bounds = if is_skinned {
                skinned_world_sphere(bounds, model_matrix, skin_matrices)
            } else if has_morph_targets {
                None
            } else {
                object_world_sphere(bounds, model_matrix)
            };
            let mut camera_visible = object_visible_at_detail_level(
                world_bounds,
                view_frustum.as_ref(),
                camera.eye,
                camera_forward,
                render_height,
                0.5,
            );
            if camera_visible
                && self.settings.occlusion_culling
                && !occluder_screen_bounds.is_empty()
                && !obj.is_occluder()
                && let Some(candidate) =
                    project_world_sphere_to_screen(world_bounds, view_projection)
            {
                camera_visible = !screen_bounds_occlude(candidate, &occluder_screen_bounds);
            }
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
                if has_deformation {
                    has_deformed_shadow_object = true;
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
            let morph_info = match mesh.map_or(Ok([0; 4]), |mesh| {
                append_instance_morph_weights(
                    &mut self.morph_weights,
                    obj.morph_weights(),
                    mesh.morph_target_offset(),
                    mesh.morph_target_count(),
                    mesh.vertex_count(),
                )
            }) {
                Ok(morph_info) => morph_info,
                Err(error) => {
                    eprintln!("Не удалось отрисовать объект: {error}");
                    continue;
                }
            };
            self.skin_matrices.extend_from_slice(skin_matrices);
            let instance = InstanceRaw::from_model_with_morph(
                model_matrix,
                skin_offset,
                skin_count,
                morph_info,
            );
            if camera_visible && mesh.is_some() && selected_objects.contains(&object_id) {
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
                let world_center = model_matrix
                    .transform_point3(mesh.map_or(Vec3::ZERO, |mesh| mesh.bounds_center));
                let depth = (world_center - camera.eye).dot(camera_forward).max(0.0);
                let previous_lod = self
                    .lod_levels_by_object_id
                    .get(object_id.0)
                    .and_then(|entry| *entry)
                    .filter(|(mesh_id, _)| *mesh_id == obj.mesh_id)
                    .map(|(_, lod)| lod);
                let lod = select_lod_level(depth, previous_lod);
                if self.lod_levels_by_object_id.len() <= object_id.0 {
                    self.lod_levels_by_object_id.resize(object_id.0 + 1, None);
                }
                self.lod_levels_by_object_id[object_id.0] = Some((obj.mesh_id, lod));
                if let Some(mesh) = mesh.filter(|mesh| mesh.has_lod_levels()) {
                    lod_levels[lod].instances += 1;
                    lod_levels[lod].triangles += mesh.lod_index_count(lod) as usize / 3;
                }
                self.batches
                    .entry((obj.mesh_id, obj.material_id, lod))
                    .or_default()
                    .push(instance);
            }
        }
        sort_transparent_objects(&mut self.transparent_objects);
        self.timings.scene_traversal_cpu_ms = traversal_started.elapsed().as_secs_f32() * 1000.0;
        self.timings.lod_levels = lod_levels;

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
        for (mesh_id, material_id, _, _, _) in &self.draw_batches {
            self.active_mesh_ids.insert(*mesh_id);
            self.active_material_ids.insert(*material_id);
        }
        let triangle_count = self
            .draw_batches
            .iter()
            .filter_map(|(mesh_id, _, range, _, lod)| {
                self.meshes
                    .get(mesh_id.0)
                    .map(|mesh| mesh.lod_index_count(*lod) as usize / 3 * range.len())
            })
            .sum();
        let opaque_draw_calls = self
            .draw_batches
            .iter()
            .filter(|(mesh_id, material_id, _, transparent, _)| {
                !transparent
                    && self.meshes.get(mesh_id.0).is_some()
                    && self.materials.get(material_id.0).is_some()
            })
            .count();
        let transparent_draw_calls = self
            .draw_batches
            .iter()
            .filter(|(mesh_id, material_id, _, transparent, _)| {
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
            .filter(|(mesh_id, material_id, _, transparent, _)| {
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

        let limits = self.device.limits();
        let max_storage_binding_size = limits.max_storage_buffer_binding_size as usize;
        let mut bind_groups_changed = false;
        let skin_buffer_bytes = self.skin_matrices.len() * std::mem::size_of::<Mat4>();
        let max_storage_bytes = max_storage_binding_size.min(limits.max_buffer_size as usize);
        if skin_buffer_bytes > max_storage_bytes {
            eprintln!(
                "Не удалось отрисовать кадр: буфер матриц скелетов требует {skin_buffer_bytes} байт; лимиты adapter: max_storage_buffer_binding_size={} bytes, max_buffer_size={} bytes",
                limits.max_storage_buffer_binding_size, limits.max_buffer_size
            );
            return None;
        }
        if self.skin_matrices.len() > self.skin_matrix_capacity {
            self.skin_matrix_capacity = self
                .skin_matrices
                .len()
                .checked_next_power_of_two()
                .unwrap_or(self.skin_matrices.len())
                .min(max_storage_bytes / std::mem::size_of::<Mat4>());
            self.skin_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("skin matrix buffer"),
                size: (self.skin_matrix_capacity * std::mem::size_of::<Mat4>()) as u64,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            bind_groups_changed = true;
        }
        self.queue.write_buffer(
            &self.skin_buffer,
            0,
            bytemuck::cast_slice(&self.skin_matrices),
        );

        let morph_weight_capacity_limit = (limits.max_storage_buffer_binding_size as u64)
            .min(limits.max_buffer_size)
            .checked_div(std::mem::size_of::<f32>() as u64)
            .and_then(|capacity| usize::try_from(capacity).ok());
        let Some(morph_weight_capacity_limit) = morph_weight_capacity_limit else {
            eprintln!(
                "Не удалось отрисовать кадр: adapter morph weight capacity exceeds address space"
            );
            return None;
        };
        let required_morph_weights = self.morph_weights.len().max(1);
        if required_morph_weights > morph_weight_capacity_limit {
            eprintln!(
                "Не удалось отрисовать кадр: morph weights need {} bytes for {} values; adapter limits are max_storage_buffer_binding_size={} bytes and max_buffer_size={} bytes",
                self.morph_weights.len() * std::mem::size_of::<f32>(),
                self.morph_weights.len(),
                limits.max_storage_buffer_binding_size,
                limits.max_buffer_size
            );
            if bind_groups_changed {
                self.rebuild_shared_bind_groups();
            }
            return None;
        }
        if required_morph_weights > self.morph_weight_capacity {
            self.morph_weight_capacity = required_morph_weights
                .checked_next_power_of_two()
                .unwrap_or(required_morph_weights)
                .min(morph_weight_capacity_limit);
            self.morph_weight_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("morph weight buffer"),
                size: (self.morph_weight_capacity * std::mem::size_of::<f32>()) as u64,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            bind_groups_changed = true;
        }
        if !self.morph_weights.is_empty() {
            self.queue.write_buffer(
                &self.morph_weight_buffer,
                0,
                bytemuck::cast_slice(&self.morph_weights),
            );
        }

        if self.all_instances.len() > self.instance_capacity {
            let instance_size = std::mem::size_of::<InstanceRaw>();
            let max_instance_capacity = (limits.max_storage_buffer_binding_size as usize)
                .min((limits.max_buffer_size / instance_size as u64) as usize);
            if self.all_instances.len() > max_instance_capacity {
                eprintln!(
                    "Не удалось отрисовать кадр: instance data needs {} bytes for {} instances; adapter limits are max_storage_buffer_binding_size={} bytes and max_buffer_size={} bytes",
                    self.all_instances.len() * instance_size,
                    self.all_instances.len(),
                    limits.max_storage_buffer_binding_size,
                    limits.max_buffer_size
                );
                if bind_groups_changed {
                    self.rebuild_shared_bind_groups();
                }
                return None;
            }
            self.instance_capacity = self
                .all_instances
                .len()
                .checked_next_power_of_two()
                .unwrap_or(self.all_instances.len())
                .min(max_instance_capacity);
            self.instance_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("instance buffer"),
                size: (self.instance_capacity * std::mem::size_of::<InstanceRaw>())
                    as wgpu::BufferAddress,
                usage: wgpu::BufferUsages::VERTEX
                    | wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            bind_groups_changed = true;
        }

        if !self.all_instances.is_empty() {
            self.queue.write_buffer(
                &self.instance_buffer,
                0,
                bytemuck::cast_slice(&self.all_instances),
            );
        }

        let key_direction = self.settings.key_light_direction();
        let shadow_matrix = if has_deformed_shadow_object {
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
            || self.cached_shadow_morph_weights != self.morph_weights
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
                let instance_size = std::mem::size_of::<InstanceRaw>();
                let max_shadow_capacity = (limits.max_storage_buffer_binding_size as usize)
                    .min((limits.max_buffer_size / instance_size as u64) as usize);
                if self.shadow_instances.len() > max_shadow_capacity {
                    eprintln!(
                        "Не удалось отрисовать кадр: shadow instance data needs {} bytes for {} instances; adapter limits are max_storage_buffer_binding_size={} bytes and max_buffer_size={} bytes",
                        self.shadow_instances.len() * instance_size,
                        self.shadow_instances.len(),
                        limits.max_storage_buffer_binding_size,
                        limits.max_buffer_size
                    );
                    if bind_groups_changed {
                        self.rebuild_shared_bind_groups();
                    }
                    return None;
                }
                self.shadow_instance_capacity = self
                    .shadow_instances
                    .len()
                    .checked_next_power_of_two()
                    .unwrap_or(self.shadow_instances.len());
                self.shadow_instance_capacity =
                    self.shadow_instance_capacity.min(max_shadow_capacity);
                self.shadow_instance_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("shadow instance buffer"),
                    size: (self.shadow_instance_capacity * std::mem::size_of::<InstanceRaw>())
                        as wgpu::BufferAddress,
                    usage: wgpu::BufferUsages::VERTEX
                        | wgpu::BufferUsages::STORAGE
                        | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                bind_groups_changed = true;
            }
            if !self.shadow_instances.is_empty() {
                self.queue.write_buffer(
                    &self.shadow_instance_buffer,
                    0,
                    bytemuck::cast_slice(&self.shadow_instances),
                );
            }
        }

        if bind_groups_changed {
            self.rebuild_shared_bind_groups();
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

fn append_instance_morph_weights(
    packed_weights: &mut Vec<f32>,
    weights: &[f32],
    morph_target_offset: u32,
    target_count: usize,
    vertex_count: u32,
) -> Result<[u32; 4], String> {
    if target_count == 0 || weights.is_empty() {
        return Ok([0; 4]);
    }

    let mut has_nonzero_weight = false;
    for target_index in 0..target_count {
        let weight = weights.get(target_index).copied().unwrap_or(0.0);
        if !weight.is_finite() {
            return Err("morph weights contain a non-finite value".to_owned());
        }
        has_nonzero_weight |= weight != 0.0;
    }
    if !has_nonzero_weight {
        return Ok([0; 4]);
    }

    let target_count = u32::try_from(target_count)
        .map_err(|_| "mesh morph target count exceeds the GPU index range".to_owned())?;
    let weight_offset = u32::try_from(packed_weights.len())
        .map_err(|_| "packed morph weights exceed the GPU index range".to_owned())?;
    for target_index in 0..target_count as usize {
        packed_weights.push(
            weights
                .get(target_index)
                .copied()
                .unwrap_or(0.0)
                .clamp(-1000.0, 1000.0),
        );
    }

    Ok([
        morph_target_offset,
        target_count,
        weight_offset,
        vertex_count,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packs_different_weights_for_instances_of_the_same_mesh() {
        let mut packed = Vec::new();
        let first =
            append_instance_morph_weights(&mut packed, &[0.25, 0.5, -0.75], 12, 3, 4).unwrap();
        let second =
            append_instance_morph_weights(&mut packed, &[1.0, 0.0, 0.125], 12, 3, 4).unwrap();

        assert_eq!(first, [12, 3, 0, 4]);
        assert_eq!(second, [12, 3, 3, 4]);
        assert_eq!(packed, [0.25, 0.5, -0.75, 1.0, 0.0, 0.125]);
    }

    #[test]
    fn meshes_without_morph_targets_do_not_consume_weight_storage() {
        let mut packed = vec![0.5];
        let info = append_instance_morph_weights(&mut packed, &[1.0, 2.0], 0, 0, 3).unwrap();

        assert_eq!(info, [0; 4]);
        assert_eq!(packed, [0.5]);
    }

    #[test]
    fn rejects_non_finite_weights_without_partially_packing_them() {
        let mut packed = vec![0.5];
        let result = append_instance_morph_weights(&mut packed, &[0.25, f32::NAN], 4, 2, 3);

        assert!(result.is_err());
        assert_eq!(packed, [0.5]);
    }
}
