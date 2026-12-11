use glam::Vec3;
use meshopt_pure::{simplify, simplify_sloppy};
use wgpu::util::DeviceExt;

#[cfg(test)]
pub(crate) use crate::asset::mesh::MAX_IMPORTED_TEXTURE_DIMENSION;
use crate::asset::mesh::calculate_tangents;
pub use crate::asset::mesh::{
    MeshData, MorphTargetData, ObjImportError, ObjMaterialData, ObjModelData, ObjPrimitiveData,
    ObjTextureData, SkinVertex, UvSetsVertex, Vertex,
};
#[cfg(test)]
pub(crate) use crate::asset::mesh::{
    calculate_tangents_with_uv, downscale_obj_texture, obj_texture_filename,
};

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct MorphDelta {
    pub(crate) position: [f32; 4],
    pub(crate) normal: [f32; 4],
    pub(crate) tangent: [f32; 4],
}

impl UvSetsVertex {
    const ATTRIBS: [wgpu::VertexAttribute; 2] =
        wgpu::vertex_attr_array![3 => Float32x4, 15 => Float32x4];

    pub fn layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &Self::ATTRIBS,
        }
    }
}

impl SkinVertex {
    const ATTRIBS: [wgpu::VertexAttribute; 2] =
        wgpu::vertex_attr_array![4 => Uint32x4, 5 => Float32x4];

    pub fn layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &Self::ATTRIBS,
        }
    }
}

impl Vertex {
    const ATTRIBS: [wgpu::VertexAttribute; 3] =
        wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x3];

    pub fn layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &Self::ATTRIBS,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct TangentVertex(pub [f32; 4]);

impl TangentVertex {
    const ATTRIBS: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![14 => Float32x4];

    pub fn layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &Self::ATTRIBS,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Mesh {
    pub vertex_buffer: wgpu::Buffer,
    pub skin_buffer: wgpu::Buffer,
    pub tangent_buffer: wgpu::Buffer,
    pub uv_sets_buffer: wgpu::Buffer,
    pub index_buffer: wgpu::Buffer,
    pub num_indices: u32,
    lod_index_buffers: Vec<wgpu::Buffer>,
    lod_index_counts: Vec<u32>,
    pub bounds_min: Vec3,
    pub bounds_max: Vec3,
    pub bounds_center: Vec3,
    pub bounds_radius: f32,
    vertex_count: u32,
    morph_target_offset: u32,
    morph_targets: Vec<MorphTargetData>,
}

pub(crate) fn pack_morph_targets(
    targets: &[MorphTargetData],
    vertex_count: usize,
) -> Result<Vec<MorphDelta>, String> {
    let record_count = targets
        .len()
        .checked_mul(vertex_count)
        .ok_or_else(|| "morph target vertex count overflows address space".to_owned())?;
    let mut deltas = Vec::with_capacity(record_count);
    for (target_index, target) in targets.iter().enumerate() {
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

fn generate_lod_index_data(vertices: &[Vertex], indices: &[u32]) -> Vec<Vec<u32>> {
    let mut counts = vec![indices.len() as u32];
    let mut lods = Vec::new();
    let positions: Vec<f32> = vertices
        .iter()
        .flat_map(|vertex| [vertex.position[0], vertex.position[1], vertex.position[2]])
        .collect();
    for lod in 1..=2 {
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
    lods
}

fn generate_lod_indices(
    device: &wgpu::Device,
    vertices: &[Vertex],
    indices: &[u32],
    label: Option<&str>,
) -> (Vec<wgpu::Buffer>, Vec<u32>) {
    let lods = generate_lod_index_data(vertices, indices);
    let mut counts = Vec::with_capacity(lods.len() + 1);
    counts.push(indices.len() as u32);
    let buffers = lods
        .into_iter()
        .enumerate()
        .map(|(index, lod_indices)| {
            counts.push(lod_indices.len() as u32);
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: label
                    .map(|name| format!("{name} LOD {} index buffer", index + 1))
                    .as_deref(),
                contents: bytemuck::cast_slice(&lod_indices),
                usage: wgpu::BufferUsages::INDEX,
            })
        })
        .collect();
    (buffers, counts)
}

impl Mesh {
    pub(crate) fn has_lod_levels(&self) -> bool {
        !self.lod_index_buffers.is_empty()
    }

    pub(crate) fn lod_index_count(&self, lod: usize) -> u32 {
        self.lod_index_counts
            .get(lod)
            .copied()
            .unwrap_or(self.num_indices)
    }

    pub(crate) fn lod_index_buffer(&self, lod: usize) -> &wgpu::Buffer {
        self.lod_index_buffers
            .get(lod)
            .unwrap_or(&self.index_buffer)
    }

    pub fn from_slices(
        device: &wgpu::Device,
        vertices: &[Vertex],
        indices: &[u32],
        label: Option<&str>,
    ) -> Self {
        let skin_vertices = vec![SkinVertex::default(); vertices.len()];
        let uv_sets = vec![UvSetsVertex::default(); vertices.len()];
        let tangents = calculate_tangents(vertices, indices);
        Self::from_slices_with_skin(
            device,
            vertices,
            &uv_sets,
            &skin_vertices,
            &tangents,
            indices,
            label,
        )
    }

    pub fn from_mesh_data(device: &wgpu::Device, data: &MeshData, label: Option<&str>) -> Self {
        let mut mesh = Self::from_slices_with_skin(
            device,
            &data.vertices,
            &data.uv_sets,
            &data.skin_vertices,
            &data.tangents,
            &data.indices,
            label,
        );
        mesh.morph_targets = data.morph_targets.clone();
        mesh
    }

    fn from_slices_with_skin(
        device: &wgpu::Device,
        vertices: &[Vertex],
        uv_sets: &[UvSetsVertex],
        skin_vertices: &[SkinVertex],
        tangents: &[[f32; 4]],
        indices: &[u32],
        label: Option<&str>,
    ) -> Self {
        let (bounds_min, bounds_max) = Self::mesh_bounds(vertices);
        let bounds_center = (bounds_min + bounds_max) * 0.5;
        let bounds_radius = vertices
            .iter()
            .map(|vertex| Vec3::from(vertex.position).distance(bounds_center))
            .fold(0.0_f32, f32::max);
        let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: label.map(|l| format!("{l} vertex buffer")).as_deref(),
            contents: bytemuck::cast_slice(vertices),
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        });

        let skin_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: label.map(|l| format!("{l} skin buffer")).as_deref(),
            contents: bytemuck::cast_slice(skin_vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });

