use std::sync::atomic::AtomicBool;

use glam::Vec3;
use meshopt_pure::{simplify, simplify_sloppy};

use crate::asset::gltf::GltfModelData;
use crate::asset::image::generate_mip_levels_with_alpha_owned_cancellable;
use crate::asset::mesh::{MeshData, ObjModelData, Vertex, calculate_tangents_cancellable};
use crate::asset::{ParsedAsset, check_cancelled};

const MAX_CPU_PREPARED_BYTES: u64 = 512 * 1024 * 1024;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct MorphDelta {
    pub(crate) position: [f32; 4],
    pub(crate) normal: [f32; 4],
    pub(crate) tangent: [f32; 4],
}

#[derive(Debug)]
pub struct CpuPreparedMesh {
    pub(crate) tangents: Vec<[f32; 4]>,
    pub(crate) lod_indices: Vec<Vec<u32>>,
    pub(crate) bounds_min: Vec3,
    pub(crate) bounds_max: Vec3,
    pub(crate) bounds_center: Vec3,
    pub(crate) bounds_radius: f32,
    pub(crate) morph_deltas: Vec<MorphDelta>,
    pub(crate) morph_target_count: usize,
    pub(crate) vertex_count: u32,
}

#[derive(Debug)]
pub struct PreparedTextureMipmaps {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) levels: Vec<Vec<u8>>,
}

#[derive(Debug, Default)]
pub struct PreparedObjMaterialMipmaps {
    pub(crate) diffuse: Option<usize>,
    pub(crate) normal: Option<usize>,
    pub(crate) occlusion: Option<usize>,
}

#[derive(Debug)]
pub enum CpuPreparedAsset {
    Gltf {
        model: GltfModelData,
        meshes: Vec<CpuPreparedMesh>,
    },
    Obj {
        model: ObjModelData,
        meshes: Vec<CpuPreparedMesh>,
        material_mipmaps: Vec<PreparedObjMaterialMipmaps>,
        texture_mipmaps: Vec<PreparedTextureMipmaps>,
    },
}

impl CpuPreparedAsset {
    pub(crate) fn has_morph_targets(&self) -> bool {
        let meshes = match self {
            Self::Gltf { meshes, .. } | Self::Obj { meshes, .. } => meshes,
        };
        meshes.iter().any(|mesh| mesh.morph_target_count > 0)
    }

    pub(crate) fn prepare(
        parsed: ParsedAsset,
        cancellation: Option<&AtomicBool>,
    ) -> Result<Self, String> {
        match parsed {
            ParsedAsset::Gltf(mut model) => {
                let mut prepared_meshes = Vec::with_capacity(model.primitives.len());
                let mut prepared_bytes = 0;
                for primitive in &mut model.primitives {
                    check_cancelled(cancellation).map_err(|error| error.to_string())?;
                    prepared_meshes.push(prepare_mesh(
                        &mut primitive.mesh,
                        cancellation,
                        &mut prepared_bytes,
                    )?);
                }
                Ok(Self::Gltf {
                    model,
                    meshes: prepared_meshes,
                })
            }
            ParsedAsset::Obj(mut model) => {
                let mut prepared_meshes = Vec::with_capacity(model.primitives.len());
                let mut prepared_bytes = 0;
                for primitive in &mut model.primitives {
                    check_cancelled(cancellation).map_err(|error| error.to_string())?;
                    prepared_meshes.push(prepare_mesh(
                        &mut primitive.mesh,
                        cancellation,
                        &mut prepared_bytes,
                    )?);
                }
                let (material_mipmaps, texture_mipmaps) =
                    prepare_obj_mipmaps(&mut model, cancellation, &mut prepared_bytes)?;
                Ok(Self::Obj {
                    model,
                    meshes: prepared_meshes,
                    material_mipmaps,
                    texture_mipmaps,
                })
            }
        }
    }
}

