use std::{
    cell::RefCell,
    collections::HashMap,
    error::Error,
    fmt,
    io::{BufRead, Cursor, Read},
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

use crate::asset::{
    ImportBudget, MAX_ASSET_FILE_SIZE, MAX_IMPORT_TOTAL_SIZE, check_cancelled,
    read_bounded_resource_with_limit_cancellable,
};

pub const MAX_IMPORTED_TEXTURE_DIMENSION: u32 = 4096;
const MAX_IMPORTED_OBJ_RAW_BYTES: u64 = 128 * 1024 * 1024;
const MAX_IMPORTED_OBJ_MIPMAP_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Debug)]
pub struct MeshData {
    pub vertices: Vec<Vertex>,
    pub uv_sets: Vec<UvSetsVertex>,
    pub indices: Vec<u32>,
    pub skin_vertices: Vec<SkinVertex>,
    pub tangents: Vec<[f32; 4]>,
    pub morph_targets: Vec<MorphTargetData>,
}

#[derive(Clone, Debug)]
pub struct MorphTargetData {
    pub name: String,
    pub positions: Vec<[f32; 3]>,
    pub normals: Option<Vec<[f32; 3]>>,
    pub tangents: Option<Vec<[f32; 3]>>,
}

#[derive(Debug)]
pub struct ObjTextureData {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Debug)]
pub struct ObjMaterialData {
    pub name: String,
    pub diffuse: [f32; 3],
    pub specular: [f32; 3],
    pub shininess: f32,
    pub dissolve: f32,
    pub diffuse_texture: Option<usize>,
    pub ambient_texture: Option<usize>,
    pub normal_texture: Option<usize>,
}

#[derive(Debug)]
pub struct ObjPrimitiveData {
    pub name: String,
    pub mesh: MeshData,
    pub material_index: Option<usize>,
}

#[derive(Debug)]
pub struct ObjModelData {
    pub materials: Vec<ObjMaterialData>,
    pub textures: Vec<ObjTextureData>,
    pub primitives: Vec<ObjPrimitiveData>,
}

impl ObjModelData {
    pub fn load(path: impl AsRef<Path>) -> Result<Self, ObjImportError> {
        Self::load_cancellable(path, None)
    }

