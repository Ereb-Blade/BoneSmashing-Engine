use std::io::Cursor;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use base64::Engine;
use glam::{Mat4, Quat, Vec3};
use rayon::prelude::*;

use crate::core::{MaterialId, MeshId};
use crate::math::Transform;

pub(super) mod animation;
mod geometry;
mod hierarchy;
pub(super) mod images;
mod materials;

pub use super::gltf_types::{
    AnimationClipSample, GltfAnimationInfo, GltfNodeInfo, GltfPrimitiveInstance,
};
pub use animation::LoadedGltfModel;
pub use images::GltfImageData;
pub use materials::GltfMaterialData;

#[cfg(test)]
use animation::{AnimationChannelData, AnimationPath, Interpolation};
use animation::{AnimationClipData, AnimationInstanceData, GltfAnimationData, NodePose, SkinData};
#[cfg(test)]
use animation::{apply_animation_channels, sample_channel, sample_morph_channel};
use geometry::read_primitives;
#[cfg(test)]
use hierarchy::read_morph_target_names;
use hierarchy::{
    build_instances, calculate_global_transforms, collect_node_instances, read_animations,
    read_nodes, read_skins, validate_gltf_node_count,
};
use images::{
    convert_image, estimate_converted_image_bytes, fit_images_to_byte_budget,
    prepare_image_mip_levels, resize_gltf_image,
};
#[cfg(test)]
use images::{
    fit_images_to_mipmap_budget, is_binary_cutout_texture, mipmap_chain_byte_size,
    reserve_mipmap_budget,
};
use materials::read_materials;
#[cfg(test)]
use materials::{IDENTITY_UV_TRANSFORM, adjust_named_material_roughness};

#[cfg(test)]
use crate::asset::mesh::MAX_IMPORTED_TEXTURE_DIMENSION;
use crate::asset::mesh::MeshData;
use crate::asset::{
    ImportBudget, MAX_ASSET_FILE_SIZE, MAX_IMPORT_TOTAL_SIZE, check_cancelled,
    read_bounded_resource_with_limit_cancellable,
};
const MAX_IMPORTED_IMAGE_DATA_BYTES: usize = 128 * 1024 * 1024;

#[derive(Debug)]
pub struct GltfPrimitiveData {
    pub mesh: MeshData,
    pub material_index: usize,
}

#[derive(Debug)]
pub struct GltfModelData {
    pub images: Vec<GltfImageData>,
    pub materials: Vec<GltfMaterialData>,
    pub primitives: Vec<GltfPrimitiveData>,
    instances: Vec<AnimationInstanceData>,
    nodes: Vec<NodePose>,
    morph_weights: Vec<Vec<f32>>,
    node_names: Vec<String>,
    parents: Vec<Option<usize>>,
    skins: Vec<SkinData>,
    clips: Vec<AnimationClipData>,
    animation_infos: Vec<GltfAnimationInfo>,
}

impl GltfModelData {
    pub fn instance_count(&self) -> usize {
        self.instances.len()
    }

    pub(crate) fn limit_texture_dimensions(&mut self, max_dimension: u32) -> Result<(), String> {
        if max_dimension == 0 {
            return Err("device texture dimension limit is zero".to_owned());
        }

        let mut resized = false;
        for image in &mut self.images {
            if image.width.max(image.height) <= max_dimension {
                continue;
            }
            let scale = max_dimension as f32 / image.width.max(image.height) as f32;
            let width = ((image.width as f32 * scale).round() as u32).max(1);
            let height = ((image.height as f32 * scale).round() as u32).max(1);
            resize_gltf_image(image, width, height)?;
            image.base_color_mip_levels = None;
            image.metallic_roughness_mip_levels = None;
            image.normal_mip_levels = None;
            image.data_mip_levels = None;
            image.emissive_mip_levels = None;
            resized = true;
        }

        if resized {
            prepare_image_mip_levels(&mut self.images, &self.materials)?;
        }
        Ok::<(), String>(())
    }

    pub fn load(path: impl AsRef<Path>) -> Result<Self, String> {
        Self::load_with_limits(path, MAX_ASSET_FILE_SIZE, MAX_IMPORT_TOTAL_SIZE)
    }

    pub(crate) fn load_cancellable(
        path: impl AsRef<Path>,
        cancellation: Option<&AtomicBool>,
    ) -> Result<Self, String> {
        Self::load_with_limits_cancellable(
            path,
            MAX_ASSET_FILE_SIZE,
            MAX_IMPORT_TOTAL_SIZE,
            cancellation,
        )
    }

    fn load_with_limits(
        path: impl AsRef<Path>,
        max_file_size: u64,
        max_import_size: u64,
    ) -> Result<Self, String> {
        Self::load_with_limits_cancellable(path, max_file_size, max_import_size, None)
    }

