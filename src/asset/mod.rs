pub mod gltf;
pub mod gltf_types;
pub mod image;
pub mod material;
pub mod mesh;

use std::path::Path;

use gltf::GltfModelData;
use mesh::ObjModelData;

pub use material::MaterialParams;

#[derive(Debug)]
pub enum ParsedAsset {
    Gltf(GltfModelData),
    Obj(ObjModelData),
}

pub fn parse_asset(path: &Path) -> Result<ParsedAsset, String> {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| format!("Unsupported model file: {}", path.display()))?;
    match extension.as_str() {
        "glb" | "gltf" => GltfModelData::load(path).map(ParsedAsset::Gltf),
        "obj" => ObjModelData::load(path)
            .map(ParsedAsset::Obj)
            .map_err(|error| format!("{}: {error}", path.display())),
        _ => Err(format!(
            "Unsupported model format: .{extension}. Choose .glb, .gltf, or .obj"
        )),
    }
}