        let uv_sets_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: label.map(|l| format!("{l} UV sets buffer")).as_deref(),
            contents: bytemuck::cast_slice(uv_sets),
            usage: wgpu::BufferUsages::VERTEX,
        });

        let generated_tangents;
        let tangents = if tangents.len() == vertices.len() {
            tangents
        } else {
            generated_tangents = calculate_tangents(vertices, indices);
            &generated_tangents
        };
        let tangent_vertices: Vec<TangentVertex> =
            tangents.iter().copied().map(TangentVertex).collect();
        let tangent_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: label.map(|l| format!("{l} tangent buffer")).as_deref(),
            contents: bytemuck::cast_slice(&tangent_vertices),
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        });

        let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: label.map(|l| format!("{l} index buffer")).as_deref(),
            contents: bytemuck::cast_slice(indices),
            usage: wgpu::BufferUsages::INDEX,
        });
        let (lod_buffers, mut lod_index_counts) =
            generate_lod_indices(device, vertices, indices, label);
        let mut lod_index_buffers = vec![index_buffer.clone()];
        lod_index_buffers.extend(lod_buffers);
        if lod_index_counts.len() > lod_index_buffers.len() {
            lod_index_counts.truncate(lod_index_buffers.len());
        }

        Self {
            vertex_buffer,
            skin_buffer,
            tangent_buffer,
            uv_sets_buffer,
            index_buffer,
            num_indices: indices.len() as u32,
            lod_index_buffers,
            lod_index_counts,
            bounds_min,
            bounds_max,
            bounds_center,
            bounds_radius,
            vertex_count: vertices.len() as u32,
            morph_target_offset: 0,
            morph_targets: Vec::new(),
        }
    }

    fn mesh_bounds(vertices: &[Vertex]) -> (Vec3, Vec3) {
        let Some(first) = vertices.first() else {
            return (Vec3::ZERO, Vec3::ZERO);
        };
        let first = Vec3::from(first.position);
        vertices
            .iter()
            .skip(1)
            .fold((first, first), |(min, max), vertex| {
                let position = Vec3::from(vertex.position);
                (min.min(position), max.max(position))
            })
    }

    pub(crate) fn set_morph_target_offset(&mut self, offset: u32) {
        self.morph_target_offset = offset;
    }

    pub(crate) fn morph_target_count(&self) -> usize {
        self.morph_targets.len()
    }

    pub(crate) fn morph_target_record_count(&self) -> Option<usize> {
        self.morph_targets
            .len()
            .checked_mul(self.vertex_count as usize)
    }

    pub(crate) fn morph_target_offset(&self) -> u32 {
        self.morph_target_offset
    }

    pub(crate) fn vertex_count(&self) -> u32 {
        self.vertex_count
    }

    pub(crate) fn append_morph_deltas(&self, output: &mut Vec<MorphDelta>) -> Result<(), String> {
        output.extend(pack_morph_targets(
            &self.morph_targets,
            self.vertex_count as usize,
        )?);
        Ok(())
    }

    pub fn cube(device: &wgpu::Device) -> Self {
        Self::from_slices(device, CUBE_VERTICES, CUBE_INDICES, Some("cube"))
    }

    pub fn plane(device: &wgpu::Device, size: f32) -> Self {
        let half = size / 2.0;
        let uv_extent = size;
        let vertices = &[
            Vertex {
                position: [-half, 0.0, half],
                normal: [0.0, 1.0, 0.0],
                color: [1.0, 1.0, 1.0],
                tex_coords: [0.0, uv_extent],
            },
            Vertex {
                position: [half, 0.0, half],
                normal: [0.0, 1.0, 0.0],
                color: [1.0, 1.0, 1.0],
                tex_coords: [uv_extent, uv_extent],
            },
            Vertex {
                position: [half, 0.0, -half],
                normal: [0.0, 1.0, 0.0],
                color: [1.0, 1.0, 1.0],
                tex_coords: [uv_extent, 0.0],
            },
            Vertex {
                position: [-half, 0.0, -half],
                normal: [0.0, 1.0, 0.0],
                color: [1.0, 1.0, 1.0],
                tex_coords: [0.0, 0.0],
            },
        ];
        let indices = &[0, 1, 2, 0, 2, 3];
        Self::from_slices(device, vertices, indices, Some("plane"))
    }

    pub fn sphere(device: &wgpu::Device, longitude_segments: u32, latitude_segments: u32) -> Self {
        assert!(longitude_segments >= 3);
        assert!(latitude_segments >= 2);

        let mut vertices =
            Vec::with_capacity(((longitude_segments + 1) * (latitude_segments + 1)) as usize);
        for latitude in 0..=latitude_segments {
            let v = latitude as f32 / latitude_segments as f32;
            let phi = std::f32::consts::FRAC_PI_2 - v * std::f32::consts::PI;
            let ring_radius = phi.cos();
            for longitude in 0..=longitude_segments {
                let u = longitude as f32 / longitude_segments as f32;
                let theta = u * std::f32::consts::TAU;
                let normal = [
                    ring_radius * theta.cos(),
                    phi.sin(),
                    ring_radius * theta.sin(),
                ];
                vertices.push(Vertex {
                    position: normal,
                    normal,
                    color: [1.0; 3],
                    tex_coords: [u, v],
                });
            }
        }

        let mut indices = Vec::with_capacity((longitude_segments * latitude_segments * 6) as usize);
        let row_width = longitude_segments + 1;
        for latitude in 0..latitude_segments {
            for longitude in 0..longitude_segments {
                let upper_left = latitude * row_width + longitude;
                let upper_right = upper_left + 1;
                let lower_left = upper_left + row_width;
                let lower_right = lower_left + 1;
                indices.extend_from_slice(&[
                    upper_left,
                    upper_right,
                    lower_left,
                    upper_right,
                    lower_right,
                    lower_left,
                ]);
            }
        }
        Self::from_slices(device, &vertices, &indices, Some("smooth sphere"))
    }
}

