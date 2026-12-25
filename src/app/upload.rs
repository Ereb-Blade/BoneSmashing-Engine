use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::asset::LoadedAsset;
use crate::asset::gltf::LoadedGltfModel;
use crate::asset::prepared::CpuPreparedAsset;
use crate::editor::DebugUi;
use crate::engine::Engine;
use crate::io_jobs::CpuPreparedScene;
use crate::render_settings::RendererSettings;
use crate::renderer::state::{Renderer, StagedGpuBatch};
use crate::scene::{SceneFile, World};

use super::runtime::{build_restored_world, finalize_restored_scene, prepare_loaded_scene};

/// In-flight background scene and asset loads that have not been published yet.
#[derive(Default)]
pub(super) struct PendingUploads {
    startup_scene_load: Option<PendingStartupSceneLoad>,
    gpu_asset_upload: Option<PendingGpuAssetUpload>,
    gpu_scene_upload: Option<PendingGpuSceneUpload>,
}

struct PendingGpuAssetUpload {
    receiver: mpsc::Receiver<Result<(LoadedAsset, StagedGpuBatch), String>>,
    path: PathBuf,
    cpu_prepare_time: Duration,
}

struct StagedSceneWorld {
    world: World,
    file: SceneFile,
    animation_models: std::collections::HashMap<PathBuf, LoadedGltfModel>,
    batches: Vec<StagedGpuBatch>,
}

struct PendingGpuSceneUpload {
    receiver: mpsc::Receiver<Result<StagedSceneWorld, String>>,
    path: PathBuf,
    cpu_prepare_time: Duration,
}

struct PendingStartupSceneLoad {
    receiver: mpsc::Receiver<Result<(CpuPreparedScene, Duration), String>>,
    path: PathBuf,
}

fn recv_if_ready<T>(
    receiver: &mpsc::Receiver<Result<T, String>>,
    disconnected_message: &str,
) -> Option<Result<T, String>> {
    match receiver.try_recv() {
        Ok(result) => Some(result),
        Err(mpsc::TryRecvError::Empty) => None,
        Err(mpsc::TryRecvError::Disconnected) => Some(Err(disconnected_message.to_owned())),
    }
}

impl PendingUploads {
    pub(super) fn is_in_flight(&self) -> bool {
        self.startup_scene_load.is_some()
            || self.gpu_asset_upload.is_some()
            || self.gpu_scene_upload.is_some()
    }

    pub(super) fn begin_startup_scene_load(&mut self, path: PathBuf) -> Result<(), String> {
        let worker_path = path.clone();
        let (sender, receiver) = mpsc::channel();
        std::thread::Builder::new()
            .name("startup-scene-load".to_owned())
            .spawn(move || {
                let started = Instant::now();
                let result = crate::scene::load_scene(&worker_path).and_then(prepare_loaded_scene);
                if result.is_ok() {
                    eprintln!(
                        "Startup scene prepared in {:.0} ms: {}",
                        started.elapsed().as_secs_f64() * 1000.0,
                        worker_path.display()
                    );
                }
                let _ = sender.send(result.map(|scene| (scene, started.elapsed())));
            })
            .map_err(|error| format!("Could not start startup scene loading: {error}"))?;
        self.startup_scene_load = Some(PendingStartupSceneLoad { receiver, path });
        Ok(())
    }

    fn begin_gpu_scene_upload(
        &mut self,
        renderer: &Renderer,
        loaded: CpuPreparedScene,
        path: PathBuf,
        cpu_prepare_time: Duration,
    ) -> Result<(), String> {
        let CpuPreparedScene { file, assets } = loaded;
        let mut stager = renderer.gpu_asset_stager();
        let (sender, receiver) = mpsc::channel();
        std::thread::Builder::new()
            .name("scene-gpu-upload".to_owned())
            .spawn(move || {
                let mut uploaded = std::collections::BTreeMap::new();
                let mut batches = Vec::with_capacity(assets.len());
                for (asset_path, prepared) in assets {
                    match stager.stage(prepared, &asset_path) {
                        Ok((loaded, batch)) => {
                            uploaded.insert(asset_path, loaded);
                            batches.push(batch);
                        }
                        Err(error) => {
                            let _ = sender.send(Err(format!("{}: {error}", asset_path.display())));
                            return;
                        }
                    }
                }
                let result =
                    build_restored_world(file, uploaded).map(|(world, file, animation_models)| {
                        StagedSceneWorld {
                            world,
                            file,
                            animation_models,
                            batches,
                        }
                    });
                let _ = sender.send(result);
            })
            .map_err(|error| format!("Could not start GPU scene upload: {error}"))?;
        self.gpu_scene_upload = Some(PendingGpuSceneUpload {
            receiver,
            path,
            cpu_prepare_time,
        });
        Ok(())
    }

