use std::collections::HashMap;
use std::ops::Range;

use glam::Mat4;

use crate::core::{MaterialId, MeshId};

#[repr(C)]
#[derive(Copy, Clone, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct InstanceRaw {
    model: [[f32; 4]; 4],
    normal: [[f32; 4]; 3],
    skin_info: [u32; 2],
}

impl InstanceRaw {
    pub(crate) const ATTRIBS: [wgpu::VertexAttribute; 8] = wgpu::vertex_attr_array![
        6 => Float32x4,
        7 => Float32x4,
        8 => Float32x4,
        9 => Float32x4,
        10 => Float32x4,
        11 => Float32x4,
        12 => Float32x4,
        13 => Uint32x2,
    ];

    pub(crate) fn from_model(model: Mat4, skin_offset: u32, skin_count: u32) -> Self {
        let normal = crate::math::compute_normal_matrix(model).to_cols_array_2d();
        Self {
            model: model.to_cols_array_2d(),
            normal: [
                [normal[0][0], normal[0][1], normal[0][2], 0.0],
                [normal[1][0], normal[1][1], normal[1][2], 0.0],
                [normal[2][0], normal[2][1], normal[2][2], 0.0],
            ],
            skin_info: [skin_offset, skin_count],
        }
    }

    pub(crate) fn layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<InstanceRaw>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &Self::ATTRIBS,
        }
    }
}

pub(crate) type DrawBatch = (MeshId, MaterialId, Range<u32>, bool);
pub(crate) type TransparentObject = (f32, usize, MeshId, MaterialId, InstanceRaw);
pub(crate) type ShadowBatch = (MeshId, MaterialId, Range<u32>);

pub(crate) fn rebuild_draw_batches(
    batches: &HashMap<(MeshId, MaterialId), Vec<InstanceRaw>>,
    shadow_batches: &HashMap<(MeshId, MaterialId), Vec<InstanceRaw>>,
    transparent_objects: &[TransparentObject],
    shadow_maps_enabled: bool,
) -> (
    Vec<InstanceRaw>,
    Vec<InstanceRaw>,
    Vec<DrawBatch>,
    Vec<ShadowBatch>,
) {
    let mut all_instances = Vec::new();
    let mut shadow_instances = Vec::new();
    let mut draw_batches = Vec::new();
    let mut shadow_draw_batches = Vec::new();

    if shadow_maps_enabled {
        let mut sorted: Vec<_> = shadow_batches.iter().collect();
        sorted.sort_by_key(|((mesh_id, material_id), _)| (mesh_id.0, material_id.0));
        for (&(mesh_id, material_id), instances) in sorted {
            if instances.is_empty() {
                continue;
            }
            let start = shadow_instances.len() as u32;
            let count = instances.len() as u32;
            shadow_instances.extend_from_slice(instances);
            shadow_draw_batches.push((mesh_id, material_id, start..start + count));
        }
    }

    let mut sorted: Vec<_> = batches.iter().collect();
    sorted.sort_by_key(|((mesh_id, material_id), _)| (mesh_id.0, material_id.0));
    for (&(mesh_id, material_id), instances) in sorted {
        if instances.is_empty() {
            continue;
        }
        let start = all_instances.len() as u32;
        let count = instances.len() as u32;
        all_instances.extend_from_slice(instances);
        draw_batches.push((mesh_id, material_id, start..start + count, false));
    }
    for &(_, _, mesh_id, material_id, instance) in transparent_objects {
        let start = all_instances.len() as u32;
        all_instances.push(instance);
        draw_batches.push((mesh_id, material_id, start..start + 1, true));
    }
    (
        all_instances,
        shadow_instances,
        draw_batches,
        shadow_draw_batches,
    )
}
