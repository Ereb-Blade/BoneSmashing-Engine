use std::collections::HashSet;
use std::path::Path;

use crate::asset::gltf::{GltfModelData, LoadedGltfModel};
use crate::asset::material::{
    MATERIAL_TEXTURE_BASE_COLOR, MATERIAL_TEXTURE_METALLIC_ROUGHNESS, MATERIAL_TEXTURE_OCCLUSION,
    MATERIAL_TEXTURE_SPECULAR, MATERIAL_TEXTURE_SPECULAR_COLOR, MaterialParams,
};
use crate::asset::mesh::{MeshData, ObjModelData};
use crate::asset::prepared::{
    CpuPreparedAsset, CpuPreparedMesh, PreparedObjMaterialMipmaps, PreparedTextureMipmaps,
};
use crate::core::{MATERIAL_DEFAULT, MaterialId, MeshId};
use crate::renderer::material::Material;
use crate::renderer::mesh::{Mesh, MorphDelta};
use crate::scene::RenderObject;
use std::sync::atomic::{AtomicBool, Ordering};

pub(crate) struct AssetUploadContext<'a> {
    pub(crate) device: &'a wgpu::Device,
    pub(crate) queue: &'a wgpu::Queue,
    pub(crate) texture_bind_group_layout: &'a wgpu::BindGroupLayout,
    pub(crate) meshes: &'a mut Vec<Mesh>,
    pub(crate) materials: &'a mut Vec<Material>,
    pub(crate) morph_delta_record_count: &'a mut usize,
    pub(crate) mesh_id_base: usize,
    pub(crate) material_id_base: usize,
    pub(crate) cancellation: Option<&'a AtomicBool>,
}