    pub(super) fn handle_scene_request(
        &mut self,
        renderer: &Renderer,
        debug_ui: &mut DebugUi,
        path: PathBuf,
        loaded: Result<CpuPreparedScene, String>,
        cpu_prepare_time: Duration,
    ) {
        match loaded {
            Ok(prepared_scene) => {
                match self.begin_gpu_scene_upload(renderer, prepared_scene, path, cpu_prepare_time)
                {
                    Ok(()) => debug_ui
                        .set_scene_status(Ok("Uploading scene to GPU in background...".to_owned())),
                    Err(error) => debug_ui.set_scene_status(Err(format!(
                        "Could not start GPU scene upload: {error}"
                    ))),
                }
            }
            Err(error) => debug_ui.set_scene_status(Err(error)),
        }
    }

    pub(super) fn handle_asset_request(
        &mut self,
        renderer: &Renderer,
        debug_ui: &mut DebugUi,
        path: PathBuf,
        loaded: Result<CpuPreparedAsset, String>,
        cpu_prepare_time: Duration,
    ) {
        match loaded {
            Ok(prepared) => {
                let spawn_result = (|| {
                    let mut stager = renderer.gpu_asset_stager();
                    let (sender, receiver) = mpsc::channel();
                    let worker_path = path.clone();
                    std::thread::Builder::new()
                        .name("asset-gpu-upload".to_owned())
                        .spawn(move || {
                            let result = stager.stage(prepared, &worker_path);
                            let _ = sender.send(result);
                        })
                        .map_err(|error| error.to_string())?;
                    Ok::<_, String>(PendingGpuAssetUpload {
                        receiver,
                        path,
                        cpu_prepare_time,
                    })
                })();
                match spawn_result {
                    Ok(pending) => {
                        self.gpu_asset_upload = Some(pending);
                        debug_ui.set_asset_status(Ok(
                            "Uploading model to GPU in background...".to_owned()
                        ));
                    }
                    Err(error) => debug_ui.set_asset_status(Err(format!(
                        "Could not start GPU asset upload: {error}"
                    ))),
                }
            }
            Err(error) => debug_ui.set_asset_status(Err(error)),
        }
    }

    /// Polls all background uploads and publishes completed results on the UI thread.
    pub(super) fn poll(
        &mut self,
        renderer: &mut Renderer,
        engine: &mut Engine,
        debug_ui: &mut DebugUi,
    ) -> bool {
        self.poll_startup_scene_load(renderer, debug_ui);
        self.poll_gpu_asset_upload(renderer, engine, debug_ui);
        self.poll_gpu_scene_upload(renderer, engine, debug_ui)
    }

    fn poll_startup_scene_load(&mut self, renderer: &Renderer, debug_ui: &mut DebugUi) {
        let Some(pending) = self.startup_scene_load.as_ref() else {
            return;
        };
        let Some(result) = recv_if_ready(
            &pending.receiver,
            "Startup scene loader stopped unexpectedly",
        ) else {
            return;
        };
        let pending = self
            .startup_scene_load
            .take()
            .expect("pending startup scene load exists");
        match result {
            Ok((prepared_scene, cpu_prepare_time)) => {
                match self.begin_gpu_scene_upload(
                    renderer,
                    prepared_scene,
                    pending.path,
                    cpu_prepare_time,
                ) {
                    Ok(()) => debug_ui.set_scene_status(Ok(
                        "Uploading startup scene to GPU in background...".to_owned(),
                    )),
                    Err(error) => debug_ui.set_scene_status(Err(error)),
                }
            }
            Err(error) => {
                eprintln!(
                    "Could not load startup scene {}: {error}",
                    pending.path.display()
                );
                debug_ui.set_scene_status(Err(error));
            }
        }
    }

