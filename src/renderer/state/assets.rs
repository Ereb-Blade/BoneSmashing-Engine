use crate::asset::LoadedAsset;
use crate::asset::prepared::CpuPreparedAsset;
use crate::renderer::assets::AssetUploadContext;
use crate::renderer::material::Material;
use crate::renderer::mesh::Mesh;
use std::path::Path;

pub(super) fn commit_staged_asset_batch<T, M, A, P>(
    active_meshes: &mut Vec<M>,
    active_materials: &mut Vec<A>,
    mut staged_meshes: Vec<M>,
    mut staged_materials: Vec<A>,
    upload_result: Result<(T, P), String>,
    gpu_result: Result<(), String>,
) -> Result<(T, P), String> {
    let (loaded, prepared) = match (upload_result, gpu_result) {
        (Ok(staged), Ok(())) => staged,
        (Err(upload_error), Err(gpu_error)) => {
            return Err(format!("{upload_error}; {gpu_error}"));
        }
        (Err(upload_error), Ok(())) => return Err(upload_error),
        (Ok(_), Err(gpu_error)) => return Err(gpu_error),
    };

    active_meshes.append(&mut staged_meshes);
    active_materials.append(&mut staged_materials);
    Ok((loaded, prepared))
}

pub(crate) struct GpuAssetStager {
    pub(super) device: wgpu::Device,
    pub(super) queue: wgpu::Queue,
    pub(super) texture_bind_group_layout: wgpu::BindGroupLayout,
    pub(super) mesh_id_base: usize,
    pub(super) material_id_base: usize,
    pub(super) morph_delta_record_count: usize,
}

pub(crate) struct StagedGpuBatch {
    pub(crate) meshes: Vec<Mesh>,
    pub(crate) materials: Vec<Material>,
    pub(super) mesh_id_base: usize,
    pub(super) material_id_base: usize,
    pub(super) morph_delta_record_count_base: usize,
    pub(super) morph_delta_record_count: usize,
}

impl GpuAssetStager {
    pub(crate) fn stage(
        &mut self,
        prepared: CpuPreparedAsset,
        path: &Path,
    ) -> Result<(LoadedAsset, StagedGpuBatch), String> {
        let mesh_id_base = self.mesh_id_base;
        let material_id_base = self.material_id_base;
        let mut staged_meshes = Vec::new();
        let mut staged_materials = Vec::new();
        let mut staged_record_count = self.morph_delta_record_count;

        self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        self.device.push_error_scope(wgpu::ErrorFilter::Internal);
        let upload_result = {
            let mut context = AssetUploadContext {
                device: &self.device,
                queue: &self.queue,
                texture_bind_group_layout: &self.texture_bind_group_layout,
                meshes: &mut staged_meshes,
                materials: &mut staged_materials,
                morph_delta_record_count: &mut staged_record_count,
                mesh_id_base,
                material_id_base,
                cancellation: None,
            };
            context.upload_prepared_asset(prepared, path)
        };
        let internal_error = pollster::block_on(self.device.pop_error_scope());
        let out_of_memory_error = pollster::block_on(self.device.pop_error_scope());
        let validation_error = pollster::block_on(self.device.pop_error_scope());
        let errors = [
            internal_error.map(|error| format!("internal GPU error: {error}")),
            out_of_memory_error.map(|error| format!("GPU out-of-memory error: {error}")),
            validation_error.map(|error| format!("GPU validation error: {error}")),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
        let gpu_result = if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        };
        let loaded = match (upload_result, gpu_result) {
            (Ok(staged), Ok(())) => staged,
            (Err(upload_error), Err(gpu_error)) => {
                return Err(format!("{upload_error}; {gpu_error}"));
            }
            (Err(upload_error), Ok(())) => return Err(upload_error),
            (Ok(_), Err(gpu_error)) => return Err(gpu_error),
        };
        let morph_delta_record_count_base = self.morph_delta_record_count;
        self.morph_delta_record_count = staged_record_count;
        self.mesh_id_base += staged_meshes.len();
        self.material_id_base += staged_materials.len();
        Ok((
            loaded,
            StagedGpuBatch {
                meshes: staged_meshes,
                materials: staged_materials,
                mesh_id_base,
                material_id_base,
                morph_delta_record_count_base,
                morph_delta_record_count: staged_record_count,
            },
        ))
    }
}