impl AssetUploadContext<'_> {
    fn check_cancelled(&self) -> Result<(), String> {
        if self
            .cancellation
            .is_some_and(|cancellation| cancellation.load(Ordering::Acquire))
        {
            return Err("Asset import cancelled".to_owned());
        }
        Ok(())
    }

    fn push_mesh(&mut self, mut mesh: Mesh) -> Result<MeshId, String> {
        u32::try_from(mesh.morph_target_count())
            .map_err(|_| "mesh morph target count exceeds the GPU index range".to_owned())?;
        let offset = u32::try_from(*self.morph_delta_record_count)
            .map_err(|_| "morph target data exceeds the GPU index range".to_owned())?;
        let record_count = mesh
            .morph_target_record_count()
            .ok_or_else(|| "morph target vertex count overflows address space".to_owned())?;
        let next_record_count = self
            .morph_delta_record_count
            .checked_add(record_count)
            .ok_or_else(|| "morph target data size overflows address space".to_owned())?;
        u32::try_from(next_record_count)
            .map_err(|_| "morph target data exceeds the GPU index range".to_owned())?;
        mesh.set_morph_target_offset(offset);
        let mesh_id = MeshId(
            self.mesh_id_base
                .checked_add(self.meshes.len())
                .ok_or_else(|| "mesh ID exceeds address space".to_owned())?,
        );
        self.meshes.push(mesh);
        *self.morph_delta_record_count = next_record_count;
        Ok(mesh_id)
    }

    pub(crate) fn upload_obj_mesh(
        &mut self,
        mesh_data: MeshData,
        path: &Path,
    ) -> Result<MeshId, String> {
        let max_buffer_size = self.device.limits().max_buffer_size;
        let vertex_bytes = std::mem::size_of_val(mesh_data.vertices.as_slice()) as u64;
        let index_bytes = std::mem::size_of_val(mesh_data.indices.as_slice()) as u64;
        if vertex_bytes > max_buffer_size || index_bytes > max_buffer_size {
            return Err(format!(
                "{}: mesh buffers exceed the device limit of {max_buffer_size} bytes",
                path.display()
            ));
        }

        let label = path.file_stem().and_then(|name| name.to_str());
        self.push_mesh(Mesh::from_slices(
            self.device,
            &mesh_data.vertices,
            &mesh_data.indices,
            label,
        ))
    }

    pub(crate) fn upload_prepared_asset(
        &mut self,
        prepared: CpuPreparedAsset,
        path: &Path,
    ) -> Result<LoadedAsset, String> {
        match prepared {
            CpuPreparedAsset::Gltf { model, meshes } => self
                .upload_gltf(model, &meshes, path)
                .map(|model| LoadedAsset::Gltf(Box::new(model))),
            CpuPreparedAsset::Obj {
                model,
                meshes,
                material_mipmaps,
                texture_mipmaps,
            } => self
                .upload_obj_model(model, &meshes, &material_mipmaps, &texture_mipmaps, path)
                .map(LoadedAsset::Obj),
        }
    }

    pub(crate) fn upload_obj_model(
        &mut self,
        model: ObjModelData,
        prepared_meshes: &[CpuPreparedMesh],
        prepared_materials: &[PreparedObjMaterialMipmaps],
        prepared_textures: &[PreparedTextureMipmaps],
        path: &Path,
    ) -> Result<LoadedObjModel, String> {
        let limits = self.device.limits();
        if prepared_meshes.len() != model.primitives.len()
            || prepared_materials.len() != model.materials.len()
        {
            return Err(format!(
                "{}: prepared OBJ data is incomplete",
                path.display()
            ));
        }
        validate_obj_model(
            &model,
            prepared_meshes,
            path,
            limits.max_buffer_size,
            limits.max_texture_dimension_2d,
        )?;

        let white_mips = [vec![255; 4]];
        let flat_normal_mips = [vec![128, 128, 255, 255]];
        let first_material_id = self
            .material_id_base
            .checked_add(self.materials.len())
            .ok_or_else(|| "material ID exceeds address space".to_owned())?;
        for (index, material) in model.materials.iter().enumerate() {
            self.check_cancelled()?;
            let prepared = &prepared_materials[index];
            let diffuse = prepared
                .diffuse
                .and_then(|mipmap| prepared_textures.get(mipmap));
            let normal = prepared
                .normal
                .and_then(|mipmap| prepared_textures.get(mipmap));
            let occlusion = prepared
                .occlusion
                .and_then(|mipmap| prepared_textures.get(mipmap));
            let label = format!(
                "{} - {}",
                path.file_stem()
                    .and_then(|name| name.to_str())
                    .unwrap_or("OBJ"),
                material.name
            );
            let shininess = material.shininess.clamp(0.0, 1000.0);
            self.materials.push(Material::from_precomputed_mipmaps(
                self.device,
                self.queue,
                self.texture_bind_group_layout,
                diffuse.map_or((&white_mips[..], 1, 1), |texture| {
                    (&texture.levels, texture.width, texture.height)
                }),
                (&white_mips, 1, 1),
                normal.map_or((&flat_normal_mips[..], 1, 1), |texture| {
                    (&texture.levels, texture.width, texture.height)
                }),
                occlusion.map_or((&white_mips[..], 1, 1), |texture| {
                    (&texture.levels, texture.width, texture.height)
                }),
                (&white_mips, 1, 1),
                (&white_mips, 1, 1),
                (&white_mips, 1, 1),
                (&white_mips, 1, 1),
                (&white_mips, 1, 1),
                (&white_mips, 1, 1),
                (&white_mips, 1, 1),
                (&white_mips, 1, 1),
                MaterialParams {
                    base_color: [
                        material.diffuse[0].clamp(0.0, 1.0),
                        material.diffuse[1].clamp(0.0, 1.0),
                        material.diffuse[2].clamp(0.0, 1.0),
                        material.dissolve.clamp(0.0, 1.0),
                    ],
                    roughness: (2.0 / (shininess + 2.0)).sqrt().clamp(0.045, 1.0),
                    metallic: 0.0,
                    alpha_mode: u32::from(material.dissolve < 1.0) * 2,
                    normal_scale: if material.normal_texture.is_some() {
                        1.0
                    } else {
                        0.0
                    },
                    specular_factor: (material.specular.iter().sum::<f32>() / 3.0).clamp(0.0, 1.0),
                    ..Default::default()
                },
                Some(&label),
            ));
        }

        let mut instances = Vec::with_capacity(model.primitives.len());
        for (index, primitive) in model.primitives.iter().enumerate() {
            self.check_cancelled()?;
            let label = if primitive.name.is_empty() {
                path.file_stem()
                    .and_then(|name| name.to_str())
                    .unwrap_or("OBJ")
                    .to_owned()
            } else {
                format!(
                    "{} - {}",
                    path.file_stem()
                        .and_then(|name| name.to_str())
                        .unwrap_or("OBJ"),
                    primitive.name
                )
            };
            let mesh = Mesh::from_prepared_data(
                self.device,
                &primitive.mesh,
                &prepared_meshes[index],
                Some(&label),
            );
            let mesh_id = self.push_mesh(mesh)?;
            instances.push(LoadedObjInstance {
                name: label,
                mesh_id,
                material_id: primitive
                    .material_index
                    .map(|index| MaterialId(first_material_id + index))
                    .unwrap_or(MATERIAL_DEFAULT),
            });
        }

        Ok(LoadedObjModel { instances })
    }

    pub(crate) fn upload_gltf(
        &mut self,
        mut model: GltfModelData,
        prepared_meshes: &[CpuPreparedMesh],
        path: &Path,
    ) -> Result<LoadedGltfModel, String> {
        if prepared_meshes.len() != model.primitives.len() {
            return Err(format!(
                "{}: prepared glTF data is incomplete",
                path.display()
            ));
        }
        let limits = self.device.limits();
        let mut added_morph_records = 0_usize;
        for (index, primitive) in model.primitives.iter().enumerate() {
            let vertex_count = primitive.mesh.vertices.len();
            let prepared = &prepared_meshes[index];
            let primitive_records = prepared
                .morph_target_count
                .checked_mul(vertex_count)
                .ok_or_else(|| {
                    format!(
                        "{}: primitive {index} morph target data size overflows address space",
                        path.display()
                    )
                })?;
            u32::try_from(prepared.morph_target_count).map_err(|_| {
                format!(
                    "{}: primitive {index} morph target count exceeds the GPU index range",
                    path.display()
                )
            })?;
            if prepared.vertex_count as usize != vertex_count
                || prepared.tangents.len() != vertex_count
                || prepared.morph_deltas.len() != primitive_records
            {
                return Err(format!(
                    "{}: primitive {index} prepared mesh data does not match the mesh",
                    path.display()
                ));
            }
            added_morph_records = added_morph_records
                .checked_add(primitive_records)
                .ok_or_else(|| {
                    format!(
                        "{}: imported morph target data size overflows address space",
                        path.display()
                    )
                })?;
        }
        let required_morph_records = self
            .morph_delta_record_count
            .checked_add(added_morph_records)
            .ok_or_else(|| {
                format!(
                    "{}: total morph target data size overflows address space",
                    path.display()
                )
            })?;
        u32::try_from(required_morph_records).map_err(|_| {
            format!(
                "{}: morph target data exceeds the GPU index range",
                path.display()
            )
        })?;
        let morph_bytes = (required_morph_records as u64)
            .checked_mul(std::mem::size_of::<MorphDelta>() as u64)
            .ok_or_else(|| {
                format!(
                    "{}: morph target GPU buffer size overflows u64",
                    path.display()
                )
            })?;
        if morph_bytes > limits.max_storage_buffer_binding_size as u64
            || morph_bytes > limits.max_buffer_size
        {
            return Err(format!(
                "{}: morph target data needs {morph_bytes} bytes for {required_morph_records} vertex deltas ({} new records); adapter limits are max_storage_buffer_binding_size={} bytes and max_buffer_size={} bytes",
                path.display(),
                added_morph_records,
                limits.max_storage_buffer_binding_size,
                limits.max_buffer_size
            ));
        }
        model
            .limit_texture_dimensions(limits.max_texture_dimension_2d)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        let max_buffer_size = limits.max_buffer_size;

        for (index, image) in model.images.iter().enumerate() {
            if image.width > limits.max_texture_dimension_2d
                || image.height > limits.max_texture_dimension_2d
            {
                return Err(format!(
                    "{}: image {index} exceeds the device's maximum 2D texture dimension",
                    path.display()
                ));
            }
        }
        for (index, primitive) in model.primitives.iter().enumerate() {
            let vertex_bytes = std::mem::size_of_val(primitive.mesh.vertices.as_slice()) as u64;
            let skin_bytes = std::mem::size_of_val(primitive.mesh.skin_vertices.as_slice()) as u64;
            let index_bytes = std::mem::size_of_val(primitive.mesh.indices.as_slice()) as u64;
            if primitive.mesh.skin_vertices.len() != primitive.mesh.vertices.len()
                || vertex_bytes > max_buffer_size
                || skin_bytes > max_buffer_size
                || index_bytes > max_buffer_size
            {
                return Err(format!(
                    "{}: primitive {index} exceeds the device's maximum buffer size",
                    path.display()
                ));
            }
        }
        for material in &model.materials {
            if material
                .base_color_image
                .is_some_and(|image| image >= model.images.len())
                || material
                    .metallic_roughness_image
                    .is_some_and(|image| image >= model.images.len())
                || material
                    .normal_image
                    .is_some_and(|image| image >= model.images.len())
                || material
                    .occlusion_image
                    .is_some_and(|image| image >= model.images.len())
                || material
                    .emissive_image
                    .is_some_and(|image| image >= model.images.len())
                || material
                    .specular_image
                    .is_some_and(|image| image >= model.images.len())
                || material
                    .specular_color_image
                    .is_some_and(|image| image >= model.images.len())
                || material
                    .transmission_image
                    .is_some_and(|image| image >= model.images.len())
                || material
                    .thickness_image
                    .is_some_and(|image| image >= model.images.len())
                || material
                    .clearcoat_image
                    .is_some_and(|image| image >= model.images.len())
                || material
                    .clearcoat_roughness_image
                    .is_some_and(|image| image >= model.images.len())
                || material
                    .clearcoat_normal_image
                    .is_some_and(|image| image >= model.images.len())
            {
                return Err(format!(
                    "{}: material references a missing image",
                    path.display()
                ));
            }
        }

        let default_texture_mip_levels = [vec![255; 4]];
        let flat_normal_mip_levels = [vec![128, 128, 255, 255]];
        let first_material_id = self
            .material_id_base
            .checked_add(self.materials.len())
            .ok_or_else(|| "material ID exceeds address space".to_owned())?;
        for (index, material_data) in model.materials.iter().enumerate() {
            let base_color = material_data
                .base_color_image
                .map(|image| &model.images[image]);
            let metallic_roughness = material_data
                .metallic_roughness_image
                .map(|image| &model.images[image]);
            let normal = material_data.normal_image.map(|image| &model.images[image]);
            let base_color_mips = base_color
                .and_then(|image| image.base_color_mip_levels.as_deref())
                .unwrap_or(&default_texture_mip_levels);
            let (base_color_width, base_color_height) = base_color
                .map(|image| (image.width, image.height))
                .unwrap_or((1, 1));
            let metallic_roughness_mips = metallic_roughness
                .and_then(|image| image.metallic_roughness_mip_levels.as_deref())
                .unwrap_or(&default_texture_mip_levels);
            let (mr_width, mr_height) = metallic_roughness
                .map(|image| (image.width, image.height))
                .unwrap_or((1, 1));
            let normal_mips = normal
                .and_then(|image| image.normal_mip_levels.as_deref())
                .unwrap_or(&flat_normal_mip_levels);
            let (normal_width, normal_height) = normal
                .map(|image| (image.width, image.height))
                .unwrap_or((1, 1));
            let occlusion = material_data
                .occlusion_image
                .map(|image| &model.images[image]);
            let (occlusion_mips, occlusion_width, occlusion_height) =
                occlusion.map_or((&default_texture_mip_levels[..], 1, 1), |image| {
                    (
                        image
                            .data_mip_levels
                            .as_deref()
                            .unwrap_or(&default_texture_mip_levels),
                        image.width,
                        image.height,
                    )
                });
            let emissive = material_data
                .emissive_image
                .map(|image| &model.images[image]);
            let (emissive_mips, emissive_width, emissive_height) =
                emissive.map_or((&default_texture_mip_levels[..], 1, 1), |image| {
                    (
                        image
                            .emissive_mip_levels
                            .as_deref()
                            .unwrap_or(&default_texture_mip_levels),
                        image.width,
                        image.height,
                    )
                });
            let specular = material_data
                .specular_image
                .map(|image| &model.images[image]);
            let (specular_mips, specular_width, specular_height) =
                specular.map_or((&default_texture_mip_levels[..], 1, 1), |image| {
                    (
                        image
                            .data_mip_levels
                            .as_deref()
                            .unwrap_or(&default_texture_mip_levels),
                        image.width,
                        image.height,
                    )
                });
            let specular_color = material_data
                .specular_color_image
                .map(|image| &model.images[image]);
            let (specular_color_mips, specular_color_width, specular_color_height) = specular_color
                .map_or((&default_texture_mip_levels[..], 1, 1), |image| {
                    (
                        image
                            .emissive_mip_levels
                            .as_deref()
                            .unwrap_or(&default_texture_mip_levels),
                        image.width,
                        image.height,
                    )
                });
            let transmission = material_data
                .transmission_image
                .map(|image| &model.images[image]);
            let (transmission_mips, transmission_width, transmission_height) =
                transmission.map_or((&default_texture_mip_levels[..], 1, 1), |image| {
                    (
                        image
                            .data_mip_levels
                            .as_deref()
                            .unwrap_or(&default_texture_mip_levels),
                        image.width,
                        image.height,
                    )
                });
            let thickness = material_data
                .thickness_image
                .map(|image| &model.images[image]);
            let (thickness_mips, thickness_width, thickness_height) =
                thickness.map_or((&default_texture_mip_levels[..], 1, 1), |image| {
                    (
                        image
                            .data_mip_levels
                            .as_deref()
                            .unwrap_or(&default_texture_mip_levels),
                        image.width,
                        image.height,
                    )
                });
            let clearcoat = material_data
                .clearcoat_image
                .map(|image| &model.images[image]);
            let (clearcoat_mips, clearcoat_width, clearcoat_height) =
                clearcoat.map_or((&default_texture_mip_levels[..], 1, 1), |image| {
                    (
                        image
                            .data_mip_levels
                            .as_deref()
                            .unwrap_or(&default_texture_mip_levels),
                        image.width,
                        image.height,
                    )
                });
            let clearcoat_roughness = material_data
                .clearcoat_roughness_image
                .map(|image| &model.images[image]);
            let (clearcoat_roughness_mips, clearcoat_roughness_width, clearcoat_roughness_height) =
                clearcoat_roughness.map_or((&default_texture_mip_levels[..], 1, 1), |image| {
                    (
                        image
                            .data_mip_levels
                            .as_deref()
                            .unwrap_or(&default_texture_mip_levels),
                        image.width,
                        image.height,
                    )
                });
            let clearcoat_normal = material_data
                .clearcoat_normal_image
                .map(|image| &model.images[image]);
            let (clearcoat_normal_mips, clearcoat_normal_width, clearcoat_normal_height) =
                clearcoat_normal.map_or((&flat_normal_mip_levels[..], 1, 1), |image| {
                    (
                        image
                            .normal_mip_levels
                            .as_deref()
                            .unwrap_or(&flat_normal_mip_levels),
                        image.width,
                        image.height,
                    )
                });
            let label = format!(
                "{} material {index}",
                path.file_stem()
                    .and_then(|name| name.to_str())
                    .unwrap_or("gltf")
            );
            self.materials.push(Material::from_precomputed_mipmaps(
                self.device,
                self.queue,
                self.texture_bind_group_layout,
                (base_color_mips, base_color_width, base_color_height),
                (metallic_roughness_mips, mr_width, mr_height),
                (normal_mips, normal_width, normal_height),
                (occlusion_mips, occlusion_width, occlusion_height),
                (emissive_mips, emissive_width, emissive_height),
                (specular_mips, specular_width, specular_height),
                (
                    specular_color_mips,
                    specular_color_width,
                    specular_color_height,
                ),
                (transmission_mips, transmission_width, transmission_height),
                (thickness_mips, thickness_width, thickness_height),
                (clearcoat_mips, clearcoat_width, clearcoat_height),
                (
                    clearcoat_roughness_mips,
                    clearcoat_roughness_width,
                    clearcoat_roughness_height,
                ),
                (
                    clearcoat_normal_mips,
                    clearcoat_normal_width,
                    clearcoat_normal_height,
                ),
                MaterialParams {
                    base_color: material_data.base_color_factor,
                    roughness: material_data.roughness_factor,
                    metallic: material_data.metallic_factor,
                    unlit: if material_data.unlit { 1.0 } else { 0.0 },
                    alpha_mode: material_data.alpha_mode,
                    alpha_cutoff: material_data.alpha_cutoff,
                    double_sided: u32::from(material_data.double_sided),
                    transmission_factor: material_data.transmission_factor,
                    clearcoat_factor: material_data.clearcoat_factor,
                    clearcoat_roughness_factor: material_data.clearcoat_roughness_factor,
                    clearcoat_normal_scale: if material_data.clearcoat_normal_image.is_some() {
                        material_data.clearcoat_normal_scale
                    } else {
                        0.0
                    },
                    clearcoat_tex_coord: material_data.clearcoat_tex_coord,
                    clearcoat_roughness_tex_coord: material_data.clearcoat_roughness_tex_coord,
                    clearcoat_normal_tex_coord: material_data.clearcoat_normal_tex_coord,
                    ior: material_data.ior,
                    specular_factor: material_data.specular_factor,
                    specular_color_factor: material_data.specular_color_factor,
                    pbr_workflow: u32::from(material_data.specular_glossiness),
                    texture_flags: (u32::from(material_data.specular_image.is_some())
                        * MATERIAL_TEXTURE_SPECULAR)
                        | (u32::from(material_data.specular_color_image.is_some())
                            * MATERIAL_TEXTURE_SPECULAR_COLOR)
                        | (u32::from(material_data.base_color_image.is_some())
                            * MATERIAL_TEXTURE_BASE_COLOR)
                        | (u32::from(material_data.metallic_roughness_image.is_some())
                            * MATERIAL_TEXTURE_METALLIC_ROUGHNESS)
                        | (u32::from(material_data.occlusion_image.is_some())
                            * MATERIAL_TEXTURE_OCCLUSION),
                    emissive_factor: material_data.emissive_factor,
                    emissive_strength: material_data.emissive_strength,
                    occlusion_strength: material_data.occlusion_strength,
                    normal_scale: if material_data.normal_image.is_some() {
                        material_data.normal_scale
                    } else {
                        0.0
                    },
                    base_color_tex_coord: material_data.base_color_tex_coord,
                    metallic_roughness_tex_coord: material_data.metallic_roughness_tex_coord,
                    normal_tex_coord: material_data.normal_tex_coord,
                    occlusion_tex_coord: material_data.occlusion_tex_coord,
                    emissive_tex_coord: material_data.emissive_tex_coord,
                    specular_tex_coord: material_data.specular_tex_coord,
                    specular_color_tex_coord: material_data.specular_color_tex_coord,
                    transmission_tex_coord: material_data.transmission_tex_coord,
                    thickness_factor: material_data.thickness_factor,
                    attenuation_distance: material_data.attenuation_distance,
                    attenuation_color: material_data.attenuation_color,
                    thickness_tex_coord: material_data.thickness_tex_coord,
                    base_color_uv_transform: material_data.base_color_transform,
                    metallic_roughness_uv_transform: material_data.metallic_roughness_transform,
                    normal_uv_transform: material_data.normal_transform,
                    occlusion_uv_transform: material_data.occlusion_transform,
                    emissive_uv_transform: material_data.emissive_transform,
                    specular_uv_transform: material_data.specular_transform,
                    specular_color_uv_transform: material_data.specular_color_transform,
                    transmission_uv_transform: material_data.transmission_transform,
                    clearcoat_uv_transform: material_data.clearcoat_transform,
                    clearcoat_roughness_uv_transform: material_data.clearcoat_roughness_transform,
                    clearcoat_normal_uv_transform: material_data.clearcoat_normal_transform,
                    thickness_uv_transform: material_data.thickness_transform,
                },
                Some(&label),
            ));
        }

        let first_mesh_id = self
            .mesh_id_base
            .checked_add(self.meshes.len())
            .ok_or_else(|| "mesh ID exceeds address space".to_owned())?;
        for (index, primitive) in model.primitives.iter().enumerate() {
            let label = format!(
                "{} primitive {index}",
                path.file_stem()
                    .and_then(|name| name.to_str())
                    .unwrap_or("gltf")
            );
            self.push_mesh(Mesh::from_prepared_data(
                self.device,
                &primitive.mesh,
                &prepared_meshes[index],
                Some(&label),
            ))?;
        }

        model
            .into_loaded(first_mesh_id, first_material_id)
            .map_err(|error| format!("{}: {error}", path.display()))
    }
}

