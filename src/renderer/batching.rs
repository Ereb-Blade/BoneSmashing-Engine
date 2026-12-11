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
    _padding: [u32; 2],
    morph_info: [u32; 4],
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

    #[cfg(test)]
    pub(crate) fn from_model(model: Mat4, skin_offset: u32, skin_count: u32) -> Self {
        Self::from_model_with_morph(model, skin_offset, skin_count, [0; 4])
    }

    pub(crate) fn from_model_with_morph(
        model: Mat4,
        skin_offset: u32,
        skin_count: u32,
        morph_info: [u32; 4],
    ) -> Self {
        let normal = crate::math::compute_normal_matrix(model).to_cols_array_2d();
        Self {
            model: model.to_cols_array_2d(),
            normal: [
                [normal[0][0], normal[0][1], normal[0][2], 0.0],
                [normal[1][0], normal[1][1], normal[1][2], 0.0],
                [normal[2][0], normal[2][1], normal[2][2], 0.0],
            ],
            skin_info: [skin_offset, skin_count],
            _padding: [0; 2],
            morph_info,
        }
    }

    pub(crate) fn layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<InstanceRaw>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &Self::ATTRIBS,
        }
    }

    #[cfg(test)]
    pub(crate) fn morph_info(&self) -> [u32; 4] {
        self.morph_info
    }
}

pub(crate) type DrawBatch = (MeshId, MaterialId, Range<u32>, bool, usize);
pub(crate) type TransparentObject = (f32, usize, MeshId, MaterialId, InstanceRaw);
pub(crate) type ShadowBatch = (MeshId, MaterialId, Range<u32>);

pub(crate) fn rebuild_draw_batches(
    batches: &HashMap<(MeshId, MaterialId, usize), Vec<InstanceRaw>>,
    shadow_batches: &HashMap<(MeshId, MaterialId), Vec<InstanceRaw>>,
    transparent_objects: &[TransparentObject],
    shadow_maps_enabled: bool,
) -> (
    Vec<InstanceRaw>,
    Vec<InstanceRaw>,
    Vec<DrawBatch>,
    Vec<ShadowBatch>,
) {
    let opaque_instance_count: usize = batches.values().map(Vec::len).sum();
    let mut all_instances = Vec::with_capacity(opaque_instance_count + transparent_objects.len());
    let shadow_instance_count = if shadow_maps_enabled {
        shadow_batches.values().map(Vec::len).sum()
    } else {
        0
    };
    let mut shadow_instances = Vec::with_capacity(shadow_instance_count);
    let mut draw_batches = Vec::with_capacity(batches.len() + transparent_objects.len());
    let mut shadow_draw_batches = Vec::with_capacity(if shadow_maps_enabled {
        shadow_batches.len()
    } else {
        0
    });

    if shadow_maps_enabled {
        let mut sorted = Vec::with_capacity(shadow_batches.len());
        sorted.extend(shadow_batches.iter());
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

    let mut sorted = Vec::with_capacity(batches.len());
    sorted.extend(batches.iter());
    sorted.sort_by_key(|((mesh_id, material_id, lod), _)| (mesh_id.0, material_id.0, *lod));
    for (&(mesh_id, material_id, lod), instances) in sorted {
        if instances.is_empty() {
            continue;
        }
        let start = all_instances.len() as u32;
        let count = instances.len() as u32;
        all_instances.extend_from_slice(instances);
        draw_batches.push((mesh_id, material_id, start..start + count, false, lod));
    }
    for &(_, _, mesh_id, material_id, instance) in transparent_objects {
        let start = all_instances.len() as u32;
        all_instances.push(instance);
        draw_batches.push((mesh_id, material_id, start..start + 1, true, 0));
    }
    (
        all_instances,
        shadow_instances,
        draw_batches,
        shadow_draw_batches,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn morph_metadata_keeps_the_storage_layout_aligned() {
        let instance = InstanceRaw::from_model_with_morph(Mat4::IDENTITY, 3, 4, [12, 5, 24, 6]);

        assert_eq!(instance.morph_info(), [12, 5, 24, 6]);
        assert_eq!(std::mem::size_of::<InstanceRaw>(), 144);
        assert_eq!(std::mem::align_of::<InstanceRaw>(), 4);
    }

    #[test]
    fn instances_with_different_morph_weights_share_the_same_draw_batch() {
        let mesh_id = MeshId(7);
        let material_id = MaterialId(3);
        let instances = vec![
            InstanceRaw::from_model_with_morph(Mat4::IDENTITY, 0, 0, [10, 2, 0, 3]),
            InstanceRaw::from_model_with_morph(Mat4::IDENTITY, 0, 0, [10, 2, 2, 3]),
        ];
        let batches = HashMap::from([((mesh_id, material_id, 0), instances)]);

        let (all_instances, _, draw_batches, _) =
            rebuild_draw_batches(&batches, &HashMap::new(), &[], false);

        assert_eq!(draw_batches, [(mesh_id, material_id, 0..2, false, 0)]);
        assert_eq!(all_instances[0].morph_info(), [10, 2, 0, 3]);
        assert_eq!(all_instances[1].morph_info(), [10, 2, 2, 3]);
    }

    #[test]
    fn morph_metadata_and_skin_range_coexist_in_the_instance_storage_layout() {
        let instance = InstanceRaw::from_model_with_morph(Mat4::IDENTITY, 5, 2, [17, 3, 9, 4]);

        assert_eq!(instance.skin_info, [5, 2]);
        assert_eq!(instance.morph_info(), [17, 3, 9, 4]);
    }
}