    fn load_with_limits_cancellable(
        path: impl AsRef<Path>,
        max_file_size: u64,
        max_import_size: u64,
        cancellation: Option<&AtomicBool>,
    ) -> Result<Self, String> {
        let path = path.as_ref();
        let mut budget = ImportBudget::new(max_import_size);
        check_cancelled(cancellation).map_err(|error| error.to_string())?;
        let source = read_bounded_resource_with_limit_cancellable(
            path,
            &mut budget,
            max_file_size,
            cancellation,
        )
        .map_err(|error| format!("{}: {error}", path.display()))?;
        check_cancelled(cancellation).map_err(|error| error.to_string())?;
        let gltf = gltf::Gltf::from_slice_without_validation(&source)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        check_cancelled(cancellation).map_err(|error| error.to_string())?;
        let mut document_json = gltf.document.into_json();
        document_json
            .extensions_required
            .retain(|extension| extension != "KHR_materials_clearcoat");
        let document = gltf::Document::from_json(document_json)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        validate_gltf_node_count(&document)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        check_cancelled(cancellation).map_err(|error| error.to_string())?;
        let base_path = path.parent();
        let buffers = import_gltf_buffers(
            &document,
            base_path,
            gltf.blob,
            &mut budget,
            max_file_size,
            cancellation,
        )
        .map_err(|error| format!("{}: {error}", path.display()))?;
        let images = import_gltf_images(
            &document,
            base_path,
            &buffers,
            &mut budget,
            max_file_size,
            cancellation,
        )
        .map_err(|error| format!("{}: {error}", path.display()))?;
        check_cancelled(cancellation).map_err(|error| error.to_string())?;

        check_cancelled(cancellation).map_err(|error| error.to_string())?;
        let estimated_bytes = estimate_converted_image_bytes(&images)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        check_cancelled(cancellation).map_err(|error| error.to_string())?;
        let image_scale = if estimated_bytes > MAX_IMPORTED_IMAGE_DATA_BYTES as u64 {
            (MAX_IMPORTED_IMAGE_DATA_BYTES as f64 / estimated_bytes as f64).sqrt()
        } else {
            1.0
        };
        let mut converted_images = images
            .into_par_iter()
            .map(|image| {
                check_cancelled(cancellation).map_err(|error| error.to_string())?;
                let mut converted = convert_image(&image)
                    .map_err(|error| format!("{}: {error}", path.display()))?;
                check_cancelled(cancellation).map_err(|error| error.to_string())?;
                if image_scale < 1.0 {
                    let width = ((converted.width as f64 * image_scale).floor() as u32).max(1);
                    let height = ((converted.height as f64 * image_scale).floor() as u32).max(1);
                    resize_gltf_image(&mut converted, width, height)
                        .map_err(|error| format!("{}: {error}", path.display()))?;
                }
                Ok(converted)
            })
            .collect::<Result<Vec<_>, String>>()?;
        check_cancelled(cancellation).map_err(|error| error.to_string())?;
        fit_images_to_byte_budget(
            &mut converted_images,
            MAX_IMPORTED_IMAGE_DATA_BYTES as u64,
            cancellation,
        )
        .map_err(|error| format!("{}: {error}", path.display()))?;
        let mut images = converted_images;

        let (materials, default_material_index) =
            read_materials(&document, &images, path, cancellation)?;
        let (primitives, primitive_indices) = read_primitives(
            &document,
            &buffers,
            &materials,
            default_material_index,
            cancellation,
        )?;
        check_cancelled(cancellation).map_err(|error| error.to_string())?;

        let (nodes, parents) = read_nodes(&document, cancellation)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        let mut morph_weights = document
            .nodes()
            .map(|node| {
                node.weights()
                    .or_else(|| node.mesh().and_then(|mesh| mesh.weights()))
                    .map(|weights| weights.to_vec())
                    .unwrap_or_else(|| {
                        node.mesh()
                            .and_then(|mesh| mesh.primitives().next())
                            .map(|primitive| vec![0.0; primitive.morph_targets().count()])
                            .unwrap_or_default()
                    })
            })
            .collect::<Vec<_>>();
        if let Some((node_index, weights)) = morph_weights
            .iter()
            .enumerate()
            .find(|(_, weights)| weights.iter().any(|weight| !weight.is_finite()))
            && let Some((weight_index, weight)) = weights
                .iter()
                .enumerate()
                .find(|(_, weight)| !weight.is_finite())
        {
            return Err(format!(
                "{}: node {node_index} has non-finite morph target {weight_index}: {weight}",
                path.display()
            ));
        }
        let mut node_names: Vec<_> = document
            .nodes()
            .map(|node| {
                node.name()
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("Node {}", node.index() + 1))
            })
            .collect();
        let skins = read_skins(&document, &buffers, cancellation)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        let (clips, animation_infos) = read_animations(&document, &buffers, cancellation)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        let scene = document
            .default_scene()
            .or_else(|| document.scenes().next());
        let mut instances = Vec::new();
        let (nodes, parents) = if scene.is_none() {
            let mut nodes = nodes;
            let mut parents = parents;
            let synthetic_node = nodes.len();
            node_names.push("Scene".to_owned());
            nodes.push(NodePose {
                translation: Vec3::ZERO,
                rotation: Quat::IDENTITY,
                scale: Vec3::ONE,
                matrix: Mat4::IDENTITY,
                animated: false,
            });
            morph_weights.push(Vec::new());
            parents.push(None);
            for (primitive_index, primitive) in primitives.iter().enumerate() {
                instances.push(AnimationInstanceData {
                    name: format!("Mesh {}", primitive_index + 1),
                    primitive_index,
                    node_index: synthetic_node,
                    skin_index: None,
                    morph_weights: vec![0.0; primitive.mesh.morph_targets.len()],
                    morph_target_names: primitive
                        .mesh
                        .morph_targets
                        .iter()
                        .map(|target| target.name.clone())
                        .collect(),
                });
            }
            (nodes, parents)
        } else {
            (nodes, parents)
        };
        if let Some(scene) = scene {
            for node in scene.nodes() {
                collect_node_instances(
                    node,
                    &primitive_indices,
                    &skins,
                    &primitives,
                    &mut instances,
                )?;
            }
        }

        if primitives.is_empty() || instances.is_empty() {
            return Err(format!(
                "{}: glTF does not contain any renderable triangle instances",
                path.display()
            ));
        }
        for (instance_index, instance) in instances.iter().enumerate() {
            if let Some((weight_index, weight)) = instance
                .morph_weights
                .iter()
                .enumerate()
                .find(|(_, weight)| !weight.is_finite())
            {
                return Err(format!(
                    "{}: model part '{}' (instance {instance_index}) has non-finite morph target {weight_index}: {weight}",
                    path.display(),
                    instance.name
                ));
            }
        }
        check_cancelled(cancellation).map_err(|error| error.to_string())?;
        prepare_image_mip_levels(&mut images, &materials)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        check_cancelled(cancellation).map_err(|error| error.to_string())?;
        let globals = calculate_global_transforms(&nodes, &parents)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        check_cancelled(cancellation).map_err(|error| error.to_string())?;
        let mesh_ids = vec![MeshId(0); primitives.len()];
        let material_ids = primitives
            .iter()
            .map(|primitive| MaterialId(primitive.material_index))
            .collect::<Vec<_>>();
        build_instances(&instances, &globals, &skins, &mesh_ids, &material_ids)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        check_cancelled(cancellation).map_err(|error| error.to_string())?;

        Ok(Self {
            images,
            materials,
            primitives,
            instances,
            nodes,
            morph_weights,
            node_names,
            parents,
            skins,
            clips,
            animation_infos,
        })
    }

    pub fn into_loaded(
        self,
        first_mesh_id: usize,
        first_material_id: usize,
    ) -> Result<LoadedGltfModel, String> {
        let node_hierarchy = self
            .nodes
            .iter()
            .zip(&self.parents)
            .zip(&self.node_names)
            .map(|((node, &parent_index), name)| GltfNodeInfo {
                name: name.clone(),
                parent_index,
                transform: Transform::new(node.translation, node.rotation, node.scale),
            })
            .collect();
        let globals = calculate_global_transforms(&self.nodes, &self.parents)?;
        let mesh_ids = (0..self.primitives.len())
            .map(|index| MeshId(first_mesh_id + index))
            .collect::<Vec<_>>();
        let material_ids = self
            .primitives
            .iter()
            .map(|primitive| MaterialId(first_material_id + primitive.material_index))
            .collect::<Vec<_>>();
        let instances = build_instances(
            &self.instances,
            &globals,
            &self.skins,
            &mesh_ids,
            &material_ids,
        )?;
        let animation_data = if self.clips.is_empty() {
            None
        } else {
            let sample_nodes = self.nodes.clone();
            let node_count = sample_nodes.len();
            let sample_morph_weights = self.morph_weights.clone();
            let blend_nodes = sample_nodes.clone();
            let blend_morph_weights = sample_morph_weights.clone();
            Some(GltfAnimationData {
                base_nodes: self.nodes,
                base_morph_weights: self.morph_weights,
                parents: self.parents,
                skins: self.skins,
                instances: self.instances,
                clips: self.clips,
                animation_infos: self.animation_infos.clone(),
                mesh_ids,
                material_ids,
                sample_nodes,
                sample_morph_weights,
                blend_nodes,
                blend_morph_weights,
                sample_globals: Vec::with_capacity(node_count),
                sample_computed: Vec::with_capacity(node_count),
                sample_visiting: Vec::with_capacity(node_count),
            })
        };
        Ok(LoadedGltfModel {
            instances,
            node_hierarchy,
            animations: self.animation_infos,
            animation_data,
        })
    }
}

fn import_gltf_buffers(
    document: &gltf::Document,
    base_path: Option<&Path>,
    mut blob: Option<Vec<u8>>,
    budget: &mut ImportBudget,
    max_file_size: u64,
    cancellation: Option<&AtomicBool>,
) -> Result<Vec<gltf::buffer::Data>, String> {
    let mut buffers = Vec::with_capacity(document.buffers().len());
    for buffer in document.buffers() {
        check_cancelled(cancellation).map_err(|error| error.to_string())?;
        let mut data = match buffer.source() {
            gltf::buffer::Source::Bin => blob.take().ok_or_else(|| {
                format!(
                    "glTF buffer {} is missing its binary payload",
                    buffer.index()
                )
            })?,
            gltf::buffer::Source::Uri(uri) => {
                load_gltf_resource_uri(uri, base_path, budget, max_file_size, cancellation)?
            }
        };
        while data.len() % 4 != 0 {
            data.push(0);
        }
        if data.len() < buffer.length() {
            return Err(format!(
                "glTF buffer {} has length {}, but {} bytes were loaded",
                buffer.index(),
                buffer.length(),
                data.len()
            ));
        }
        buffers.push(gltf::buffer::Data(data));
    }
    Ok(buffers)
}

