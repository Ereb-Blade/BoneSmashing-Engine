pub mod gltf;
pub mod gltf_types;
pub mod image;
pub mod loaded;
pub mod material;
pub mod mesh;
pub(crate) mod prepared;

pub use loaded::{LoadedAsset, LoadedObjInstance, LoadedObjModel};

use std::io::{self, Read};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use gltf::GltfModelData;
use mesh::ObjModelData;

pub use material::MaterialParams;

pub(crate) const MAX_ASSET_FILE_SIZE: u64 = 256 * 1024 * 1024;
pub(crate) const MAX_IMPORT_TOTAL_SIZE: u64 = 512 * 1024 * 1024;

pub(crate) struct ImportBudget {
    remaining: u64,
}

impl ImportBudget {
    pub(crate) fn new(total_size: u64) -> Self {
        Self {
            remaining: total_size,
        }
    }

    pub(crate) fn remaining(&self) -> u64 {
        self.remaining
    }

    pub(crate) fn reserve(&mut self, size: u64) -> io::Result<()> {
        if size > self.remaining {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Asset import exceeds the total import budget",
            ));
        }
        self.remaining -= size;
        Ok(())
    }
}

#[cfg(test)]
pub(crate) fn read_bounded(path: &Path, max_size: u64) -> io::Result<Vec<u8>> {
    read_bounded_cancellable(path, max_size, None)
}

pub(crate) fn read_bounded_cancellable(
    path: &Path,
    max_size: u64,
    cancellation: Option<&AtomicBool>,
) -> io::Result<Vec<u8>> {
    check_cancelled(cancellation)?;
    let file = std::fs::File::open(path)?;
    read_bounded_from_reader(file, max_size, cancellation)
}

fn read_bounded_from_reader(
    reader: impl Read,
    max_size: u64,
    cancellation: Option<&AtomicBool>,
) -> io::Result<Vec<u8>> {
    check_cancelled(cancellation)?;
    let mut data = Vec::new();
    let read_limit = max_size
        .checked_add(1)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Read limit overflow"))?;
    let mut reader = reader.take(read_limit);
    let mut chunk = [0_u8; 64 * 1024];
    loop {
        check_cancelled(cancellation)?;
        let remaining = read_limit.saturating_sub(data.len() as u64);
        if remaining == 0 {
            break;
        }
        let read_size = (chunk.len() as u64).min(remaining) as usize;
        let bytes_read = reader.read(&mut chunk[..read_size])?;
        if bytes_read == 0 {
            break;
        }
        data.extend_from_slice(&chunk[..bytes_read]);
    }
    check_cancelled(cancellation)?;
    if data.len() as u64 > max_size {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Asset exceeds maximum file size",
        ));
    }
    Ok(data)
}

pub(crate) fn read_bounded_resource_with_limit_cancellable(
    path: &Path,
    budget: &mut ImportBudget,
    max_file_size: u64,
    cancellation: Option<&AtomicBool>,
) -> io::Result<Vec<u8>> {
    let read_limit = budget.remaining().min(max_file_size);
    let data = read_bounded_cancellable(path, read_limit, cancellation)?;
    budget.reserve(data.len() as u64)?;
    Ok(data)
}

pub(crate) fn check_cancelled(cancellation: Option<&AtomicBool>) -> io::Result<()> {
    if cancellation.is_some_and(|token| token.load(Ordering::Acquire)) {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Asset import cancelled",
        ));
    }
    Ok(())
}

#[derive(Debug)]
pub enum ParsedAsset {
    Gltf(GltfModelData),
    Obj(ObjModelData),
}

pub fn parse_asset(path: &Path) -> Result<ParsedAsset, String> {
    parse_asset_cancellable(path, None)
}

pub(crate) fn parse_asset_cancellable(
    path: &Path,
    cancellation: Option<&AtomicBool>,
) -> Result<ParsedAsset, String> {
    check_cancelled(cancellation).map_err(|error| error.to_string())?;
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| format!("Unsupported model file: {}", path.display()))?;
    match extension.as_str() {
        "glb" | "gltf" => {
            GltfModelData::load_cancellable(path, cancellation).map(ParsedAsset::Gltf)
        }
        "obj" => ObjModelData::load_cancellable(path, cancellation)
            .map(ParsedAsset::Obj)
            .map_err(|error| format!("{}: {error}", path.display())),
        _ => Err(format!(
            "Unsupported model format: .{extension}. Choose .glb, .gltf, or .obj"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn bounded_read_accepts_exact_limit_and_rejects_one_byte_over() {
        let path = std::env::temp_dir().join(format!(
            "bone_smashing_bounded_read_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::write(&path, [0_u8; 4]).unwrap();

        assert_eq!(read_bounded(&path, 5).unwrap().len(), 4);
        assert_eq!(read_bounded(&path, 4).unwrap().len(), 4);
        assert!(read_bounded(&path, 3).is_err());

        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn bounded_read_catches_file_growth_after_metadata() {
        let path = std::env::temp_dir().join(format!(
            "bone_smashing_bounded_growth_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::write(&path, [0_u8; 3]).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 3);
        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(&[0_u8; 2])
            .unwrap();

        assert!(read_bounded(&path, 4).is_err());

        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn resource_budget_rejects_sum_overflow() {
        let path = std::env::temp_dir().join(format!(
            "bone_smashing_resource_budget_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::write(&path, [0_u8; 2]).unwrap();
        let mut budget = ImportBudget::new(4);
        budget.reserve(3).unwrap();

        assert!(read_bounded_resource_with_limit_cancellable(&path, &mut budget, 8, None).is_err());
        assert_eq!(budget.remaining(), 1);

        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn cancellable_read_stops_before_opening_file() {
        let cancellation = AtomicBool::new(true);
        let path = std::env::temp_dir().join("missing-cancelled-model.glb");

        assert!(read_bounded_cancellable(&path, 4, Some(&cancellation)).is_err());
    }

    #[test]
    fn bounded_read_observes_cancellation_between_reads() {
        struct CancelAfterRead<'a> {
            cancellation: &'a AtomicBool,
            read_once: bool,
        }

        impl Read for CancelAfterRead<'_> {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                if self.read_once || buffer.is_empty() {
                    return Ok(0);
                }
                buffer[0] = 7;
                self.read_once = true;
                self.cancellation.store(true, Ordering::Release);
                Ok(1)
            }
        }

        let cancellation = AtomicBool::new(false);
        let reader = CancelAfterRead {
            cancellation: &cancellation,
            read_once: false,
        };
        let error = read_bounded_from_reader(reader, 8, Some(&cancellation)).unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    }
}