pub enum LoadedAsset {
    Gltf(Box<LoadedGltfModel>),
    Obj(LoadedObjModel),
}

#[derive(Debug)]
pub struct LoadedObjInstance {
    pub name: String,
    pub mesh_id: MeshId,
    pub material_id: MaterialId,
}

#[derive(Debug)]
pub struct LoadedObjModel {
    pub instances: Vec<LoadedObjInstance>,
}

pub(crate) fn validate_obj_model(
    model: &ObjModelData,
    prepared_meshes: &[CpuPreparedMesh],
    path: &Path,
    max_buffer_size: u64,
    max_texture_dimension: u32,
) -> Result<(), String> {
    if prepared_meshes.len() != model.primitives.len() {
        return Err(format!(
            "{}: prepared OBJ data is incomplete",
            path.display()
        ));
    }
    for (index, texture) in model.textures.iter().enumerate() {
        if texture.width > max_texture_dimension || texture.height > max_texture_dimension {
            return Err(format!(
                "{}: OBJ texture {index} exceeds the device's maximum 2D texture dimension",
                path.display()
            ));
        }
    }
    for (index, primitive) in model.primitives.iter().enumerate() {
        let prepared = &prepared_meshes[index];
        let vertex_bytes = std::mem::size_of_val(primitive.mesh.vertices.as_slice()) as u64;
        let uv_bytes = std::mem::size_of_val(primitive.mesh.uv_sets.as_slice()) as u64;
        let skin_bytes = std::mem::size_of_val(primitive.mesh.skin_vertices.as_slice()) as u64;
        let tangent_bytes = std::mem::size_of_val(prepared.tangents.as_slice()) as u64;
        let index_bytes = std::mem::size_of_val(primitive.mesh.indices.as_slice()) as u64;
        if vertex_bytes > max_buffer_size
            || uv_bytes > max_buffer_size
            || skin_bytes > max_buffer_size
            || tangent_bytes > max_buffer_size
            || index_bytes > max_buffer_size
            || prepared.vertex_count as usize != primitive.mesh.vertices.len()
            || prepared.tangents.len() != primitive.mesh.vertices.len()
            || prepared
                .lod_indices
                .iter()
                .flatten()
                .any(|index| *index as usize >= primitive.mesh.vertices.len())
            || primitive
                .material_index
                .is_some_and(|material| material >= model.materials.len())
        {
            return Err(format!(
                "{}: OBJ primitive {index} exceeds a device limit or references a missing material",
                path.display()
            ));
        }
    }
    for material in &model.materials {
        if material
            .diffuse_texture
            .is_some_and(|image| image >= model.textures.len())
            || material
                .ambient_texture
                .is_some_and(|image| image >= model.textures.len())
            || material
                .normal_texture
                .is_some_and(|image| image >= model.textures.len())
            || !material.diffuse.iter().all(|value| value.is_finite())
            || !material.specular.iter().all(|value| value.is_finite())
            || !material.shininess.is_finite()
            || !material.dissolve.is_finite()
        {
            return Err(format!(
                "{}: OBJ material contains invalid values or references a missing texture",
                path.display()
            ));
        }
    }
    Ok(())
}