    pub(crate) fn load_cancellable(
        path: impl AsRef<Path>,
        cancellation: Option<&AtomicBool>,
    ) -> Result<Self, ObjImportError> {
        let path = path.as_ref();
        let mut budget = ImportBudget::new(MAX_IMPORT_TOTAL_SIZE);
        let (models, materials) = load_obj_models_cancellable(path, &mut budget, cancellation)?;
        let texture_directory = path.parent().unwrap_or_else(|| Path::new("."));
        let mut textures = Vec::new();
        let mut texture_cache = HashMap::new();
        let mut total_raw_bytes = 0_u64;
        let mut total_mipmap_bytes = 0_u64;
        let mut loaded_materials = Vec::with_capacity(materials.len());

        for material in materials {
            check_obj_import_cancelled(cancellation)?;
            let mut load_texture = |filename: Option<String>,
                                    cache: &mut HashMap<PathBuf, usize>,
                                    textures: &mut Vec<ObjTextureData>,
                                    raw_bytes: &mut u64,
                                    mipmap_bytes: &mut u64|
             -> Result<Option<usize>, ObjImportError> {
                let Some(filename) = filename else {
                    return Ok(None);
                };
                let Some(filename) = obj_texture_filename(&filename) else {
                    return Ok(None);
                };
                let texture_path = PathBuf::from(filename);
                let texture_path = if texture_path.is_absolute() {
                    texture_path
                } else {
                    texture_directory.join(texture_path)
                };
                let texture_path = std::fs::canonicalize(&texture_path).map_err(|error| {
                    ObjImportError::Invalid(format!(
                        "material '{}' texture {} could not be found: {error}",
                        material.name,
                        texture_path.display()
                    ))
                })?;
                if let Some(&index) = cache.get(&texture_path) {
                    return Ok(Some(index));
                }

                let encoded = read_bounded_resource_with_limit_cancellable(
                    &texture_path,
                    &mut budget,
                    MAX_ASSET_FILE_SIZE,
                    cancellation,
                )
                .map_err(|error| {
                    ObjImportError::Invalid(format!(
                        "material '{}' texture {} could not be read: {error}",
                        material.name,
                        texture_path.display()
                    ))
                })?;
                check_obj_import_cancelled(cancellation)?;
                let image = image::load_from_memory(&encoded).map_err(|error| {
                    ObjImportError::Invalid(format!(
                        "material '{}' texture {} could not be decoded: {error}",
                        material.name,
                        texture_path.display()
                    ))
                })?;
                check_obj_import_cancelled(cancellation)?;
                let image = downscale_obj_texture(image);
                let image = image.to_rgba8();
                let image = image::imageops::flip_vertical(&image);
                let raw_bytes_for_texture = u64::try_from(image.as_raw().len()).unwrap_or(u64::MAX);
                let mipmap_bytes_for_texture =
                    obj_texture_mipmap_bytes(image.width(), image.height());
                let next_raw_bytes = raw_bytes.saturating_add(raw_bytes_for_texture);
                let next_mipmap_bytes = mipmap_bytes.saturating_add(mipmap_bytes_for_texture);
                if next_raw_bytes > MAX_IMPORTED_OBJ_RAW_BYTES {
                    return Err(ObjImportError::Invalid(format!(
                        "OBJ texture import exceeds the {} MiB raw image budget",
                        MAX_IMPORTED_OBJ_RAW_BYTES / (1024 * 1024)
                    )));
                }
                if next_mipmap_bytes > MAX_IMPORTED_OBJ_MIPMAP_BYTES {
                    return Err(ObjImportError::Invalid(format!(
                        "OBJ texture import exceeds the {} MiB mipmap budget",
                        MAX_IMPORTED_OBJ_MIPMAP_BYTES / (1024 * 1024)
                    )));
                }
                *raw_bytes = next_raw_bytes;
                *mipmap_bytes = next_mipmap_bytes;
                let index = textures.len();
                textures.push(ObjTextureData {
                    width: image.width(),
                    height: image.height(),
                    rgba: image.into_raw(),
                });
                cache.insert(texture_path, index);
                Ok(Some(index))
            };

            let diffuse_texture = load_texture(
                material.diffuse_texture.clone(),
                &mut texture_cache,
                &mut textures,
                &mut total_raw_bytes,
                &mut total_mipmap_bytes,
            )?;
            let ambient_texture = if let Some(filename) = material.ambient_texture.clone() {
                load_texture(
                    Some(filename),
                    &mut texture_cache,
                    &mut textures,
                    &mut total_raw_bytes,
                    &mut total_mipmap_bytes,
                )?
            } else {
                let inferred_filename = material
                    .diffuse_texture
                    .as_deref()
                    .and_then(obj_texture_filename)
                    .and_then(|filename| {
                        inferred_obj_occlusion_filename(filename, texture_directory)
                    });
                if let Some(filename) = inferred_filename {
                    load_texture(
                        Some(filename),
                        &mut texture_cache,
                        &mut textures,
                        &mut total_raw_bytes,
                        &mut total_mipmap_bytes,
                    )?
                } else {
                    None
                }
            };
            let normal_texture = load_texture(
                material.normal_texture,
                &mut texture_cache,
                &mut textures,
                &mut total_raw_bytes,
                &mut total_mipmap_bytes,
            )?;

            loaded_materials.push(ObjMaterialData {
                name: material.name.clone(),
                diffuse: material.diffuse.unwrap_or([1.0; 3]),
                specular: material.specular.unwrap_or([1.0; 3]),
                shininess: material.shininess.unwrap_or(32.0),
                dissolve: material.dissolve.unwrap_or(1.0),
                diffuse_texture,
                ambient_texture,
                normal_texture,
            });
        }

        let mut primitives = Vec::with_capacity(models.len());
        for model in &models {
            check_obj_import_cancelled(cancellation)?;
            if model
                .mesh
                .material_id
                .is_some_and(|index| index >= loaded_materials.len())
            {
                return Err(ObjImportError::Invalid(format!(
                    "model '{}' references an unknown MTL material",
                    model.name
                )));
            }
            primitives.push(ObjPrimitiveData {
                name: model.name.clone(),
                mesh: MeshData::from_obj_models_cancellable(
                    std::slice::from_ref(model),
                    cancellation,
                )?,
                material_index: model.mesh.material_id,
            });
        }

        if primitives.is_empty() {
            return Err(ObjImportError::Invalid(
                "file does not contain any triangle meshes".to_owned(),
            ));
        }

        Ok(Self {
            materials: loaded_materials,
            textures,
            primitives,
        })
    }