fn import_gltf_images(
    document: &gltf::Document,
    base_path: Option<&Path>,
    buffers: &[gltf::buffer::Data],
    budget: &mut ImportBudget,
    max_file_size: u64,
    cancellation: Option<&AtomicBool>,
) -> Result<Vec<gltf::image::Data>, String> {
    let mut images = Vec::with_capacity(document.images().len());
    for image in document.images() {
        check_cancelled(cancellation).map_err(|error| error.to_string())?;
        let data = match image.source() {
            gltf::image::Source::View { view, mime_type } => {
                let buffer = buffers.get(view.buffer().index()).ok_or_else(|| {
                    format!("image references missing buffer {}", view.buffer().index())
                })?;
                let begin = view.offset();
                let end = begin
                    .checked_add(view.length())
                    .ok_or_else(|| "image buffer view length overflow".to_owned())?;
                let encoded = buffer
                    .0
                    .get(begin..end)
                    .ok_or_else(|| "image buffer view is outside its buffer".to_owned())?;
                decode_gltf_image(encoded, Some(mime_type), cancellation)?
            }
            gltf::image::Source::Uri { uri, mime_type } => {
                let encoded =
                    load_gltf_resource_uri(uri, base_path, budget, max_file_size, cancellation)?;
                decode_gltf_image(&encoded, mime_type, cancellation)?
            }
        };
        images.push(data);
    }
    Ok(images)
}

fn load_gltf_resource_uri(
    uri: &str,
    base_path: Option<&Path>,
    budget: &mut ImportBudget,
    max_file_size: u64,
    cancellation: Option<&AtomicBool>,
) -> Result<Vec<u8>, String> {
    check_cancelled(cancellation).map_err(|error| error.to_string())?;
    if let Some(data_uri) = uri.strip_prefix("data:") {
        let encoded = data_uri
            .split_once(',')
            .map(|(_, encoded)| encoded)
            .unwrap_or(data_uri);
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(|error| format!("Could not decode glTF data URI: {error}"))?;
        if decoded.len() as u64 > max_file_size {
            return Err(format!(
                "glTF data URI exceeds the {} MiB resource limit",
                max_file_size / (1024 * 1024)
            ));
        }
        budget
            .reserve(decoded.len() as u64)
            .map_err(|error| format!("Could not reserve glTF data URI budget: {error}"))?;
        return Ok(decoded);
    }

    let path = if let Some(path) = uri.strip_prefix("file://") {
        std::path::PathBuf::from(path)
    } else if let Some(path) = uri.strip_prefix("file:") {
        std::path::PathBuf::from(path)
    } else {
        if uri.contains(':') {
            return Err(format!("Unsupported glTF resource URI: {uri}"));
        }
        let decoded = urlencoding::decode(uri)
            .map_err(|error| format!("Could not decode glTF resource URI: {error}"))?;
        let base_path =
            base_path.ok_or_else(|| "External glTF resource has no base directory".to_owned())?;
        base_path.join(decoded.as_ref())
    };
    read_bounded_resource_with_limit_cancellable(&path, budget, max_file_size, cancellation)
        .map_err(|error| format!("Could not read glTF resource {}: {error}", path.display()))
}

fn decode_gltf_image(
    encoded: &[u8],
    mime_type: Option<&str>,
    cancellation: Option<&AtomicBool>,
) -> Result<gltf::image::Data, String> {
    check_cancelled(cancellation).map_err(|error| error.to_string())?;
    let dimension_reader = gltf_image_reader(encoded, mime_type)?;
    let (width, height) = dimension_reader
        .into_dimensions()
        .map_err(|error| format!("Could not read glTF image dimensions: {error}"))?;
    if width > crate::asset::mesh::MAX_IMPORTED_TEXTURE_DIMENSION
        || height > crate::asset::mesh::MAX_IMPORTED_TEXTURE_DIMENSION
    {
        return Err(format!(
            "glTF image dimensions {width}x{height} exceed the {} px limit",
            crate::asset::mesh::MAX_IMPORTED_TEXTURE_DIMENSION
        ));
    }
    let decoded_bytes = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| "glTF image dimensions overflow".to_owned())?;
    if decoded_bytes > MAX_IMPORTED_IMAGE_DATA_BYTES as u64 {
        return Err(format!(
            "glTF image data exceeds the {} MiB decoded image budget",
            MAX_IMPORTED_IMAGE_DATA_BYTES / (1024 * 1024)
        ));
    }

    let decode_reader = gltf_image_reader(encoded, mime_type)?;
    let image = decode_reader
        .decode()
        .map_err(|error| format!("Could not decode glTF image: {error}"))?;
    check_cancelled(cancellation).map_err(|error| error.to_string())?;
    gltf_image_data(image)
}

fn gltf_image_reader<'a>(
    encoded: &'a [u8],
    mime_type: Option<&str>,
) -> Result<image::ImageReader<Cursor<&'a [u8]>>, String> {
    let reader = image::ImageReader::new(Cursor::new(encoded));
    match mime_type {
        Some("image/png") => {
            let mut reader = reader;
            reader.set_format(image::ImageFormat::Png);
            Ok(reader)
        }
        Some("image/jpeg") => {
            let mut reader = reader;
            reader.set_format(image::ImageFormat::Jpeg);
            Ok(reader)
        }
        _ => reader
            .with_guessed_format()
            .map_err(|error| format!("Could not detect glTF image format: {error}")),
    }
}