pub(crate) fn remap_retained_assets(
    meshes: &mut Vec<Mesh>,
    materials: &mut Vec<Material>,
    objects: &mut [RenderObject],
    built_in_mesh_count: usize,
    built_in_material_count: usize,
) -> Result<(), String> {
    if built_in_mesh_count > meshes.len()
        || built_in_material_count > materials.len()
        || objects.iter().any(|object| {
            object.mesh_id.0 >= meshes.len() || object.material_id.0 >= materials.len()
        })
    {
        return Err("Scene references a mesh or material that is not loaded".to_owned());
    }

    let used_meshes = objects
        .iter()
        .map(|object| object.mesh_id.0)
        .collect::<HashSet<_>>();
    let used_materials = objects
        .iter()
        .map(|object| object.material_id.0)
        .collect::<HashSet<_>>();

    let mut mesh_remap = vec![0; meshes.len()];
    let mut retained_meshes = Vec::with_capacity(built_in_mesh_count + used_meshes.len());
    for (old_index, mesh) in std::mem::take(meshes).into_iter().enumerate() {
        if old_index < built_in_mesh_count || used_meshes.contains(&old_index) {
            mesh_remap[old_index] = retained_meshes.len();
            retained_meshes.push(mesh);
        }
    }

    let mut material_remap = vec![0; materials.len()];
    let mut retained_materials = Vec::with_capacity(built_in_material_count + used_materials.len());
    for (old_index, material) in std::mem::take(materials).into_iter().enumerate() {
        if old_index < built_in_material_count || used_materials.contains(&old_index) {
            material_remap[old_index] = retained_materials.len();
            retained_materials.push(material);
        }
    }

    for object in objects {
        object.mesh_id = MeshId(mesh_remap[object.mesh_id.0]);
        object.material_id = MaterialId(material_remap[object.material_id.0]);
    }
    *meshes = retained_meshes;
    *materials = retained_materials;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::Transform;

    #[test]
    fn remap_rejects_missing_asset_ids_without_mutating_objects() {
        let mut meshes = Vec::new();
        let mut materials = Vec::new();
        let mut objects = vec![RenderObject::new(
            Transform::default(),
            MeshId(4),
            MaterialId(4),
        )];
        assert!(remap_retained_assets(&mut meshes, &mut materials, &mut objects, 1, 1).is_err());
        assert_eq!(objects[0].mesh_id, MeshId(4));
        assert_eq!(objects[0].material_id, MaterialId(4));
    }
}
