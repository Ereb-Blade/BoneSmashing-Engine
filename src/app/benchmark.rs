use crate::core::{MATERIAL_DEFAULT, MESH_CUBE};
use crate::math::Transform;
use crate::scene::{RenderObject, World};
use glam::{Quat, Vec3};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct BenchmarkConfig {
    pub scene_path: PathBuf,
    pub object_count: Option<usize>,
    pub runs: u32,
    pub width: u32,
    pub height: u32,
    pub render_scale: Option<f32>,
    pub shadows_enabled: Option<bool>,
    pub shadow_pcf_samples: Option<u32>,
    pub msaa_samples: Option<u32>,
    pub fullscreen: bool,
}

impl BenchmarkConfig {
    pub fn from_args(mut args: impl Iterator<Item = String>) -> Result<Option<Self>, String> {
        let mut benchmark = false;
        let mut scene_path = None;
        let mut object_count = None;
        let mut runs = 1;
        let mut width = 1280;
        let mut height = 720;
        let mut render_scale = None;
        let mut shadows_enabled = None;
        let mut shadow_pcf_samples = None;
        let mut msaa_samples = None;
        let mut fullscreen = false;

        while let Some(argument) = args.next() {
            match argument.as_str() {
                "--benchmark" => benchmark = true,
                "--benchmark-size" => {
                    benchmark = true;
                    let value = args
                        .next()
                        .ok_or_else(|| "--benchmark-size requires WIDTHxHEIGHT".to_owned())?;
                    let (w, h) = value
                        .split_once('x')
                        .ok_or_else(|| "--benchmark-size must use WIDTHxHEIGHT".to_owned())?;
                    width = w.parse().map_err(|_| {
                        "--benchmark-size width must be a positive integer".to_owned()
                    })?;
                    height = h.parse().map_err(|_| {
                        "--benchmark-size height must be a positive integer".to_owned()
                    })?;
                    if width == 0 || height == 0 {
                        return Err("--benchmark-size dimensions must be positive".to_owned());
                    }
                }
                "--benchmark-scene" => {
                    benchmark = true;
                    let value = args
                        .next()
                        .ok_or_else(|| "--benchmark-scene requires a scene path".to_owned())?;
                    scene_path = Some(PathBuf::from(value));
                }
                "--benchmark-objects" => {
                    benchmark = true;
                    let value = args.next().ok_or_else(|| {
                        "--benchmark-objects requires 1000, 10000, or 100000".to_owned()
                    })?;
                    let count = value.parse::<usize>().map_err(|_| {
                        "--benchmark-objects requires 1000, 10000, or 100000".to_owned()
                    })?;
                    if ![1_000, 10_000, 100_000].contains(&count) {
                        return Err(
                            "--benchmark-objects requires 1000, 10000, or 100000".to_owned()
                        );
                    }
                    object_count = Some(count);
                }
                "--benchmark-runs" => {
                    benchmark = true;
                    let value = args.next().ok_or_else(|| {
                        "--benchmark-runs requires a value from 1 to 10".to_owned()
                    })?;
                    runs = value
                        .parse::<u32>()
                        .map_err(|_| "--benchmark-runs requires a value from 1 to 10".to_owned())?;
                    if !(1..=10).contains(&runs) {
                        return Err("--benchmark-runs requires a value from 1 to 10".to_owned());
                    }
                }
                "--benchmark-render-scale" => {
                    benchmark = true;
                    let value = args.next().ok_or_else(|| {
                        "--benchmark-render-scale requires a value from 0.5 to 1.0".to_owned()
                    })?;
                    let scale = value.parse::<f32>().map_err(|_| {
                        "--benchmark-render-scale must be between 0.5 and 1.0".to_owned()
                    })?;
                    if !scale.is_finite() || !(0.5..=1.0).contains(&scale) {
                        return Err(
                            "--benchmark-render-scale must be between 0.5 and 1.0".to_owned()
                        );
                    }
                    render_scale = Some(scale);
                }
                "--benchmark-shadows" => {
                    benchmark = true;
                    shadows_enabled = Some(true);
                }
                "--benchmark-no-shadows" => {
                    benchmark = true;
                    shadows_enabled = Some(false);
                }
                "--benchmark-shadow-pcf-samples" => {
                    benchmark = true;
                    let value = args.next().ok_or_else(|| {
                        "--benchmark-shadow-pcf-samples requires 2, 4, 8, or 16".to_owned()
                    })?;
                    let samples = value.parse::<u32>().map_err(|_| {
                        "--benchmark-shadow-pcf-samples must be 2, 4, 8, or 16".to_owned()
                    })?;
                    if ![2, 4, 8, 16].contains(&samples) {
                        return Err(
                            "--benchmark-shadow-pcf-samples must be 2, 4, 8, or 16".to_owned()
                        );
                    }
                    shadow_pcf_samples = Some(samples);
                }
                "--benchmark-msaa-samples" => {
                    benchmark = true;
                    let value = args.next().ok_or_else(|| {
                        "--benchmark-msaa-samples requires 1, 2, 4, or 8".to_owned()
                    })?;
                    let samples = value
                        .parse::<u32>()
                        .map_err(|_| "--benchmark-msaa-samples must be 1, 2, 4, or 8".to_owned())?;
                    if ![1, 2, 4, 8].contains(&samples) {
                        return Err("--benchmark-msaa-samples must be 1, 2, 4, or 8".to_owned());
                    }
                    msaa_samples = Some(samples);
                }
                "--benchmark-fullscreen" => {
                    benchmark = true;
                    fullscreen = true;
                }
                other if !other.starts_with('-') && benchmark && scene_path.is_none() => {
                    scene_path = Some(PathBuf::from(other));
                }
                other if other.starts_with("--") => {
                    return Err(format!("Unknown benchmark option: {other}"));
                }
                _ => {}
            }
        }

        if !benchmark {
            return Ok(None);
        }
        if object_count.is_some() && scene_path.is_some() {
            return Err("--benchmark-objects cannot be combined with --benchmark-scene".to_owned());
        }
        let scene_path = scene_path.unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("assets")
                .join("scenes")
                .join("benchmark.bse-scene")
        });
        Ok(Some(Self {
            scene_path,
            object_count,
            runs,
            width,
            height,
            render_scale,
            shadows_enabled,
            shadow_pcf_samples,
            msaa_samples,
            fullscreen,
        }))
    }
}

pub(super) fn build_object_benchmark_world(object_count: usize) -> World {
    let mut world = World::new();
    let columns = 100;
    let spacing = 0.75;
    for index in 0..object_count {
        let column = index % columns;
        let row = index / columns;
        let position = Vec3::new(
            column as f32 * spacing - (columns as f32 - 1.0) * spacing * 0.5,
            0.0,
            -(row as f32 * spacing + 3.0),
        );
        world.add_object(RenderObject::new(
            Transform::new(position, Quat::IDENTITY, Vec3::splat(0.25)),
            MESH_CUBE,
            MATERIAL_DEFAULT,
        ));
    }
    world
}