    pub fn primitive_count(&self) -> usize {
        self.primitives.len()
    }
}

pub(crate) fn obj_texture_filename(value: &str) -> Option<String> {
    let tokens = value.split_whitespace().collect::<Vec<_>>();
    let mut index = 0;
    while index < tokens.len() && tokens[index].starts_with('-') {
        let option = tokens[index];
        index += 1;
        match option {
            "-s" | "-o" | "-t" => {
                let mut consumed = 0;
                while consumed < 3
                    && tokens
                        .get(index)
                        .is_some_and(|token| token.parse::<f32>().is_ok())
                {
                    index += 1;
                    consumed += 1;
                }
            }
            "-mm" => {
                for _ in 0..2 {
                    if tokens
                        .get(index)
                        .is_some_and(|token| token.parse::<f32>().is_ok())
                    {
                        index += 1;
                    }
                }
            }
            "-bm" | "-boost" | "-texres" | "-imfchan" | "-type" | "-clamp" | "-blendu"
            | "-blendv" | "-cc" | "-colorspace" => {
                if index < tokens.len() {
                    index += 1;
                }
            }
            "-halo" => {}
            _ => return Some(value.trim().trim_matches('"').to_owned()),
        }
    }
    let filename = tokens[index..].join(" ");
    let filename = filename.trim().trim_matches('"').to_owned();
    (!filename.is_empty()).then_some(filename)
}

fn inferred_obj_occlusion_filename(
    diffuse_filename: String,
    texture_directory: &Path,
) -> Option<String> {
    let path = Path::new(&diffuse_filename);
    let stem = path.file_stem()?.to_str()?;
    let extension = path.extension()?.to_str()?;
    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    ["_occlusion", "_ao"].into_iter().find_map(|suffix| {
        let filename = parent.join(format!("{stem}{suffix}.{extension}"));
        texture_directory
            .join(&filename)
            .is_file()
            .then(|| filename.to_string_lossy().into_owned())
    })
}

pub(crate) fn downscale_obj_texture(image: image::DynamicImage) -> image::DynamicImage {
    if image.width() > MAX_IMPORTED_TEXTURE_DIMENSION
        || image.height() > MAX_IMPORTED_TEXTURE_DIMENSION
    {
        image.thumbnail(
            MAX_IMPORTED_TEXTURE_DIMENSION,
            MAX_IMPORTED_TEXTURE_DIMENSION,
        )
    } else {
        image
    }
}

fn obj_texture_mipmap_bytes(width: u32, height: u32) -> u64 {
    let mut bytes = 0_u64;
    let mut mip_width = width;
    let mut mip_height = height;
    while mip_width > 0 && mip_height > 0 {
        bytes = bytes.saturating_add(
            u64::from(mip_width)
                .saturating_mul(u64::from(mip_height))
                .saturating_mul(4),
        );
        mip_width = (mip_width / 2).max(1);
        mip_height = (mip_height / 2).max(1);
        if mip_width == 1 && mip_height == 1 {
            break;
        }
    }
    bytes
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct UvSetsVertex(pub [[f32; 4]; 2]);

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct SkinVertex {
    pub joints: [u32; 4],
    pub weights: [f32; 4],
}

#[derive(Debug)]
pub enum ObjImportError {
    Load(tobj::LoadError),
    Invalid(String),
}

impl fmt::Display for ObjImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Load(error) => write!(f, "failed to load OBJ: {error}"),
            Self::Invalid(message) => write!(f, "invalid OBJ mesh: {message}"),
        }
    }
}