pub const CUBE_VERTICES: &[Vertex] = &[
    // Передняя грань (+Z)
    Vertex {
        position: [-0.5, -0.5, 0.5],
        normal: [0.0, 0.0, 1.0],
        color: [1.0, 1.0, 1.0],
        tex_coords: [0.0, 1.0],
    },
    Vertex {
        position: [0.5, -0.5, 0.5],
        normal: [0.0, 0.0, 1.0],
        color: [1.0, 1.0, 1.0],
        tex_coords: [1.0, 1.0],
    },
    Vertex {
        position: [0.5, 0.5, 0.5],
        normal: [0.0, 0.0, 1.0],
        color: [1.0, 1.0, 1.0],
        tex_coords: [1.0, 0.0],
    },
    Vertex {
        position: [-0.5, 0.5, 0.5],
        normal: [0.0, 0.0, 1.0],
        color: [1.0, 1.0, 1.0],
        tex_coords: [0.0, 0.0],
    },
    // Задняя грань (-Z)
    Vertex {
        position: [0.5, -0.5, -0.5],
        normal: [0.0, 0.0, -1.0],
        color: [1.0, 1.0, 1.0],
        tex_coords: [0.0, 1.0],
    },
    Vertex {
        position: [-0.5, -0.5, -0.5],
        normal: [0.0, 0.0, -1.0],
        color: [1.0, 1.0, 1.0],
        tex_coords: [1.0, 1.0],
    },
    Vertex {
        position: [-0.5, 0.5, -0.5],
        normal: [0.0, 0.0, -1.0],
        color: [1.0, 1.0, 1.0],
        tex_coords: [1.0, 0.0],
    },
    Vertex {
        position: [0.5, 0.5, -0.5],
        normal: [0.0, 0.0, -1.0],
        color: [1.0, 1.0, 1.0],
        tex_coords: [0.0, 0.0],
    },
    // Правая грань (+X)
    Vertex {
        position: [0.5, -0.5, 0.5],
        normal: [1.0, 0.0, 0.0],
        color: [1.0, 1.0, 1.0],
        tex_coords: [0.0, 1.0],
    },
    Vertex {
        position: [0.5, -0.5, -0.5],
        normal: [1.0, 0.0, 0.0],
        color: [1.0, 1.0, 1.0],
        tex_coords: [1.0, 1.0],
    },
    Vertex {
        position: [0.5, 0.5, -0.5],
        normal: [1.0, 0.0, 0.0],
        color: [1.0, 1.0, 1.0],
        tex_coords: [1.0, 0.0],
    },
    Vertex {
        position: [0.5, 0.5, 0.5],
        normal: [1.0, 0.0, 0.0],
        color: [1.0, 1.0, 1.0],
        tex_coords: [0.0, 0.0],
    },
    // Левая грань (-X)
    Vertex {
        position: [-0.5, -0.5, -0.5],
        normal: [-1.0, 0.0, 0.0],
        color: [1.0, 1.0, 1.0],
        tex_coords: [0.0, 1.0],
    },
    Vertex {
        position: [-0.5, -0.5, 0.5],
        normal: [-1.0, 0.0, 0.0],
        color: [1.0, 1.0, 1.0],
        tex_coords: [1.0, 1.0],
    },
    Vertex {
        position: [-0.5, 0.5, 0.5],
        normal: [-1.0, 0.0, 0.0],
        color: [1.0, 1.0, 1.0],
        tex_coords: [1.0, 0.0],
    },
    Vertex {
        position: [-0.5, 0.5, -0.5],
        normal: [-1.0, 0.0, 0.0],
        color: [1.0, 1.0, 1.0],
        tex_coords: [0.0, 0.0],
    },
    // Верхняя грань (+Y)
    Vertex {
        position: [-0.5, 0.5, 0.5],
        normal: [0.0, 1.0, 0.0],
        color: [1.0, 1.0, 1.0],
        tex_coords: [0.0, 1.0],
    },
    Vertex {
        position: [0.5, 0.5, 0.5],
        normal: [0.0, 1.0, 0.0],
        color: [1.0, 1.0, 1.0],
        tex_coords: [1.0, 1.0],
    },
    Vertex {
        position: [0.5, 0.5, -0.5],
        normal: [0.0, 1.0, 0.0],
        color: [1.0, 1.0, 1.0],
        tex_coords: [1.0, 0.0],
    },
    Vertex {
        position: [-0.5, 0.5, -0.5],
        normal: [0.0, 1.0, 0.0],
        color: [1.0, 1.0, 1.0],
        tex_coords: [0.0, 0.0],
    },
    // Нижняя грань (-Y)
    Vertex {
        position: [-0.5, -0.5, -0.5],
        normal: [0.0, -1.0, 0.0],
        color: [1.0, 1.0, 1.0],
        tex_coords: [0.0, 1.0],
    },
    Vertex {
        position: [0.5, -0.5, -0.5],
        normal: [0.0, -1.0, 0.0],
        color: [1.0, 1.0, 1.0],
        tex_coords: [1.0, 1.0],
    },
    Vertex {
        position: [0.5, -0.5, 0.5],
        normal: [0.0, -1.0, 0.0],
        color: [1.0, 1.0, 1.0],
        tex_coords: [1.0, 0.0],
    },
    Vertex {
        position: [-0.5, -0.5, 0.5],
        normal: [0.0, -1.0, 0.0],
        color: [1.0, 1.0, 1.0],
        tex_coords: [0.0, 0.0],
    },
];