fn reserve_prepared_bytes(total: &mut u64, bytes: u64) -> Result<(), String> {
    *total = total
        .checked_add(bytes)
        .ok_or_else(|| "CPU asset preparation size overflows u64".to_owned())?;
    if *total > MAX_CPU_PREPARED_BYTES {
        return Err(format!(
            "CPU asset preparation exceeds the {} MiB derived-data budget",
            MAX_CPU_PREPARED_BYTES / (1024 * 1024)
        ));
    }
    Ok(())
}

fn prepare_mesh(
    mesh: &mut MeshData,
    cancellation: Option<&AtomicBool>,
    prepared_bytes: &mut u64,
) -> Result<CpuPreparedMesh, String> {
    check_cancelled(cancellation).map_err(|error| error.to_string())?;
    let tangents = if mesh.tangents.len() == mesh.vertices.len() {
        std::mem::take(&mut mesh.tangents)
    } else {
        calculate_tangents_cancellable(&mesh.vertices, &mesh.indices, cancellation)?
    };
    reserve_prepared_bytes(
        prepared_bytes,
        u64::try_from(tangents.len())
            .unwrap_or(u64::MAX)
            .saturating_mul(std::mem::size_of::<[f32; 4]>() as u64),
    )?;

    let (bounds_min, bounds_max) = mesh_bounds(&mesh.vertices, cancellation)?;
    let bounds_center = (bounds_min + bounds_max) * 0.5;
    let mut bounds_radius = 0.0_f32;
    for (index, vertex) in mesh.vertices.iter().enumerate() {
        if index % 4096 == 0 {
            check_cancelled(cancellation).map_err(|error| error.to_string())?;
        }
        bounds_radius =
            bounds_radius.max(Vec3::from_array(vertex.position).distance(bounds_center));
    }

    let morph_target_count = mesh.morph_targets.len();
    let morph_deltas =
        pack_morph_targets_cancellable(&mesh.morph_targets, mesh.vertices.len(), cancellation)?;
    reserve_prepared_bytes(
        prepared_bytes,
        u64::try_from(morph_deltas.len())
            .unwrap_or(u64::MAX)
            .saturating_mul(std::mem::size_of::<MorphDelta>() as u64),
    )?;
    mesh.morph_targets.clear();

    let lod_indices = generate_lod_index_data(&mesh.vertices, &mesh.indices, cancellation)?;
    for lod in &lod_indices {
        reserve_prepared_bytes(
            prepared_bytes,
            u64::try_from(lod.len())
                .unwrap_or(u64::MAX)
                .saturating_mul(std::mem::size_of::<u32>() as u64),
        )?;
    }
    let vertex_count = u32::try_from(mesh.vertices.len())
        .map_err(|_| "mesh vertex count exceeds u32".to_owned())?;

    Ok(CpuPreparedMesh {
        tangents,
        lod_indices,
        bounds_min,
        bounds_max,
        bounds_center,
        bounds_radius,
        morph_deltas,
        morph_target_count,
        vertex_count,
    })
}

fn mesh_bounds(
    vertices: &[Vertex],
    cancellation: Option<&AtomicBool>,
) -> Result<(Vec3, Vec3), String> {
    let Some(first) = vertices.first() else {
        return Ok((Vec3::ZERO, Vec3::ZERO));
    };
    let first = Vec3::from_array(first.position);
    let mut bounds = (first, first);
    for (index, vertex) in vertices.iter().enumerate().skip(1) {
        if index % 4096 == 0 {
            check_cancelled(cancellation).map_err(|error| error.to_string())?;
        }
        let position = Vec3::from_array(vertex.position);
        bounds.0 = bounds.0.min(position);
        bounds.1 = bounds.1.max(position);
    }
    Ok(bounds)
}

pub(crate) fn pack_morph_targets(
    targets: &[crate::asset::mesh::MorphTargetData],
    vertex_count: usize,
) -> Result<Vec<MorphDelta>, String> {
    pack_morph_targets_cancellable(targets, vertex_count, None)
}