impl Error for ObjImportError {}

struct CancellableBufRead<'a, R> {
    inner: R,
    cancellation: Option<&'a AtomicBool>,
}

impl<'a, R> CancellableBufRead<'a, R> {
    fn new(inner: R, cancellation: Option<&'a AtomicBool>) -> Self {
        Self {
            inner,
            cancellation,
        }
    }
}

impl<R: Read> Read for CancellableBufRead<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        check_cancelled(self.cancellation)?;
        let bytes_read = self.inner.read(buffer)?;
        check_cancelled(self.cancellation)?;
        Ok(bytes_read)
    }
}

impl<R: BufRead> BufRead for CancellableBufRead<'_, R> {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        check_cancelled(self.cancellation)?;
        let buffer = self.inner.fill_buf()?;
        check_cancelled(self.cancellation)?;
        Ok(buffer)
    }

    fn consume(&mut self, amount: usize) {
        self.inner.consume(amount);
    }
}

fn load_obj_models(
    path: &Path,
    budget: &mut ImportBudget,
) -> Result<(Vec<tobj::Model>, Vec<tobj::Material>), ObjImportError> {
    load_obj_models_with_limit(path, budget, MAX_ASSET_FILE_SIZE)
}

fn load_obj_models_cancellable(
    path: &Path,
    budget: &mut ImportBudget,
    cancellation: Option<&AtomicBool>,
) -> Result<(Vec<tobj::Model>, Vec<tobj::Material>), ObjImportError> {
    load_obj_models_with_limit_cancellable(path, budget, MAX_ASSET_FILE_SIZE, cancellation)
}

fn load_obj_models_with_limit(
    path: &Path,
    budget: &mut ImportBudget,
    max_file_size: u64,
) -> Result<(Vec<tobj::Model>, Vec<tobj::Material>), ObjImportError> {
    load_obj_models_with_limit_cancellable(path, budget, max_file_size, None)
}

fn load_obj_models_with_limit_cancellable(
    path: &Path,
    budget: &mut ImportBudget,
    max_file_size: u64,
    cancellation: Option<&AtomicBool>,
) -> Result<(Vec<tobj::Model>, Vec<tobj::Material>), ObjImportError> {
    let source =
        read_bounded_resource_with_limit_cancellable(path, budget, max_file_size, cancellation)
            .map_err(|error| ObjImportError::Invalid(format!("{}: {error}", path.display())))?;
    let mut reader = CancellableBufRead::new(Cursor::new(source), cancellation);
    let budget = RefCell::new(budget);
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let (models, materials) =
        tobj::load_obj_buf(&mut reader, &tobj::GPU_LOAD_OPTIONS, |material_path| {
            let full_path = parent.join(material_path);
            let mut budget_guard = budget.borrow_mut();
            let data = read_bounded_resource_with_limit_cancellable(
                &full_path,
                &mut budget_guard,
                max_file_size,
                cancellation,
            )
            .map_err(|_| tobj::LoadError::ReadError)?;
            let mut reader = CancellableBufRead::new(Cursor::new(data), cancellation);
            tobj::load_mtl_buf(&mut reader)
        })
        .map_err(ObjImportError::Load)?;
    let materials = materials.map_err(ObjImportError::Load)?;
    Ok((models, materials))
}

impl MeshData {
    pub fn load_obj(path: impl AsRef<Path>) -> Result<Self, ObjImportError> {
        let path = path.as_ref();
        let mut budget = ImportBudget::new(MAX_IMPORT_TOTAL_SIZE);
        let (models, _) = load_obj_models(path, &mut budget)?;
        Self::from_obj_models(&models)
    }

    pub(crate) fn from_obj_models(models: &[tobj::Model]) -> Result<Self, ObjImportError> {
        Self::from_obj_models_cancellable(models, None)
    }

