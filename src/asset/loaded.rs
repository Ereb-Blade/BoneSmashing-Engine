use crate::asset::gltf::LoadedGltfModel;
use crate::core::{MaterialId, MeshId};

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