fn gltf_image_data(image: image::DynamicImage) -> Result<gltf::image::Data, String> {
    use image::GenericImageView;

    let format = match image {
        image::DynamicImage::ImageLuma8(_) => gltf::image::Format::R8,
        image::DynamicImage::ImageLumaA8(_) => gltf::image::Format::R8G8,
        image::DynamicImage::ImageRgb8(_) => gltf::image::Format::R8G8B8,
        image::DynamicImage::ImageRgba8(_) => gltf::image::Format::R8G8B8A8,
        image::DynamicImage::ImageLuma16(_) => gltf::image::Format::R16,
        image::DynamicImage::ImageLumaA16(_) => gltf::image::Format::R16G16,
        image::DynamicImage::ImageRgb16(_) => gltf::image::Format::R16G16B16,
        image::DynamicImage::ImageRgba16(_) => gltf::image::Format::R16G16B16A16,
        image::DynamicImage::ImageRgb32F(_) => gltf::image::Format::R32G32B32FLOAT,
        image::DynamicImage::ImageRgba32F(_) => gltf::image::Format::R32G32B32A32FLOAT,
        _ => return Err("glTF image uses an unsupported pixel format".to_owned()),
    };
    let (width, height) = image.dimensions();
    let pixels = image.into_bytes();
    Ok(gltf::image::Data {
        pixels,
        format,
        width,
        height,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_morph_target_names_and_falls_back_when_missing() {
        assert_eq!(
            read_morph_target_names(Some(r#"{"targetNames":["Blink","Smile"]}"#), 3),
            vec!["Blink", "Smile", "Target 3"]
        );
        assert_eq!(
            read_morph_target_names(None, 2),
            vec!["Target 1", "Target 2"]
        );
    }

    #[test]
    fn clear_headlight_glass_keeps_its_texture_visible() {
        assert_eq!(
            adjust_named_material_roughness(Some("detail_glass_clear"), 0.0),
            0.35
        );
        assert_eq!(
            adjust_named_material_roughness(Some("head_light"), 0.858),
            0.858
        );
        assert_eq!(adjust_named_material_roughness(Some("body"), 0.858), 0.858);
    }

    #[test]
    fn loads_sample_scene_with_multiple_primitives_and_materials() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets")
            .join("models")
            .join("sample.gltf");
        let model = GltfModelData::load(path).unwrap();

        assert_eq!(model.primitives.len(), 2);
        assert_eq!(model.instances.len(), 2);
        assert_eq!(
            model.instances[0].name,
            "two_material_triangles - primitive 1"
        );
        assert_eq!(
            model.instances[1].name,
            "two_material_triangles - primitive 2"
        );
        assert_eq!(model.materials.len(), 3);
        assert!(model.materials[0].unlit);
        assert!(!model.materials[1].unlit);
        assert_eq!(model.materials[0].alpha_mode, 1);
        assert_eq!(model.materials[0].alpha_cutoff, 0.4);
        assert_eq!(model.materials[1].alpha_mode, 2);
        assert!(
            model
                .materials
                .iter()
                .take(2)
                .all(|material| material.base_color_image == Some(0))
        );
        assert_eq!(model.primitives[0].mesh.indices, [0, 1, 2]);
        assert_eq!(model.primitives[1].mesh.indices, [3, 4, 5]);
        let globals = calculate_global_transforms(&model.nodes, &model.parents).unwrap();
        assert_eq!(
            globals[model.instances[0].node_index].transform_point3(glam::Vec3::ZERO),
            glam::Vec3::new(0.2, 0.0, 0.0)
        );
    }

    #[test]
    fn imports_normal_texture_and_scale_from_gltf_material() {
        let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let sample_path = manifest_dir
            .join("assets")
            .join("models")
            .join("sample.gltf");
        let sample = std::fs::read_to_string(sample_path)
            .unwrap()
            .replace("\r\n", "\n");
        let with_normal_map = sample.replacen(
            "\"roughnessFactor\": 0.9\n      }\n    },",
            "\"roughnessFactor\": 0.9\n      },\n      \"normalTexture\": {\n        \"index\": 0,\n        \"scale\": 0.35\n      }\n    },",
            1,
        );
        assert_ne!(with_normal_map, sample);

        let fixture_dir = std::env::temp_dir().join(format!(
            "my_engine-normal-map-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&fixture_dir).unwrap();
        std::fs::copy(
            manifest_dir
                .join("assets")
                .join("textures")
                .join("texture.png"),
            fixture_dir.join("normal.png"),
        )
        .unwrap();
        let fixture_path = fixture_dir.join("normal-map.gltf");
        let fixture = with_normal_map.replace("../textures/texture.png", "normal.png");
        std::fs::write(&fixture_path, fixture).unwrap();

        let loaded = GltfModelData::load(&fixture_path);
        std::fs::remove_dir_all(&fixture_dir).unwrap();
        let model = loaded.unwrap();

        assert_eq!(model.materials[0].normal_image, Some(0));
        assert_eq!(model.materials[0].normal_scale, 0.35);
    }

    #[test]
    fn imports_specular_glossiness_material() {
        let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let sample_path = manifest_dir
            .join("assets")
            .join("models")
            .join("sample.gltf");
        let sample = std::fs::read_to_string(sample_path)
            .unwrap()
            .replace("\r\n", "\n");
        let with_extension = sample
            .replace(
                "\"extensionsUsed\": [\"KHR_materials_unlit\"]",
                "\"extensionsUsed\": [\"KHR_materials_unlit\", \"KHR_materials_pbrSpecularGlossiness\"]",
            )
            .replace(
                "\"extensionsUsed\": [\"KHR_materials_unlit\", \"KHR_materials_pbrSpecularGlossiness\"],",
                "\"extensionsUsed\": [\"KHR_materials_unlit\", \"KHR_materials_pbrSpecularGlossiness\"],\n  \"extensionsRequired\": [\"KHR_materials_pbrSpecularGlossiness\"],",
            )
            .replace(
                "\"name\": \"cool\",\n      \"alphaMode\": \"BLEND\",",
                "\"name\": \"cool\",\n      \"alphaMode\": \"BLEND\",\n      \"extensions\": {\n        \"KHR_materials_pbrSpecularGlossiness\": {\n          \"diffuseFactor\": [0.2, 0.3, 0.4, 0.5],\n          \"diffuseTexture\": {\"index\": 0},\n          \"specularFactor\": [0.6, 0.7, 0.8],\n          \"glossinessFactor\": 0.25,\n          \"specularGlossinessTexture\": {\"index\": 0, \"texCoord\": 2}\n        }\n      },",
            );
        assert_ne!(with_extension, sample);

        let fixture_dir = std::env::temp_dir().join(format!(
            "my_engine-specular-glossiness-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&fixture_dir).unwrap();
        std::fs::copy(
            manifest_dir
                .join("assets")
                .join("textures")
                .join("texture.png"),
            fixture_dir.join("texture.png"),
        )
        .unwrap();
        let fixture_path = fixture_dir.join("specular-glossiness.gltf");
        let fixture = with_extension.replace("../textures/texture.png", "texture.png");
        std::fs::write(&fixture_path, fixture).unwrap();

        let loaded = GltfModelData::load(&fixture_path);
        std::fs::remove_dir_all(&fixture_dir).unwrap();
        let model = loaded.unwrap();
        let material = &model.materials[1];

        assert!(material.specular_glossiness);
        assert_eq!(material.base_color_factor, [0.2, 0.3, 0.4, 0.5]);
        assert_eq!(material.base_color_image, Some(0));
        assert_eq!(material.roughness_factor, 0.75);
        assert_eq!(material.metallic_factor, 0.0);
        assert_eq!(material.specular_color_factor, [0.6, 0.7, 0.8]);
        assert_eq!(material.specular_color_image, Some(0));
        assert_eq!(material.specular_color_tex_coord, 2);
    }

    #[test]
    fn imports_clearcoat_factors_and_textures() {
        let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let sample_path = manifest_dir
            .join("assets")
            .join("models")
            .join("sample.gltf");
        let sample = std::fs::read_to_string(sample_path)
            .unwrap()
            .replace("\r\n", "\n");
        let with_clearcoat = sample
            .replace(
                "\"extensionsUsed\": [\"KHR_materials_unlit\"]",
                "\"extensionsUsed\": [\"KHR_materials_unlit\", \"KHR_materials_clearcoat\"]",
            )
            .replace(
                "\"extensionsUsed\": [\"KHR_materials_unlit\", \"KHR_materials_clearcoat\"]",
                "\"extensionsUsed\": [\"KHR_materials_unlit\", \"KHR_materials_clearcoat\"],\n  \"extensionsRequired\": [\"KHR_materials_clearcoat\"]",
            )
            .replace(
                "\"name\": \"cool\",\n      \"alphaMode\": \"BLEND\",",
                "\"name\": \"cool\",\n      \"alphaMode\": \"BLEND\",\n      \"extensions\": {\n        \"KHR_materials_clearcoat\": {\n          \"clearcoatFactor\": 0.7,\n          \"clearcoatRoughnessFactor\": 0.3,\n          \"clearcoatTexture\": {\"index\": 0, \"texCoord\": 2, \"extensions\": {\"KHR_texture_transform\": {\"offset\": [0.25, 0.5], \"scale\": [2.0, 3.0], \"rotation\": 0.0, \"texCoord\": 1}}},\n          \"clearcoatRoughnessTexture\": {\"index\": 0},\n          \"clearcoatNormalTexture\": {\"index\": 0, \"scale\": 0.5}\n        }\n      },",
            );
        assert_ne!(with_clearcoat, sample);

        let fixture_dir = std::env::temp_dir().join(format!(
            "my_engine-clearcoat-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&fixture_dir).unwrap();
        std::fs::copy(
            manifest_dir
                .join("assets")
                .join("textures")
                .join("texture.png"),
            fixture_dir.join("texture.png"),
        )
        .unwrap();
        let fixture_path = fixture_dir.join("clearcoat.gltf");
        let fixture = with_clearcoat.replace("../textures/texture.png", "texture.png");
        std::fs::write(&fixture_path, fixture).unwrap();

        let loaded = GltfModelData::load(&fixture_path);
        std::fs::remove_dir_all(&fixture_dir).unwrap();
        let model = loaded.unwrap();
        let material = &model.materials[1];
        assert_eq!(material.clearcoat_factor, 0.7);
        assert_eq!(material.clearcoat_roughness_factor, 0.3);
        assert_eq!(material.clearcoat_image, Some(0));
        assert_eq!(material.clearcoat_tex_coord, 1);
        assert_eq!(
            material.clearcoat_transform,
            [[2.0, 0.0, 0.25, 0.0], [0.0, 3.0, 0.5, 0.0]]
        );
        assert_eq!(material.clearcoat_roughness_image, Some(0));
        assert_eq!(material.clearcoat_normal_image, Some(0));
        assert_eq!(material.clearcoat_normal_scale, 0.5);
    }

    #[test]
    fn imports_transmission_and_specular_material_factors() {
        let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let sample_path = manifest_dir
            .join("assets")
            .join("models")
            .join("sample.gltf");
        let sample = std::fs::read_to_string(sample_path)
            .unwrap()
            .replace("\r\n", "\n");
        let with_extensions = sample
            .replace(
                "\"extensionsUsed\": [\"KHR_materials_unlit\"]",
                "\"extensionsUsed\": [\"KHR_materials_unlit\", \"KHR_materials_ior\", \"KHR_materials_transmission\", \"KHR_materials_volume\", \"KHR_materials_specular\", \"KHR_materials_emissive_strength\", \"KHR_texture_transform\"]",
            )
            .replace(
                "\"name\": \"cool\",\n      \"alphaMode\": \"BLEND\",",
                "\"name\": \"cool\",\n      \"alphaMode\": \"BLEND\",\n      \"doubleSided\": true,\n      \"emissiveFactor\": [0.2, 0.3, 0.4],\n      \"emissiveTexture\": {\"index\": 0, \"extensions\": {\"KHR_texture_transform\": {\"offset\": [0.25, 0.5], \"rotation\": 1.5707963, \"scale\": [2.0, 3.0], \"texCoord\": 2}}},\n      \"occlusionTexture\": {\"index\": 0, \"strength\": 0.4, \"texCoord\": 1},\n      \"extensions\": {\n        \"KHR_materials_ior\": {\"ior\": 1.33},\n        \"KHR_materials_emissive_strength\": {\"emissiveStrength\": 2.5},\n        \"KHR_materials_transmission\": {\"transmissionFactor\": 0.8, \"transmissionTexture\": {\"index\": 0}},\n        \"KHR_materials_volume\": {\"thicknessFactor\": 0.75, \"thicknessTexture\": {\"index\": 0}, \"attenuationDistance\": 1.5, \"attenuationColor\": [0.8, 0.7, 0.6]},\n        \"KHR_materials_specular\": {\"specularFactor\": 0.5, \"specularColorFactor\": [0.8, 0.9, 1.0], \"specularTexture\": {\"index\": 0}, \"specularColorTexture\": {\"index\": 0}}\n      },",
            );
        assert_ne!(with_extensions, sample);

        let fixture_dir = std::env::temp_dir().join(format!(
            "my_engine-transmission-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&fixture_dir).unwrap();
        std::fs::copy(
            manifest_dir
                .join("assets")
                .join("textures")
                .join("texture.png"),
            fixture_dir.join("texture.png"),
        )
        .unwrap();
        let fixture_path = fixture_dir.join("transmission.gltf");
        let fixture = with_extensions.replace("../textures/texture.png", "texture.png");
        std::fs::write(&fixture_path, fixture).unwrap();

        let loaded = GltfModelData::load(&fixture_path);
        std::fs::remove_dir_all(&fixture_dir).unwrap();
        let model = loaded.unwrap();

        assert_eq!(model.materials[1].transmission_factor, 0.8);
        assert_eq!(model.materials[1].ior, 1.33);
        assert_eq!(model.materials[1].specular_factor, 0.5);
        assert_eq!(model.materials[1].specular_color_factor, [0.8, 0.9, 1.0]);
        assert!(model.materials[1].double_sided);
        assert_eq!(model.materials[1].emissive_factor, [0.2, 0.3, 0.4]);
        assert_eq!(model.materials[1].emissive_strength, 2.5);
        assert_eq!(model.materials[1].occlusion_strength, 0.4);
        assert_eq!(model.materials[1].occlusion_image, Some(0));
        assert_eq!(model.materials[1].emissive_image, Some(0));
        assert_eq!(model.materials[1].specular_image, Some(0));
        assert_eq!(model.materials[1].specular_color_image, Some(0));
        assert_eq!(model.materials[1].transmission_image, Some(0));
        assert_eq!(model.materials[1].thickness_factor, 0.75);
        assert_eq!(model.materials[1].thickness_image, Some(0));
        assert_eq!(model.materials[1].attenuation_distance, 1.5);
        assert_eq!(model.materials[1].attenuation_color, [0.8, 0.7, 0.6]);
        assert_eq!(model.materials[1].emissive_tex_coord, 2);
        assert!((model.materials[1].emissive_transform[0][0]).abs() < 1e-5);
        assert!((model.materials[1].emissive_transform[0][1] + 3.0).abs() < 1e-5);
        assert_eq!(model.materials[1].emissive_transform[0][2], 0.25);
        assert_eq!(model.materials[1].emissive_transform[1][2], 0.5);
    }

    #[test]
    fn imports_multiple_uv_sets_selected_by_material_textures() {
        let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let sample_path = manifest_dir
            .join("assets")
            .join("models")
            .join("sample.gltf");
        let sample = std::fs::read_to_string(sample_path)
            .unwrap()
            .replace("\r\n", "\n");
        let with_uv_sets = sample
            .replace(
                "\"TEXCOORD_0\": 2",
                "\"TEXCOORD_0\": 2,\n            \"TEXCOORD_1\": 2,\n            \"TEXCOORD_2\": 2",
            )
            .replace("\"name\": \"cool\",", "\"name\": \"cool\",\n      \"normalTexture\": {\"index\": 0, \"texCoord\": 2},")
            .replace(
                "\"metallicFactor\": 0.2,",
                "\"metallicRoughnessTexture\": {\"index\": 0, \"texCoord\": 1},\n        \"metallicFactor\": 0.2,",
            );
        assert_ne!(with_uv_sets, sample);

        let fixture_dir = std::env::temp_dir().join(format!(
            "my_engine-uv-sets-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&fixture_dir).unwrap();
        std::fs::copy(
            manifest_dir
                .join("assets")
                .join("textures")
                .join("texture.png"),
            fixture_dir.join("texture.png"),
        )
        .unwrap();
        let fixture_path = fixture_dir.join("uv-sets.gltf");
        let fixture = with_uv_sets.replace("../textures/texture.png", "texture.png");
        std::fs::write(&fixture_path, fixture).unwrap();

        let loaded = GltfModelData::load(&fixture_path);
        std::fs::remove_dir_all(&fixture_dir).unwrap();
        let model = loaded.unwrap();

        assert_eq!(model.materials[1].metallic_roughness_tex_coord, 1);
        assert_eq!(model.materials[1].normal_tex_coord, 2);
        let primitive = &model.primitives[1].mesh;
        assert_eq!(primitive.uv_sets.len(), primitive.vertices.len());
        let uv0 = primitive.vertices[0].tex_coords;
        assert_eq!(primitive.uv_sets[0].0[0][..2], uv0);
        assert_eq!(primitive.uv_sets[0].0[0][2..], uv0);
        assert_eq!(primitive.uv_sets[0].0[1][..2], uv0);
    }

    #[test]
    fn imports_skeleton_and_samples_animation_from_glb() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets")
            .join("models")
            .join("Verity.glb");
        let model = GltfModelData::load(path).unwrap();

        assert_eq!(model.skins.len(), 1);
        assert_eq!(model.skins[0].joints.len(), 33);
        assert_eq!(model.clips.len(), 1);
        assert_eq!(model.clips[0].channels.len(), 99);
        assert_eq!(model.materials[0].alpha_mode, 1);
        assert!(
            model
                .instances
                .iter()
                .any(|instance| instance.skin_index.is_some())
        );
        assert!(model.primitives.iter().any(|primitive| {
            primitive
                .mesh
                .skin_vertices
                .iter()
                .any(|vertex| vertex.weights.iter().any(|&weight| weight > 0.0))
        }));

        let mut loaded = model.into_loaded(10, 5).unwrap();
        assert_eq!(loaded.instances[0].mesh_id, MeshId(10));
        assert_eq!(loaded.animations.len(), 1);
        assert!(!loaded.node_hierarchy.is_empty());
        assert!(loaded.node_hierarchy.iter().all(|node| {
            node.parent_index
                .is_none_or(|parent| parent < loaded.node_hierarchy.len())
        }));
        assert!(
            loaded
                .instances
                .iter()
                .all(|instance| instance.node_index < loaded.node_hierarchy.len())
        );
        assert_eq!(
            loaded
                .instances
                .iter()
                .find(|instance| !instance.skin_matrices.is_empty())
                .unwrap()
                .skin_matrices
                .len(),
            33
        );
        let animated = loaded
            .sample_animation(0, loaded.animations[0].duration * 0.5)
            .unwrap();
        assert_eq!(animated.len(), loaded.instances.len());
        assert!(
            animated
                .iter()
                .zip(&loaded.instances)
                .any(|(animated, bind_pose)| animated.skin_matrices != bind_pose.skin_matrices)
        );

        let mut reused = Vec::new();
        let mut node_transforms = Vec::new();
        loaded
            .sample_animation_with_nodes_into(
                0,
                loaded.animations[0].duration * 0.5,
                &mut reused,
                &mut node_transforms,
            )
            .unwrap();
        assert_eq!(reused.len(), animated.len());
        assert!(!node_transforms.is_empty());
        assert!(
            node_transforms
                .iter()
                .all(|(index, _)| *index < loaded.node_hierarchy.len())
        );
        for (sampled, expected) in reused.iter().zip(&animated) {
            assert_eq!(sampled.mesh_id, expected.mesh_id);
            assert_eq!(sampled.material_id, expected.material_id);
            assert_eq!(sampled.node_transform, expected.node_transform);
            assert_eq!(sampled.skin_matrices, expected.skin_matrices);
        }
        let capacities = reused
            .iter()
            .map(|instance| instance.skin_matrices.capacity())
            .collect::<Vec<_>>();
        let output_capacity = reused.capacity();
        loaded
            .sample_animation_into(0, loaded.animations[0].duration * 0.75, &mut reused)
            .unwrap();
        assert_eq!(
            reused
                .iter()
                .map(|instance| instance.skin_matrices.capacity())
                .collect::<Vec<_>>(),
            capacities
        );
        assert_eq!(reused.capacity(), output_capacity);
    }

    #[test]
    fn crossfades_fox_animation_poses() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets")
            .join("models")
            .join("Fox")
            .join("Fox.glb");
        let model = GltfModelData::load(path).unwrap();
        assert_eq!(
            model
                .animation_infos
                .iter()
                .map(|animation| animation.name.as_str())
                .collect::<Vec<_>>(),
            ["Survey", "Walk", "Run"]
        );
        let mut loaded = model.into_loaded(0, 0).unwrap();
        let from_time = loaded.animations[0].duration * 0.37;
        let to_time = loaded.animations[2].duration * 0.61;
        let source = loaded.sample_animation(0, from_time).unwrap();
        let target = loaded.sample_animation(2, to_time).unwrap();
        let mut blended = Vec::new();
        let mut node_transforms = Vec::new();

        loaded
            .sample_blended_animations_with_nodes_into(
                AnimationClipSample {
                    clip_index: 0,
                    time: from_time,
                },
                AnimationClipSample {
                    clip_index: 2,
                    time: to_time,
                },
                0.0,
                &mut blended,
                &mut node_transforms,
            )
            .unwrap();
        assert_eq!(blended.len(), source.len());
        assert!(blended.iter().zip(&source).all(|(blended, source)| {
            blended
                .skin_matrices
                .iter()
                .zip(&source.skin_matrices)
                .all(|(blended, source)| blended.abs_diff_eq(*source, 1e-5))
        }));

        loaded
            .sample_blended_animations_with_nodes_into(
                AnimationClipSample {
                    clip_index: 0,
                    time: from_time,
                },
                AnimationClipSample {
                    clip_index: 2,
                    time: to_time,
                },
                1.0,
                &mut blended,
                &mut node_transforms,
            )
            .unwrap();
        assert!(blended.iter().zip(&target).all(|(blended, target)| {
            blended
                .skin_matrices
                .iter()
                .zip(&target.skin_matrices)
                .all(|(blended, target)| blended.abs_diff_eq(*target, 1e-5))
        }));

        loaded
            .sample_blended_animations_with_nodes_into(
                AnimationClipSample {
                    clip_index: 0,
                    time: from_time,
                },
                AnimationClipSample {
                    clip_index: 2,
                    time: to_time,
                },
                0.5,
                &mut blended,
                &mut node_transforms,
            )
            .unwrap();
        assert!(!node_transforms.is_empty());
        assert!(
            blended
                .iter()
                .all(|instance| !instance.skin_matrices.is_empty())
        );
        assert!(
            blended
                .iter()
                .zip(&source)
                .zip(&target)
                .any(|((blended, source), target)| blended
                    .skin_matrices
                    .iter()
                    .zip(&source.skin_matrices)
                    .zip(&target.skin_matrices)
                    .any(|((blended, source), target)| {
                        !blended.abs_diff_eq(*source, 1e-4) && !blended.abs_diff_eq(*target, 1e-4)
                    }))
        );
    }

    #[test]
    fn crossfades_rigged_figure_animation_on_its_own_skeleton() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets")
            .join("models")
            .join("RiggedFigure")
            .join("RiggedFigure.glb");
        let model = GltfModelData::load(path).unwrap();
        assert_eq!(model.skins.len(), 1);
        assert_eq!(model.skins[0].joints.len(), 19);
        assert_eq!(model.animation_infos.len(), 1);

        let mut loaded = model.into_loaded(0, 0).unwrap();
        let duration = loaded.animations[0].duration;
        let from = AnimationClipSample {
            clip_index: 0,
            time: 0.0,
        };
        let to = AnimationClipSample {
            clip_index: 0,
            time: duration,
        };
        let source = loaded.sample_animation(from.clip_index, from.time).unwrap();
        let target = loaded.sample_animation(to.clip_index, to.time).unwrap();
        let mut blended = Vec::new();
        let mut node_transforms = Vec::new();

        loaded
            .sample_blended_animations_with_nodes_into(
                from,
                to,
                0.0,
                &mut blended,
                &mut node_transforms,
            )
            .unwrap();
        assert!(blended.iter().zip(&source).all(|(blended, source)| {
            blended
                .node_transform
                .abs_diff_eq(source.node_transform, 1e-5)
                && blended.skin_matrices.len() == 19
                && blended
                    .skin_matrices
                    .iter()
                    .zip(&source.skin_matrices)
                    .all(|(blended, source)| blended.abs_diff_eq(*source, 1e-5))
        }));

        loaded
            .sample_blended_animations_with_nodes_into(
                from,
                to,
                0.5,
                &mut blended,
                &mut node_transforms,
            )
            .unwrap();
        assert!(!node_transforms.is_empty());
        assert!(blended.iter().all(|instance| {
            instance
                .skin_matrices
                .iter()
                .all(|matrix| matrix.is_finite())
        }));
        assert!(
            blended
                .iter()
                .zip(&source)
                .zip(&target)
                .any(|((blended, source), target)| blended
                    .skin_matrices
                    .iter()
                    .zip(&source.skin_matrices)
                    .zip(&target.skin_matrices)
                    .any(|((blended, source), target)| {
                        !blended.abs_diff_eq(*source, 1e-4) && !blended.abs_diff_eq(*target, 1e-4)
                    }))
        );

        loaded
            .sample_blended_animations_with_nodes_into(
                from,
                to,
                1.0,
                &mut blended,
                &mut node_transforms,
            )
            .unwrap();
        assert!(blended.iter().zip(&target).all(|(blended, target)| {
            blended
                .node_transform
                .abs_diff_eq(target.node_transform, 1e-5)
                && blended.skin_matrices.len() == 19
                && blended
                    .skin_matrices
                    .iter()
                    .zip(&target.skin_matrices)
                    .all(|(blended, target)| blended.abs_diff_eq(*target, 1e-5))
        }));
    }

    #[test]
    fn samples_linear_morph_target_weights() {
        let channel = AnimationChannelData {
            node_index: 0,
            path: AnimationPath::MorphTargetWeights,
            interpolation: Interpolation::Linear,
            times: vec![0.0, 1.0],
            values: Vec::new(),
            morph_values: Some(vec![0.0, 1.0, 1.0, 0.0]),
        };
        assert_eq!(sample_morph_channel(&channel, 0.25, 2), vec![0.25, 0.75]);
        assert_eq!(sample_morph_channel(&channel, 1.0, 2), vec![1.0, 0.0]);
    }

    #[test]
    fn linear_morph_interpolation_avoids_overflow_for_finite_endpoints() {
        let channel = AnimationChannelData {
            node_index: 0,
            path: AnimationPath::MorphTargetWeights,
            interpolation: Interpolation::Linear,
            times: vec![0.0, 1.0],
            values: Vec::new(),
            morph_values: Some(vec![-f32::MAX, f32::MAX]),
        };

        assert_eq!(sample_morph_channel(&channel, 0.5, 1), vec![0.0]);
    }

    #[test]
    fn rejects_non_finite_sampled_morph_weights_without_applying_them() {
        let clip = AnimationClipData {
            channels: vec![AnimationChannelData {
                node_index: 0,
                path: AnimationPath::MorphTargetWeights,
                interpolation: Interpolation::CubicSpline,
                times: vec![0.0, f32::MAX],
                values: Vec::new(),
                morph_values: Some(vec![0.0, 0.0, f32::MAX, f32::MAX, 0.0, 0.0]),
            }],
        };
        let mut morph_weights = vec![vec![0.25]];

        let result = apply_animation_channels(
            &clip,
            f32::MAX,
            f32::MAX * 0.25,
            &mut [],
            &mut morph_weights,
        );

        assert!(result.is_err());
        assert_eq!(morph_weights, vec![vec![0.25]]);
    }

    #[test]
    fn samples_step_linear_and_cubic_animation_channels() {
        let channel = |interpolation, values| AnimationChannelData {
            node_index: 0,
            path: AnimationPath::Translation,
            interpolation,
            times: vec![0.0, 1.0],
            values,
            morph_values: None,
        };
        let step = channel(Interpolation::Step, vec![[0.0; 4], [2.0, 0.0, 0.0, 0.0]]);
        let linear = channel(Interpolation::Linear, vec![[0.0; 4], [2.0, 0.0, 0.0, 0.0]]);
        let cubic = channel(
            Interpolation::CubicSpline,
            vec![
                [0.0; 4],
                [0.0; 4],
                [0.0; 4],
                [0.0; 4],
                [1.0, 0.0, 0.0, 0.0],
                [0.0; 4],
            ],
        );

        assert_eq!(sample_channel(&step, 0.75)[0], 0.0);
        assert_eq!(sample_channel(&linear, 0.25)[0], 0.5);
        assert_eq!(sample_channel(&cubic, 0.5)[0], 0.5);
    }

    #[test]
    fn expands_single_channel_images_to_rgba() {
        let image = gltf::image::Data {
            pixels: vec![128, 64],
            format: gltf::image::Format::R8G8,
            width: 1,
            height: 1,
        };
        let converted = convert_image(&image).unwrap();

        assert_eq!(converted.rgba, [128, 128, 128, 64]);
    }

    #[test]
    fn downscales_large_imported_images_to_the_texture_budget() {
        let image = gltf::image::Data {
            pixels: vec![128; 8192],
            format: gltf::image::Format::R8,
            width: 8192,
            height: 1,
        };
        let converted = convert_image(&image).unwrap();

        assert_eq!(converted.width, MAX_IMPORTED_TEXTURE_DIMENSION);
        assert_eq!(converted.height, 1);
        assert_eq!(
            converted.rgba.len(),
            (MAX_IMPORTED_TEXTURE_DIMENSION * 4) as usize
        );
    }

    #[test]
    fn estimates_converted_image_budget_after_texture_dimension_limits() {
        let images = [
            gltf::image::Data {
                pixels: Vec::new(),
                format: gltf::image::Format::R8,
                width: MAX_IMPORTED_TEXTURE_DIMENSION * 2,
                height: 2,
            },
            gltf::image::Data {
                pixels: Vec::new(),
                format: gltf::image::Format::R8,
                width: 1,
                height: 1,
            },
        ];

        assert_eq!(
            estimate_converted_image_bytes(&images).unwrap(),
            u64::from(MAX_IMPORTED_TEXTURE_DIMENSION) * 4 + 4
        );
    }

    #[test]
    fn downscales_gltf_images_to_fit_the_shared_image_budget() {
        let mut images = [GltfImageData {
            width: 4,
            height: 4,
            rgba: vec![255; 4 * 4 * 4],
            binary_alpha_mask: false,
            base_color_mip_levels: None,
            metallic_roughness_mip_levels: None,
            normal_mip_levels: None,
            data_mip_levels: None,
            emissive_mip_levels: None,
        }];

        fit_images_to_byte_budget(&mut images, 16, None).unwrap();

        assert_eq!((images[0].width, images[0].height), (2, 2));
        assert_eq!(images[0].rgba.len(), 16);
    }

    #[test]
    fn downscales_gltf_images_when_the_mipmap_budget_is_exceeded() {
        let mut images = [GltfImageData {
            width: 4,
            height: 4,
            rgba: vec![255; 4 * 4 * 4],
            binary_alpha_mask: false,
            base_color_mip_levels: None,
            metallic_roughness_mip_levels: None,
            normal_mip_levels: None,
            data_mip_levels: None,
            emissive_mip_levels: None,
        }];

        fit_images_to_mipmap_budget(&mut images, &[1], 64).unwrap();

        assert!(images[0].width < 4);
        assert!(mipmap_chain_byte_size(images[0].width, images[0].height).unwrap() <= 64);
    }

    #[test]
    fn prepares_mipmaps_only_for_material_images() {
        let mut images = vec![
            GltfImageData {
                width: 2,
                height: 2,
                rgba: vec![255; 16],
                binary_alpha_mask: false,
                base_color_mip_levels: None,
                metallic_roughness_mip_levels: None,
                normal_mip_levels: None,
                data_mip_levels: None,
                emissive_mip_levels: None,
            },
            GltfImageData {
                width: 2,
                height: 2,
                rgba: vec![128; 16],
                binary_alpha_mask: false,
                base_color_mip_levels: None,
                metallic_roughness_mip_levels: None,
                normal_mip_levels: None,
                data_mip_levels: None,
                emissive_mip_levels: None,
            },
        ];
        let materials = [GltfMaterialData {
            base_color_factor: [1.0; 4],
            roughness_factor: 1.0,
            metallic_factor: 0.0,
            specular_glossiness: false,
            unlit: false,
            alpha_mode: 0,
            alpha_cutoff: 0.5,
            double_sided: false,
            transmission_factor: 0.0,
            ior: 1.5,
            specular_factor: 1.0,
            specular_color_factor: [1.0; 3],
            clearcoat_factor: 0.7,
            clearcoat_roughness_factor: 0.3,
            clearcoat_image: Some(1),
            clearcoat_tex_coord: 0,
            clearcoat_transform: IDENTITY_UV_TRANSFORM,
            clearcoat_roughness_image: Some(1),
            clearcoat_roughness_tex_coord: 0,
            clearcoat_roughness_transform: IDENTITY_UV_TRANSFORM,
            clearcoat_normal_image: Some(1),
            clearcoat_normal_tex_coord: 0,
            clearcoat_normal_scale: 0.5,
            clearcoat_normal_transform: IDENTITY_UV_TRANSFORM,
            emissive_factor: [0.0; 3],
            emissive_strength: 1.0,
            occlusion_strength: 1.0,
            base_color_image: Some(0),
            base_color_tex_coord: 0,
            base_color_transform: IDENTITY_UV_TRANSFORM,
            metallic_roughness_image: None,
            metallic_roughness_tex_coord: 0,
            metallic_roughness_transform: IDENTITY_UV_TRANSFORM,
            normal_image: None,
            normal_tex_coord: 0,
            normal_scale: 1.0,
            normal_transform: IDENTITY_UV_TRANSFORM,
            occlusion_image: Some(1),
            occlusion_tex_coord: 0,
            occlusion_transform: IDENTITY_UV_TRANSFORM,
            emissive_image: Some(1),
            emissive_tex_coord: 0,
            emissive_transform: IDENTITY_UV_TRANSFORM,
            specular_image: Some(1),
            specular_tex_coord: 0,
            specular_transform: IDENTITY_UV_TRANSFORM,
            specular_color_image: None,
            specular_color_tex_coord: 0,
            specular_color_transform: IDENTITY_UV_TRANSFORM,
            transmission_image: Some(1),
            transmission_tex_coord: 0,
            transmission_transform: IDENTITY_UV_TRANSFORM,
            thickness_factor: 1.0,
            thickness_image: Some(1),
            thickness_tex_coord: 0,
            thickness_transform: IDENTITY_UV_TRANSFORM,
            attenuation_distance: 0.0,
            attenuation_color: [1.0; 3],
        }];

        prepare_image_mip_levels(&mut images, &materials).unwrap();

        assert_eq!(images[0].base_color_mip_levels.as_ref().unwrap().len(), 2);
        assert!(images[0].metallic_roughness_mip_levels.is_none());
        assert!(images[0].normal_mip_levels.is_none());
        assert!(images[0].data_mip_levels.is_none());
        assert!(images[0].emissive_mip_levels.is_none());
        assert_eq!(images[1].data_mip_levels.as_ref().unwrap().len(), 2);
        assert_eq!(images[1].emissive_mip_levels.as_ref().unwrap().len(), 2);
        assert_eq!(images[1].normal_mip_levels.as_ref().unwrap().len(), 2);
        assert!(images[1].base_color_mip_levels.is_none());
    }

    #[test]
    fn rejects_texture_mipmaps_above_the_memory_budget() {
        let image = GltfImageData {
            width: 8192,
            height: 8192,
            rgba: Vec::new(),
            binary_alpha_mask: false,
            base_color_mip_levels: None,
            metallic_roughness_mip_levels: None,
            normal_mip_levels: None,
            data_mip_levels: None,
            emissive_mip_levels: None,
        };
        let mut total_bytes = 0;

        assert!(reserve_mipmap_budget(&image, &mut total_bytes).is_err());
        assert_eq!(total_bytes, 0);
    }

    #[test]
    fn binary_transparency_is_detected_as_a_cutout_mask() {
        let binary_alpha = GltfImageData {
            width: 2,
            height: 1,
            rgba: vec![255, 0, 0, 0, 0, 255, 0, 255],
            binary_alpha_mask: true,
            base_color_mip_levels: None,
            metallic_roughness_mip_levels: None,
            normal_mip_levels: None,
            data_mip_levels: None,
            emissive_mip_levels: None,
        };
        assert!(is_binary_cutout_texture(&binary_alpha));

        let smooth_alpha = GltfImageData {
            width: 2,
            height: 1,
            rgba: vec![255, 0, 0, 128, 0, 255, 0, 255],
            binary_alpha_mask: false,
            ..binary_alpha
        };

        assert!(!is_binary_cutout_texture(&smooth_alpha));
    }

    #[test]
    fn external_bin_over_the_file_limit_is_rejected() {
        let directory = std::env::temp_dir().join(format!(
            "bone_smashing_external_bin_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let scene_path = directory.join("external.gltf");
        std::fs::write(
            &scene_path,
            r#"{"asset":{"version":"2.0"},"buffers":[{"uri":"external.bin","byteLength":257}]}"#,
        )
        .unwrap();
        std::fs::write(directory.join("external.bin"), vec![0_u8; 257]).unwrap();

        let result = GltfModelData::load_with_limits(&scene_path, 256, 512);

        assert!(result.is_err());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn external_image_over_the_file_limit_is_rejected() {
        let directory = std::env::temp_dir().join(format!(
            "bone_smashing_external_image_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let scene_path = directory.join("external.gltf");
        std::fs::write(
            &scene_path,
            r#"{"asset":{"version":"2.0"},"images":[{"uri":"external.png"}]}"#,
        )
        .unwrap();
        std::fs::write(directory.join("external.png"), vec![0_u8; 257]).unwrap();

        let result = GltfModelData::load_with_limits(&scene_path, 256, 512);

        assert!(result.is_err());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn data_uri_is_counted_against_the_import_budget() {
        let mut budget = ImportBudget::new(2);

        assert!(
            load_gltf_resource_uri(
                "data:application/octet-stream;base64,AQID",
                None,
                &mut budget,
                4,
                None,
            )
            .is_err()
        );
        assert_eq!(budget.remaining(), 2);
    }
}