    fn from_obj_models_cancellable(
        models: &[tobj::Model],
        cancellation: Option<&AtomicBool>,
    ) -> Result<Self, ObjImportError> {
        let mut vertices = Vec::new();
        let mut indices = Vec::new();

        for model in models {
            check_obj_import_cancelled(cancellation)?;
            let mesh = &model.mesh;
            if mesh.positions.is_empty() || mesh.positions.len() % 3 != 0 {
                return Err(ObjImportError::Invalid(format!(
                    "model '{}' has no valid positions",
                    model.name
                )));
            }

            if mesh.indices.is_empty() || mesh.indices.len() % 3 != 0 {
                return Err(ObjImportError::Invalid(format!(
                    "model '{}' has no triangles",
                    model.name
                )));
            }

            let vertex_count = mesh.positions.len() / 3;
            if !mesh.normals.is_empty() && mesh.normals.len() != vertex_count * 3 {
                return Err(ObjImportError::Invalid(format!(
                    "model '{}' has an incomplete normal array",
                    model.name
                )));
            }
            if !mesh.texcoords.is_empty() && mesh.texcoords.len() != vertex_count * 2 {
                return Err(ObjImportError::Invalid(format!(
                    "model '{}' has an incomplete texture coordinate array",
                    model.name
                )));
            }
            if mesh.positions.iter().any(|value| !value.is_finite())
                || mesh.normals.iter().any(|value| !value.is_finite())
                || mesh.texcoords.iter().any(|value| !value.is_finite())
            {
                return Err(ObjImportError::Invalid(format!(
                    "model '{}' contains non-finite vertex data",
                    model.name
                )));
            }
            if mesh
                .indices
                .iter()
                .any(|&index| index as usize >= vertex_count)
            {
                return Err(ObjImportError::Invalid(format!(
                    "model '{}' has an out-of-range index",
                    model.name
                )));
            }

            let base_index = u32::try_from(vertices.len()).map_err(|_| {
                ObjImportError::Invalid("vertex count exceeds u32 index range".to_owned())
            })?;
            let fallback_normals = calculate_normals(&mesh.positions, &mesh.indices);

            for (index, &fallback_normal) in fallback_normals.iter().enumerate().take(vertex_count)
            {
                if index % 4096 == 0 {
                    check_obj_import_cancelled(cancellation)?;
                }
                let position = [
                    mesh.positions[index * 3],
                    mesh.positions[index * 3 + 1],
                    mesh.positions[index * 3 + 2],
                ];
                let normal = if mesh.normals.is_empty() {
                    fallback_normal
                } else {
                    let normal = [
                        mesh.normals[index * 3],
                        mesh.normals[index * 3 + 1],
                        mesh.normals[index * 3 + 2],
                    ];
                    let normal = glam::Vec3::from_array(normal);
                    if normal.length_squared() > f32::EPSILON {
                        normal.normalize().to_array()
                    } else {
                        fallback_normal
                    }
                };
                let tex_coords = if mesh.texcoords.is_empty() {
                    [0.0, 0.0]
                } else {
                    [mesh.texcoords[index * 2], mesh.texcoords[index * 2 + 1]]
                };

                vertices.push(Vertex {
                    position,
                    normal,
                    color: [1.0, 1.0, 1.0],
                    tex_coords,
                });
            }

            for (index_in_mesh, &index) in mesh.indices.iter().enumerate() {
                if index_in_mesh % 4096 == 0 {
                    check_obj_import_cancelled(cancellation)?;
                }
                indices.push(base_index.checked_add(index).ok_or_else(|| {
                    ObjImportError::Invalid("vertex count exceeds u32 index range".to_owned())
                })?);
            }
        }

        if vertices.is_empty() || indices.is_empty() {
            return Err(ObjImportError::Invalid(
                "file does not contain any triangle meshes".to_owned(),
            ));
        }
        u32::try_from(indices.len()).map_err(|_| {
            ObjImportError::Invalid("index count exceeds u32 draw range".to_owned())
        })?;

        let skin_vertices = vec![SkinVertex::default(); vertices.len()];
        let uv_sets = vertices
            .iter()
            .map(|vertex| {
                UvSetsVertex([
                    [vertex.tex_coords[0], vertex.tex_coords[1], 0.0, 0.0],
                    [0.0; 4],
                ])
            })
            .collect::<Vec<_>>();
        let tangents = calculate_tangents_cancellable(&vertices, &indices, cancellation)
            .map_err(ObjImportError::Invalid)?;
        Ok(Self {
            vertices,
            uv_sets,
            indices,
            skin_vertices,
            tangents,
            morph_targets: Vec::new(),
        })
    }
}

