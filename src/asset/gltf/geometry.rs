use std::collections::HashMap;
use std::sync::atomic::AtomicBool;

use crate::asset::mesh::{
    MeshData, MorphTargetData, SkinVertex, UvSetsVertex, Vertex, calculate_normals,
    calculate_tangents, calculate_tangents_with_uv,
};

use super::GltfPrimitiveData;
use super::hierarchy::read_morph_target_names;
use super::materials::GltfMaterialData;
use crate::asset::check_cancelled;

type PrimitiveLookup = HashMap<(usize, usize), usize>;

pub(super) fn read_primitives(
    document: &gltf::Document,
    buffers: &[gltf::buffer::Data],
    materials: &[GltfMaterialData],
    default_material_index: usize,
    cancellation: Option<&AtomicBool>,
) -> Result<(Vec<GltfPrimitiveData>, PrimitiveLookup), String> {
    let mut primitives = Vec::new();
    let mut primitive_indices = HashMap::new();
    for mesh in document.meshes() {
        check_cancelled(cancellation).map_err(|error| error.to_string())?;
        for (primitive_index, primitive) in mesh.primitives().enumerate() {
            check_cancelled(cancellation).map_err(|error| error.to_string())?;
            if primitive.mode() != gltf::mesh::Mode::Triangles {
                return Err(format!(
                    "mesh '{}' contains a non-triangle primitive",
                    mesh.name().unwrap_or("unnamed")
                ));
            }

            let reader = primitive.reader(|buffer| {
                buffers
                    .get(buffer.index())
                    .map(|buffer_data| buffer_data.0.as_slice())
            });
            let positions: Vec<[f32; 3]> = reader
                .read_positions()
                .ok_or_else(|| {
                    format!(
                        "mesh '{}' primitive has no POSITION attribute",
                        mesh.name().unwrap_or("unnamed")
                    )
                })?
                .collect();
            let morph_target_names = read_morph_target_names(
                mesh.extras().as_ref().map(|extras| extras.get()),
                primitive.morph_targets().count(),
            );
            let mut morph_targets = Vec::new();
            for (target_index, morph_target) in primitive.morph_targets().enumerate() {
                let read_vec3 = |accessor: gltf::Accessor<'_>| {
                    gltf::accessor::Iter::<[f32; 3]>::new(accessor, |buffer| {
                        buffers
                            .get(buffer.index())
                            .map(|buffer_data| buffer_data.0.as_slice())
                    })
                    .map(|values| values.collect::<Vec<_>>())
                };
                let Some(position_values) = morph_target.positions().and_then(read_vec3) else {
                    return Err(format!(
                        "mesh '{}' morph target {target_index} has no POSITION displacement",
                        mesh.name().unwrap_or("unnamed")
                    ));
                };
                if position_values.len() != positions.len()
                    || position_values
                        .iter()
                        .flatten()
                        .any(|value| !value.is_finite())
                {
                    return Err(format!(
                        "mesh '{}' morph target {target_index} contains invalid POSITION displacements",
                        mesh.name().unwrap_or("unnamed")
                    ));
                }
                let normal_values = morph_target
                    .normals()
                    .and_then(read_vec3)
                    .map(|values| {
                        if values.len() != positions.len()
                            || values.iter().flatten().any(|value| !value.is_finite())
                        {
                            Err(format!(
                                "mesh '{}' morph target {target_index} contains invalid NORMAL displacements",
                                mesh.name().unwrap_or("unnamed")
                            ))
                        } else {
                            Ok(values)
                        }
                    })
                    .transpose()?;
                let tangent_values = morph_target
                    .tangents()
                    .and_then(read_vec3)
                    .map(|values| {
                        if values.len() != positions.len()
                            || values.iter().flatten().any(|value| !value.is_finite())
                        {
                            Err(format!(
                                "mesh '{}' morph target {target_index} contains invalid TANGENT displacements",
                                mesh.name().unwrap_or("unnamed")
                            ))
                        } else {
                            Ok(values)
                        }
                    })
                    .transpose()?;
                morph_targets.push(MorphTargetData {
                    name: morph_target_names[target_index].clone(),
                    positions: position_values,
                    normals: normal_values,
                    tangents: tangent_values,
                });
            }
            if positions.is_empty() || positions.len() > u32::MAX as usize {
                return Err(format!(
                    "mesh '{}' has an invalid vertex count",
                    mesh.name().unwrap_or("unnamed")
                ));
            }

            let normals: Option<Vec<[f32; 3]>> = reader.read_normals().map(Iterator::collect);
            let source_tangents: Option<Vec<[f32; 4]>> =
                reader.read_tangents().map(Iterator::collect);
            let tex_coords: [Option<Vec<[f32; 2]>>; 4] = std::array::from_fn(|set| {
                reader
                    .read_tex_coords(set as u32)
                    .map(|coordinates| coordinates.into_f32().collect())
            });
            let colors: Option<Vec<[f32; 4]>> = reader
                .read_colors(0)
                .map(|colors| colors.into_rgba_f32().collect());
            let joints: Option<Vec<[u16; 4]>> = reader
                .read_joints(0)
                .map(|joints| joints.into_u16().collect());
            let weights: Option<Vec<[f32; 4]>> = reader
                .read_weights(0)
                .map(|weights| weights.into_f32().collect());
            let joints1: Option<Vec<[u16; 4]>> = reader
                .read_joints(1)
                .map(|joints| joints.into_u16().collect());
            let weights1: Option<Vec<[f32; 4]>> = reader
                .read_weights(1)
                .map(|weights| weights.into_f32().collect());
            let indices: Vec<u32> = reader
                .read_indices()
                .map(|indices| indices.into_u32().collect())
                .unwrap_or_else(|| (0..positions.len() as u32).collect());

            if indices.is_empty()
                || !indices.len().is_multiple_of(3)
                || u32::try_from(indices.len()).is_err()
                || indices
                    .iter()
                    .any(|&index| index as usize >= positions.len())
            {
                return Err(format!(
                    "mesh '{}' primitive has invalid triangle indices",
                    mesh.name().unwrap_or("unnamed")
                ));
            }
            if normals
                .as_ref()
                .is_some_and(|values| values.len() != positions.len())
                || source_tangents
                    .as_ref()
                    .is_some_and(|values| values.len() != positions.len())
                || source_tangents.as_ref().is_some_and(|values| {
                    values.iter().any(|tangent| {
                        glam::Vec3::new(tangent[0], tangent[1], tangent[2]).length_squared()
                            <= f32::EPSILON
                            || tangent[3].abs() < 0.5
                    })
                })
                || tex_coords
                    .iter()
                    .flatten()
                    .any(|values| values.len() != positions.len())
                || colors
                    .as_ref()
                    .is_some_and(|values| values.len() != positions.len())
                || joints
                    .as_ref()
                    .is_some_and(|values| values.len() != positions.len())
                || weights
                    .as_ref()
                    .is_some_and(|values| values.len() != positions.len())
                || joints.is_some() != weights.is_some()
                || joints1
                    .as_ref()
                    .is_some_and(|values| values.len() != positions.len())
                || weights1
                    .as_ref()
                    .is_some_and(|values| values.len() != positions.len())
                || joints1.is_some() != weights1.is_some()
            {
                return Err(format!(
                    "mesh '{}' primitive has mismatched vertex attributes",
                    mesh.name().unwrap_or("unnamed")
                ));
            }
            if positions.iter().flatten().any(|value| !value.is_finite())
                || normals
                    .iter()
                    .flatten()
                    .flatten()
                    .any(|value| !value.is_finite())
                || source_tangents
                    .iter()
                    .flatten()
                    .flatten()
                    .any(|value| !value.is_finite())
                || tex_coords
                    .iter()
                    .flatten()
                    .flatten()
                    .flatten()
                    .any(|value| !value.is_finite())
                || colors
                    .iter()
                    .flatten()
                    .flatten()
                    .any(|value| !value.is_finite())
                || weights
                    .iter()
                    .flatten()
                    .flatten()
                    .any(|value| !value.is_finite() || *value < 0.0)
                || weights1
                    .iter()
                    .flatten()
                    .flatten()
                    .any(|value| !value.is_finite() || *value < 0.0)
            {
                return Err(format!(
                    "mesh '{}' primitive contains non-finite vertex data",
                    mesh.name().unwrap_or("unnamed")
                ));
            }

            let positions_flat: Vec<f32> = positions.iter().flatten().copied().collect();
            let fallback_normals = calculate_normals(&positions_flat, &indices);
            let vertices: Vec<Vertex> = positions
                .iter()
                .enumerate()
                .map(|(index, position)| {
                    let normal = normals
                        .as_ref()
                        .map(|normals| glam::Vec3::from_array(normals[index]))
                        .filter(|normal| normal.length_squared() > f32::EPSILON)
                        .map_or_else(
                            || fallback_normals[index],
                            |normal| normal.normalize().to_array(),
                        );
                    let color = colors
                        .as_ref()
                        .map(|colors| {
                            let color = colors[index];
                            [color[0], color[1], color[2]]
                        })
                        .unwrap_or([1.0; 3]);

                    Vertex {
                        position: *position,
                        normal,
                        color,
                        tex_coords: tex_coords[0]
                            .as_ref()
                            .map(|coordinates| coordinates[index])
                            .unwrap_or([0.0; 2]),
                    }
                })
                .collect();
            let uv_sets: Vec<UvSetsVertex> = (0..positions.len())
                .map(|index| {
                    let get_uv = |set: usize| {
                        tex_coords[set]
                            .as_ref()
                            .map(|coordinates| coordinates[index])
                            .unwrap_or([0.0; 2])
                    };
                    let uv0 = get_uv(0);
                    let uv1 = get_uv(1);
                    let uv2 = get_uv(2);
                    let uv3 = get_uv(3);
                    UvSetsVertex([
                        [uv0[0], uv0[1], uv1[0], uv1[1]],
                        [uv2[0], uv2[1], uv3[0], uv3[1]],
                    ])
                })
                .collect();
            let material_index = primitive
                .material()
                .index()
                .unwrap_or(default_material_index);
            let material = materials.get(material_index).ok_or_else(|| {
                format!(
                    "mesh '{}' refers to a missing material",
                    mesh.name().unwrap_or("unnamed")
                )
            })?;
            for (image, tex_coord, texture_name) in [
                (
                    material.base_color_image,
                    material.base_color_tex_coord,
                    "base-color",
                ),
                (
                    material.metallic_roughness_image,
                    material.metallic_roughness_tex_coord,
                    "metallic-roughness",
                ),
                (material.normal_image, material.normal_tex_coord, "normal"),
            ] {
                if image.is_some()
                    && tex_coords
                        .get(tex_coord as usize)
                        .and_then(Option::as_ref)
                        .is_none()
                {
                    return Err(format!(
                        "mesh '{}' uses material '{}' with a {texture_name} texture on TEXCOORD_{tex_coord}, but the primitive has no matching attribute",
                        mesh.name().unwrap_or("unnamed"),
                        document
                            .materials()
                            .nth(material_index)
                            .and_then(|material| material.name())
                            .unwrap_or("unnamed")
                    ));
                }
            }
            let tangent_tex_coord = if material.normal_image.is_some() {
                material.normal_tex_coord
            } else {
                0
            };
            let tangent_uvs = tex_coords[tangent_tex_coord as usize]
                .as_deref()
                .unwrap_or(&[]);
            let tangents = if tangent_tex_coord == 0 {
                source_tangents.map_or_else(
                    || calculate_tangents(&vertices, &indices),
                    |tangents| {
                        tangents
                            .into_iter()
                            .map(|tangent| {
                                let direction =
                                    glam::Vec3::from_array([tangent[0], tangent[1], tangent[2]])
                                        .normalize_or_zero();
                                [direction.x, direction.y, direction.z, tangent[3].signum()]
                            })
                            .collect()
                    },
                )
            } else {
                calculate_tangents_with_uv(&vertices, tangent_uvs, &indices)
            };
            let skin_vertices = positions
                .iter()
                .enumerate()
                .map(|(index, _)| {
                    let has_skin_data = joints.is_some() || joints1.is_some();
                    let mut influences = Vec::with_capacity(8);
                    if let (Some(joints), Some(weights)) = (&joints, &weights) {
                        influences.extend(
                            joints[index]
                                .iter()
                                .zip(weights[index])
                                .map(|(&joint, weight)| (u32::from(joint), weight)),
                        );
                    }
                    if let (Some(joints), Some(weights)) = (&joints1, &weights1) {
                        influences.extend(
                            joints[index]
                                .iter()
                                .zip(weights[index])
                                .map(|(&joint, weight)| (u32::from(joint), weight)),
                        );
                    }
                    influences.sort_by(|left, right| right.1.total_cmp(&left.1));
                    influences.truncate(4);
                    let sum = influences.iter().map(|(_, weight)| weight).sum::<f32>();
                    if has_skin_data && (!sum.is_finite() || sum <= f32::EPSILON) {
                        return Err(format!(
                            "mesh '{}' has a vertex with no valid skin weights",
                            mesh.name().unwrap_or("unnamed")
                        ));
                    }
                    let mut joint_indices = [0; 4];
                    let mut normalized_weights = [0.0; 4];
                    for (slot, (joint, weight)) in influences.into_iter().enumerate() {
                        joint_indices[slot] = joint;
                        normalized_weights[slot] = weight / sum;
                    }
                    Ok(SkinVertex {
                        joints: joint_indices,
                        weights: normalized_weights,
                    })
                })
                .collect::<Result<Vec<_>, String>>()?;

            let primitive_data_index = primitives.len();
            primitive_indices.insert((mesh.index(), primitive_index), primitive_data_index);
            primitives.push(GltfPrimitiveData {
                mesh: MeshData {
                    vertices,
                    uv_sets,
                    indices,
                    skin_vertices,
                    tangents,
                    morph_targets,
                },
                material_index,
            });
        }
    }

    Ok((primitives, primitive_indices))
}