fn pack_morph_targets_cancellable(
    targets: &[crate::asset::mesh::MorphTargetData],
    vertex_count: usize,
    cancellation: Option<&AtomicBool>,
) -> Result<Vec<MorphDelta>, String> {
    let record_count = targets
        .len()
        .checked_mul(vertex_count)
        .ok_or_else(|| "morph target vertex count overflows address space".to_owned())?;
    let mut deltas = Vec::with_capacity(record_count);
    for (target_index, target) in targets.iter().enumerate() {
        check_cancelled(cancellation).map_err(|error| error.to_string())?;
        if target.positions.len() != vertex_count
            || target
                .normals
                .as_ref()
                .is_some_and(|values| values.len() != vertex_count)
            || target
                .tangents
                .as_ref()
                .is_some_and(|values| values.len() != vertex_count)
        {
            return Err(format!(
                "morph target {target_index} does not match the mesh vertex count"
            ));
        }

        for vertex_index in 0..vertex_count {
            if vertex_index % 4096 == 0 {
                check_cancelled(cancellation).map_err(|error| error.to_string())?;
            }
            let position = target.positions[vertex_index];
            let normal = target
                .normals
                .as_ref()
                .map_or([0.0; 3], |values| values[vertex_index]);
            let tangent = target
                .tangents
                .as_ref()
                .map_or([0.0; 3], |values| values[vertex_index]);
            deltas.push(MorphDelta {
                position: [position[0], position[1], position[2], 0.0],
                normal: [normal[0], normal[1], normal[2], 0.0],
                tangent: [tangent[0], tangent[1], tangent[2], 0.0],
            });
        }
    }
    Ok(deltas)
}

pub(crate) fn generate_lod_index_data(
    vertices: &[Vertex],
    indices: &[u32],
    cancellation: Option<&AtomicBool>,
) -> Result<Vec<Vec<u32>>, String> {
    let mut counts = vec![indices.len() as u32];
    let mut lods = Vec::new();
    let mut positions = Vec::with_capacity(vertices.len().saturating_mul(3));
    for (index, vertex) in vertices.iter().enumerate() {
        if index % 4096 == 0 {
            check_cancelled(cancellation).map_err(|error| error.to_string())?;
        }
        positions.extend_from_slice(&vertex.position);
    }
    for lod in 1..=2 {
        check_cancelled(cancellation).map_err(|error| error.to_string())?;
        let fraction = if lod == 1 { 0.5 } else { 0.25 };
        let target_index_count = ((indices.len() as f32 * fraction).round() as usize / 3) * 3;
        if target_index_count == 0 || target_index_count >= indices.len() {
            continue;
        }
        let mut lod_indices = vec![0_u32; indices.len()];
        let lod_result = simplify(
            &mut lod_indices,
            indices,
            indices.len(),
            &positions,
            vertices.len(),
            12,
            target_index_count,
            0.1 * lod as f32,
            0,
            None,
        );
        check_cancelled(cancellation).map_err(|error| error.to_string())?;
        let mut lod_count = lod_result.unwrap_or_default();
        if lod_count == 0 || lod_count > target_index_count.saturating_mul(11) / 10 {
            lod_count = match simplify_sloppy(
                &mut lod_indices,
                indices,
                indices.len(),
                &positions,
                vertices.len(),
                12,
                None,
                target_index_count,
                0.1 * lod as f32,
                None,
            ) {
                Ok(lod_count) => lod_count,
                Err(error) => {
                    eprintln!("Could not simplify LOD {lod}: {error}");
                    continue;
                }
            };
            check_cancelled(cancellation).map_err(|error| error.to_string())?;
        }
        if lod_count == 0 {
            continue;
        }
        let lod_count = (lod_count / 3) * 3;
        if lod_count == 0 || lod_count >= counts.last().copied().unwrap_or(u32::MAX) as usize {
            continue;
        }
        lod_indices.truncate(lod_count);
        lods.push(lod_indices);
        counts.push(lod_count as u32);
    }
    debug_assert_eq!(counts.len(), lods.len() + 1);
    Ok(lods)
}