fn check_obj_import_cancelled(cancellation: Option<&AtomicBool>) -> Result<(), ObjImportError> {
    check_cancelled(cancellation).map_err(|error| ObjImportError::Invalid(error.to_string()))
}

pub(crate) fn calculate_normals(positions: &[f32], indices: &[u32]) -> Vec<[f32; 3]> {
    let mut normals = vec![glam::Vec3::ZERO; positions.len() / 3];
    for triangle in indices.as_chunks::<3>().0 {
        let a = triangle[0] as usize;
        let b = triangle[1] as usize;
        let c = triangle[2] as usize;
        let a = glam::Vec3::from_slice(&positions[a * 3..a * 3 + 3]);
        let b = glam::Vec3::from_slice(&positions[b * 3..b * 3 + 3]);
        let c = glam::Vec3::from_slice(&positions[c * 3..c * 3 + 3]);
        let normal = (b - a).cross(c - a);
        if normal.is_finite() && normal.length_squared() > f32::EPSILON {
            normals[triangle[0] as usize] += normal;
            normals[triangle[1] as usize] += normal;
            normals[triangle[2] as usize] += normal;
        }
    }

    normals
        .into_iter()
        .map(|normal| {
            if normal.length_squared() > f32::EPSILON {
                normal.normalize().to_array()
            } else {
                glam::Vec3::Y.to_array()
            }
        })
        .collect()
}

pub(crate) fn calculate_tangents(vertices: &[Vertex], indices: &[u32]) -> Vec<[f32; 4]> {
    let uv_coords: Vec<_> = vertices.iter().map(|vertex| vertex.tex_coords).collect();
    calculate_tangents_with_uv(vertices, &uv_coords, indices)
}

pub(crate) fn calculate_tangents_with_uv(
    vertices: &[Vertex],
    uv_coords: &[[f32; 2]],
    indices: &[u32],
) -> Vec<[f32; 4]> {
    calculate_tangents_with_uv_cancellable(vertices, uv_coords, indices, None)
        .expect("tangent generation without cancellation cannot fail")
}

pub(crate) fn calculate_tangents_cancellable(
    vertices: &[Vertex],
    indices: &[u32],
    cancellation: Option<&AtomicBool>,
) -> Result<Vec<[f32; 4]>, String> {
    let uv_coords: Vec<_> = vertices.iter().map(|vertex| vertex.tex_coords).collect();
    calculate_tangents_with_uv_cancellable(vertices, &uv_coords, indices, cancellation)
}