pub const CUBE_INDICES: &[u32] = &[
    0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7, 8, 9, 10, 8, 10, 11, 12, 13, 14, 12, 14, 15, 16, 17, 18,
    16, 18, 19, 20, 21, 22, 20, 22, 23,
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn sci_fi_helmet_generates_smaller_lod_meshes() {
        let model_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets")
            .join("models")
            .join("SciFiHelmet")
            .join("glTF")
            .join("SciFiHelmet.gltf");
        let crate::asset::ParsedAsset::Gltf(model) =
            crate::asset::parse_asset(&model_path).expect("SciFi Helmet asset")
        else {
            panic!("SciFi Helmet must load as glTF");
        };
        let primitive = &model.primitives[0].mesh;
        let lods = generate_lod_index_data(&primitive.vertices, &primitive.indices);

        assert_eq!(
            lods.len(),
            2,
            "generated LOD index counts: {:?}",
            lods.iter().map(Vec::len).collect::<Vec<_>>()
        );
        assert!(lods[0].len() < primitive.indices.len() / 2);
        assert!(lods[1].len() < lods[0].len());
        assert!(lods.iter().all(|indices| indices.len() % 3 == 0));
    }

    #[test]
    fn mesh_bounds_cover_all_vertices() {
        let vertices = [
            Vertex {
                position: [-2.0, 1.0, 4.0],
                normal: [0.0; 3],
                color: [0.0; 3],
                tex_coords: [0.0; 2],
            },
            Vertex {
                position: [3.0, -1.0, 0.5],
                normal: [0.0; 3],
                color: [0.0; 3],
                tex_coords: [0.0; 2],
            },
        ];

        let (min, max) = Mesh::mesh_bounds(&vertices);
        assert_eq!(min, Vec3::new(-2.0, -1.0, 0.5));
        assert_eq!(max, Vec3::new(3.0, 1.0, 4.0));
    }

    #[test]
    fn packs_all_morph_targets_in_source_vertex_order() {
        let targets = [
            MorphTargetData {
                name: "position".to_owned(),
                positions: [[1.0, 0.0, 0.0], [2.0, 0.0, 0.0]].to_vec(),
                normals: None,
                tangents: None,
            },
            MorphTargetData {
                name: "normal-tangent".to_owned(),
                positions: [[0.0, 1.0, 0.0], [0.0, 2.0, 0.0]].to_vec(),
                normals: Some([[0.0, 0.0, 1.0], [0.0, 0.0, 2.0]].to_vec()),
                tangents: Some([[1.0, 0.0, 0.0], [2.0, 0.0, 0.0]].to_vec()),
            },
        ];

        let packed = pack_morph_targets(&targets, 2).unwrap();

        assert_eq!(packed.len(), 4);
        assert_eq!(packed[0].position, [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(packed[1].position, [2.0, 0.0, 0.0, 0.0]);
        assert_eq!(packed[0].normal, [0.0; 4]);
        assert_eq!(packed[2].position, [0.0, 1.0, 0.0, 0.0]);
        assert_eq!(packed[3].normal, [0.0, 0.0, 2.0, 0.0]);
        assert_eq!(packed[3].tangent, [2.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn indexed_vertex_values_select_the_matching_morph_delta() {
        let target = MorphTargetData {
            name: "indexed".to_owned(),
            positions: [[10.0, 0.0, 0.0], [20.0, 0.0, 0.0], [30.0, 0.0, 0.0]].to_vec(),
            normals: None,
            tangents: None,
        };
        let indices = [2_u32, 0, 1];
        let packed = pack_morph_targets(&[target], 3).unwrap();

        assert_eq!(packed[indices[0] as usize].position[0], 30.0);
        assert_eq!(packed[indices[1] as usize].position[0], 10.0);
        assert_eq!(packed[indices[2] as usize].position[0], 20.0);
    }

    #[test]
    fn rejects_morph_channels_that_do_not_match_mesh_vertices() {
        let target = MorphTargetData {
            name: "invalid".to_owned(),
            positions: [[1.0, 0.0, 0.0]].to_vec(),
            normals: None,
            tangents: None,
        };

        assert!(pack_morph_targets(&[target], 2).is_err());
        assert!(pack_morph_targets(&[], 3).unwrap().is_empty());
    }

    fn triangle_model(name: &str) -> tobj::Model {
        let mesh = tobj::Mesh {
            positions: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            indices: vec![0, 1, 2],
            ..Default::default()
        };
        tobj::Model::new(mesh, name.to_owned())
    }

    #[test]
    fn generates_missing_normals_and_texture_coordinates() {
        let data = MeshData::from_obj_models(&[triangle_model("triangle")]).unwrap();

        assert_eq!(data.vertices.len(), 3);
        assert_eq!(data.indices, [0, 1, 2]);
        assert_eq!(data.vertices[0].normal, [0.0, 0.0, 1.0]);
        assert_eq!(data.vertices[0].tex_coords, [0.0, 0.0]);
    }

    #[test]
    fn generates_tangent_frame_from_triangle_uvs() {
        let vertices = [
            Vertex {
                position: [0.0, 0.0, 0.0],
                normal: [0.0, 0.0, 1.0],
                color: [1.0; 3],
                tex_coords: [0.0, 0.0],
            },
            Vertex {
                position: [1.0, 0.0, 0.0],
                normal: [0.0, 0.0, 1.0],
                color: [1.0; 3],
                tex_coords: [1.0, 0.0],
            },
            Vertex {
                position: [0.0, 1.0, 0.0],
                normal: [0.0, 0.0, 1.0],
                color: [1.0; 3],
                tex_coords: [0.0, 1.0],
            },
        ];
        let tangents = calculate_tangents(&vertices, &[0, 1, 2]);

        assert_eq!(tangents.len(), vertices.len());
        for tangent in tangents {
            assert!((tangent[0] - 1.0).abs() < 1e-5);
            assert!(tangent[1].abs() < 1e-5);
            assert!(tangent[2].abs() < 1e-5);
            assert_eq!(tangent[3], 1.0);
        }
    }

    #[test]
    fn generates_tangent_frame_from_selected_uv_set() {
        let vertices = [
            Vertex {
                position: [0.0, 0.0, 0.0],
                normal: [0.0, 0.0, 1.0],
                color: [1.0; 3],
                tex_coords: [0.0, 0.0],
            },
            Vertex {
                position: [1.0, 0.0, 0.0],
                normal: [0.0, 0.0, 1.0],
                color: [1.0; 3],
                tex_coords: [1.0, 0.0],
            },
            Vertex {
                position: [0.0, 1.0, 0.0],
                normal: [0.0, 0.0, 1.0],
                color: [1.0; 3],
                tex_coords: [0.0, 1.0],
            },
        ];
        let uv_set = [[0.0, 0.0], [0.0, 1.0], [1.0, 0.0]];
        let tangents = calculate_tangents_with_uv(&vertices, &uv_set, &[0, 1, 2]);

        assert!(tangents.iter().all(|tangent| tangent[0].abs() < 1e-5));
        assert!(
            tangents
                .iter()
                .all(|tangent| (tangent[1] - 1.0).abs() < 1e-5)
        );
        assert!(tangents.iter().all(|tangent| tangent[2].abs() < 1e-5));
    }

    #[test]
    fn combines_models_with_u32_indices() {
        let data = MeshData::from_obj_models(&[triangle_model("first"), triangle_model("second")])
            .unwrap();

        assert_eq!(data.vertices.len(), 6);
        assert_eq!(data.indices, [0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn rejects_out_of_range_indices() {
        let mut model = triangle_model("invalid");
        model.mesh.indices[2] = 3;

        assert!(MeshData::from_obj_models(&[model]).is_err());
    }

    #[test]
    fn rejects_empty_meshes() {
        let model = tobj::Model::new(tobj::Mesh::default(), "empty".to_owned());

        assert!(MeshData::from_obj_models(&[model]).is_err());
    }

    #[test]
    fn loads_sample_obj_file() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets")
            .join("models")
            .join("sample.obj");
        let data = MeshData::load_obj(path).unwrap();

        assert_eq!(data.indices.len(), 18);
        assert_eq!(data.vertices.len(), 5);
    }

    #[test]
    fn loads_obj_materials_textures_and_material_groups() {
        let directory = std::env::temp_dir().join(format!(
            "bone-smashing-obj-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&directory).unwrap();
        let obj_path = directory.join("model.obj");
        std::fs::write(
            &obj_path,
            "mtllib model.mtl\n\
             o wall\n\
             v 0 0 0\n\
             v 1 0 0\n\
             v 0 1 0\n\
             vt 0 0\n\
             vt 1 0\n\
             vt 0 1\n\
             vn 0 0 1\n\
             usemtl brick\n\
             f 1/1/1 2/2/1 3/3/1\n\
             o roof\n\
             usemtl roof_material\n\
             f 1/1/1 3/3/1 2/2/1\n",
        )
        .unwrap();
        std::fs::write(
            directory.join("model.mtl"),
            "newmtl brick\n\
             Kd 0.8 0.7 0.6\n\
             Ks 0.4 0.4 0.4\n\
             Ns 64\n\
             map_Kd -s 1 1 1 albedo.png\n\
             map_Bump normal.png\n\
             newmtl roof_material\n\
             Kd 0.2 0.3 0.4\n\
             map_Ka roof_ao.png\n",
        )
        .unwrap();
        let image = image::RgbaImage::from_raw(1, 2, vec![255, 0, 0, 255, 0, 0, 255, 255]).unwrap();
        image.save(directory.join("albedo.png")).unwrap();
        image.save(directory.join("albedo_occlusion.png")).unwrap();
        image.save(directory.join("roof_ao.png")).unwrap();
        image.save(directory.join("normal.png")).unwrap();

        let model = ObjModelData::load(&obj_path).unwrap();

        assert_eq!(model.primitive_count(), 2);
        assert_eq!(model.materials.len(), 2);
        let brick = model
            .materials
            .iter()
            .find(|material| material.name == "brick")
            .unwrap();
        assert_eq!(brick.diffuse_texture, Some(0));
        assert_eq!(brick.ambient_texture, Some(1));
        assert_eq!(brick.normal_texture, Some(2));
        assert_eq!(
            model
                .materials
                .iter()
                .find(|material| material.name == "roof_material")
                .unwrap()
                .ambient_texture,
            Some(3)
        );
        assert_eq!(model.textures.len(), 4);
        assert_eq!(model.textures[0].rgba, [0, 0, 255, 255, 255, 0, 0, 255]);
        assert!(
            model
                .primitives
                .iter()
                .all(|primitive| primitive.material_index.is_some())
        );
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn parses_obj_texture_options_and_filenames_with_spaces() {
        assert_eq!(
            obj_texture_filename("-s 1 1 1 \"albedo map.png\""),
            Some("albedo map.png".to_owned())
        );
        assert_eq!(
            obj_texture_filename("textures/albedo map.png"),
            Some("textures/albedo map.png".to_owned())
        );
        assert_eq!(obj_texture_filename("-halo"), None);
    }

    #[test]
    fn preserves_obj_texture_quality_up_to_4096_pixels_without_upscaling() {
        let small = image::DynamicImage::ImageRgba8(image::RgbaImage::new(2, 1));
        let small = downscale_obj_texture(small);
        assert_eq!((small.width(), small.height()), (2, 1));

        let large = image::DynamicImage::ImageRgba8(image::RgbaImage::new(
            MAX_IMPORTED_TEXTURE_DIMENSION + 1,
            1,
        ));
        let large = downscale_obj_texture(large);
        assert_eq!(
            (large.width(), large.height()),
            (MAX_IMPORTED_TEXTURE_DIMENSION, 1)
        );
    }
}