fn prepare_obj_mipmaps(
    model: &mut ObjModelData,
    cancellation: Option<&AtomicBool>,
    prepared_bytes: &mut u64,
) -> Result<(Vec<PreparedObjMaterialMipmaps>, Vec<PreparedTextureMipmaps>), String> {
    let mut required = vec![[false; 3]; model.textures.len()];
    let mut material_mipmaps = Vec::with_capacity(model.materials.len());
    for material in &model.materials {
        check_cancelled(cancellation).map_err(|error| error.to_string())?;
        let prepared = PreparedObjMaterialMipmaps::default();
        for (kind, texture) in [
            (0, material.diffuse_texture),
            (1, material.normal_texture),
            (2, material.ambient_texture),
        ] {
            if let Some(texture_index) = texture {
                let flags = required
                    .get_mut(texture_index)
                    .ok_or_else(|| "OBJ material references a missing texture".to_owned())?;
                flags[kind] = true;
            }
        }
        material_mipmaps.push(prepared);
    }

    let mut texture_mipmaps = Vec::new();
    let mut indices = vec![[None; 3]; model.textures.len()];
    for (texture_index, texture) in model.textures.iter_mut().enumerate() {
        for kind in 0..3 {
            if !required[texture_index][kind] {
                continue;
            }
            check_cancelled(cancellation).map_err(|error| error.to_string())?;
            let (is_srgb, is_normal_map, alpha_weighted) = match kind {
                0 => (true, false, true),
                1 => (false, true, false),
                _ => (false, false, false),
            };
            let levels = generate_mip_levels_with_alpha_owned_cancellable(
                texture.rgba.clone(),
                texture.width,
                texture.height,
                is_srgb,
                is_normal_map,
                alpha_weighted,
                cancellation,
            )?;
            let mip_bytes = levels.iter().fold(0_u64, |total, level| {
                total.saturating_add(u64::try_from(level.len()).unwrap_or(u64::MAX))
            });
            reserve_prepared_bytes(prepared_bytes, mip_bytes)?;
            let index = texture_mipmaps.len();
            texture_mipmaps.push(PreparedTextureMipmaps {
                width: texture.width,
                height: texture.height,
                levels,
            });
            indices[texture_index][kind] = Some(index);
        }
        texture.rgba.clear();
    }

    for (material, source) in material_mipmaps.iter_mut().zip(&model.materials) {
        material.diffuse = source.diffuse_texture.and_then(|index| indices[index][0]);
        material.normal = source.normal_texture.and_then(|index| indices[index][1]);
        material.occlusion = source.ambient_texture.and_then(|index| indices[index][2]);
    }

    Ok((material_mipmaps, texture_mipmaps))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepared_asset_contains_only_cpu_data_and_preserves_lod_output() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets")
            .join("models")
            .join("SciFiHelmet")
            .join("glTF")
            .join("SciFiHelmet.gltf");
        let parsed = crate::asset::parse_asset(&path).unwrap();
        let prepared = CpuPreparedAsset::prepare(parsed, None).unwrap();
        let CpuPreparedAsset::Gltf { model, meshes } = prepared else {
            panic!("expected glTF prepared asset");
        };
        assert_eq!(meshes.len(), model.primitives.len());
        assert!(meshes.iter().any(|mesh| !mesh.lod_indices.is_empty()));
        assert!(meshes.iter().all(|mesh| {
            mesh.tangents.len() == mesh.vertex_count as usize
                && mesh.bounds_min.cmple(mesh.bounds_max).all()
        }));
    }

    #[test]
    fn cpu_preparation_stops_when_cancelled() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets")
            .join("models")
            .join("SciFiHelmet")
            .join("glTF")
            .join("SciFiHelmet.gltf");
        let parsed = crate::asset::parse_asset(&path).unwrap();
        let cancellation = AtomicBool::new(true);
        assert!(
            CpuPreparedAsset::prepare(parsed, Some(&cancellation))
                .unwrap_err()
                .contains("cancelled")
        );
    }
}