pub(crate) fn calculate_tangents_with_uv_cancellable(
    vertices: &[Vertex],
    uv_coords: &[[f32; 2]],
    indices: &[u32],
    cancellation: Option<&AtomicBool>,
) -> Result<Vec<[f32; 4]>, String> {
    let mut tangent_sums = vec![glam::Vec3::ZERO; vertices.len()];
    let mut bitangent_sums = vec![glam::Vec3::ZERO; vertices.len()];
    for (triangle_index, triangle) in indices.as_chunks::<3>().0.iter().enumerate() {
        if triangle_index % 4096 == 0
            && cancellation.is_some_and(|token| token.load(std::sync::atomic::Ordering::Acquire))
        {
            return Err("Asset import cancelled".to_owned());
        }
        let [a, b, c] = triangle;
        let (a, b, c) = (*a as usize, *b as usize, *c as usize);
        let position_a = glam::Vec3::from_array(vertices[a].position);
        let position_b = glam::Vec3::from_array(vertices[b].position);
        let position_c = glam::Vec3::from_array(vertices[c].position);
        let uv_a = glam::Vec2::from_array(uv_coords[a]);
        let uv_b = glam::Vec2::from_array(uv_coords[b]);
        let uv_c = glam::Vec2::from_array(uv_coords[c]);
        let edge_1 = position_b - position_a;
        let edge_2 = position_c - position_a;
        let uv_edge_1 = uv_b - uv_a;
        let uv_edge_2 = uv_c - uv_a;
        let determinant = uv_edge_1.x * uv_edge_2.y - uv_edge_1.y * uv_edge_2.x;
        if !determinant.is_finite() || determinant.abs() <= 1e-8 {
            continue;
        }
        let reciprocal = determinant.recip();
        let tangent = (edge_1 * uv_edge_2.y - edge_2 * uv_edge_1.y) * reciprocal;
        let bitangent = (edge_2 * uv_edge_1.x - edge_1 * uv_edge_2.x) * reciprocal;
        if tangent.is_finite() && bitangent.is_finite() {
            for index in [a, b, c] {
                tangent_sums[index] += tangent;
                bitangent_sums[index] += bitangent;
            }
        }
    }

    let mut tangents = Vec::with_capacity(vertices.len());
    for (index, vertex) in vertices.iter().enumerate() {
        if index % 4096 == 0
            && cancellation.is_some_and(|token| token.load(std::sync::atomic::Ordering::Acquire))
        {
            return Err("Asset import cancelled".to_owned());
        }
        let normal = glam::Vec3::from_array(vertex.normal).normalize_or_zero();
        let accumulated = tangent_sums[index] - normal * normal.dot(tangent_sums[index]);
        let tangent = if accumulated.is_finite() && accumulated.length_squared() > 1e-10 {
            accumulated.normalize()
        } else {
            let helper = if normal.y.abs() < 0.999 {
                glam::Vec3::Y
            } else {
                glam::Vec3::X
            };
            normal.cross(helper).normalize_or_zero()
        };
        let handedness = if normal.cross(tangent).dot(bitangent_sums[index]) < 0.0 {
            -1.0
        } else {
            1.0
        };
        tangents.push([tangent.x, tangent.y, tangent.z, handedness]);
    }
    Ok(tangents)
}

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub color: [f32; 3],
    pub tex_coords: [f32; 2],
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn cancellable_obj_reader_stops_when_cancelled_during_read() {
        struct CancelDuringFill<'a> {
            inner: Cursor<Vec<u8>>,
            cancellation: &'a AtomicBool,
        }

        impl Read for CancelDuringFill<'_> {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                self.inner.read(buffer)
            }
        }

        impl BufRead for CancelDuringFill<'_> {
            fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
                let bytes = self.inner.fill_buf()?;
                self.cancellation
                    .store(true, std::sync::atomic::Ordering::Release);
                Ok(bytes)
            }

            fn consume(&mut self, amount: usize) {
                self.inner.consume(amount);
            }
        }

        let cancellation = AtomicBool::new(false);
        let inner = CancelDuringFill {
            inner: Cursor::new(b"v 0 0 0\n".to_vec()),
            cancellation: &cancellation,
        };
        let mut reader = CancellableBufRead::new(inner, Some(&cancellation));

        assert_eq!(
            reader.fill_buf().unwrap_err().kind(),
            std::io::ErrorKind::Interrupted
        );
    }

    #[test]
    fn obj_over_the_file_limit_is_rejected_before_parsing() {
        let path = std::env::temp_dir().join(format!(
            "bone_smashing_large_obj_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::write(&path, vec![b'x'; 5]).unwrap();
        let mut budget = ImportBudget::new(64);

        assert!(load_obj_models_with_limit(&path, &mut budget, 4).is_err());

        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn external_mtl_over_the_file_limit_is_rejected() {
        let directory = std::env::temp_dir().join(format!(
            "bone_smashing_external_mtl_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let obj_path = directory.join("model.obj");
        std::fs::write(&obj_path, "mtllib large.mtl\n").unwrap();
        std::fs::write(directory.join("large.mtl"), vec![b'x'; 33]).unwrap();
        let mut budget = ImportBudget::new(64);

        assert!(load_obj_models_with_limit(&obj_path, &mut budget, 32).is_err());

        std::fs::remove_dir_all(directory).unwrap();
    }
}