    fn poll_gpu_asset_upload(
        &mut self,
        renderer: &mut Renderer,
        engine: &mut Engine,
        debug_ui: &mut DebugUi,
    ) {
        let Some(pending) = self.gpu_asset_upload.as_ref() else {
            return;
        };
        let Some(result) =
            recv_if_ready(&pending.receiver, "GPU upload worker stopped unexpectedly")
        else {
            return;
        };
        let pending = self
            .gpu_asset_upload
            .take()
            .expect("pending GPU upload exists");
        match result {
            Ok((loaded, batch)) => match renderer.commit_staged_gpu_batch(batch) {
                Ok(()) => {
                    let snapshot = engine.world().clone();
                    match engine.import_loaded_asset(&pending.path, loaded) {
                        Ok((status, _)) => {
                            debug_ui.record_undo_snapshot(snapshot, renderer.state_snapshot());
                            debug_ui.mark_scene_dirty();
                            debug_ui.set_asset_status(Ok(format!(
                                "{status} (prepared in {:.0} ms)",
                                pending.cpu_prepare_time.as_secs_f64() * 1000.0
                            )));
                        }
                        Err(error) => debug_ui.set_asset_status(Err(error)),
                    }
                }
                Err(error) => debug_ui.set_asset_status(Err(error)),
            },
            Err(error) => debug_ui.set_asset_status(Err(error)),
        }
    }

    fn poll_gpu_scene_upload(
        &mut self,
        renderer: &mut Renderer,
        engine: &mut Engine,
        debug_ui: &mut DebugUi,
    ) -> bool {
        let Some(pending) = self.gpu_scene_upload.as_ref() else {
            return false;
        };
        let Some(result) = recv_if_ready(
            &pending.receiver,
            "GPU scene upload worker stopped unexpectedly",
        ) else {
            return false;
        };
        let pending = self
            .gpu_scene_upload
            .take()
            .expect("pending GPU scene upload exists");
        match result {
            Ok(staged_scene) => {
                let staged_apply_started = Instant::now();
                let StagedSceneWorld {
                    mut world,
                    file,
                    animation_models,
                    batches,
                } = staged_scene;
                let original_mesh_count = renderer.meshes.len();
                let original_material_count = renderer.materials.len();
                let mut commit_error = None;
                for batch in batches {
                    if let Err(error) = renderer.commit_staged_gpu_batch(batch) {
                        commit_error = Some(error);
                        break;
                    }
                }
                let outcome = match commit_error {
                    Some(error) => Err(error),
                    None => finalize_restored_scene(renderer, &mut world, &file)
                        .map(|()| (world, file, animation_models)),
                };
                if outcome.is_err() {
                    renderer.discard_assets_after(original_mesh_count, original_material_count);
                }
                match outcome {
                    Ok((world, file, animation_models)) => {
                        engine.apply_loaded_scene(world, &file, animation_models);
                        eprintln!(
                            "Scene loaded from background GPU upload: {} (UI publish {:.1} ms)",
                            pending.path.display(),
                            staged_apply_started.elapsed().as_secs_f64() * 1000.0
                        );
                        let mut status = format!(
                            "Scene loaded (prepared in {:.0} ms)",
                            pending.cpu_prepare_time.as_secs_f64() * 1000.0
                        );
                        if let Some(settings) = file.renderer_settings {
                            let mut settings: RendererSettings = settings.into();
                            if !renderer
                                .supported_msaa_samples()
                                .contains(&settings.msaa_samples)
                            {
                                let requested = settings.msaa_samples;
                                settings.msaa_samples = renderer
                                    .supported_msaa_samples()
                                    .iter()
                                    .copied()
                                    .filter(|&samples| samples < requested)
                                    .max()
                                    .or_else(|| renderer.supported_msaa_samples().first().copied())
                                    .unwrap_or(1);
                                status = format!(
                                    "Scene loaded; MSAA {requested}x unavailable, using {}x",
                                    settings.msaa_samples
                                );
                            }
                            renderer.set_settings(settings);
                        }
                        debug_ui.scene_loaded(pending.path, file.environment.clone());
                        debug_ui.set_scene_status(Ok(status));
                        true
                    }
                    Err(error) => {
                        debug_ui.set_scene_status(Err(error));
                        false
                    }
                }
            }
            Err(error) => {
                debug_ui.set_scene_status(Err(error));
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_scene_prepare_loads_on_a_worker() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets")
            .join("scenes")
            .join("benchmark.bse-scene");
        let mut uploads = PendingUploads::default();
        uploads.begin_startup_scene_load(path).unwrap();
        let pending = uploads
            .startup_scene_load
            .as_ref()
            .expect("startup scene worker was started");
        let (prepared, elapsed) = pending
            .receiver
            .recv_timeout(Duration::from_secs(30))
            .expect("startup scene worker timed out")
            .unwrap();

        assert!(!prepared.file.objects.is_empty());
        assert!(elapsed <= Duration::from_secs(30));
    }
}
