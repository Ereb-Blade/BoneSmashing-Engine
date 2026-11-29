use std::sync::mpsc;
use std::thread;

use crate::renderer::state::ParsedAsset;
use crate::scene::{LoadedScene, load_scene};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IoJobKind {
    AssetImport,
    SceneLoad,
}

pub enum IoJobResult {
    AssetImport {
        path: std::path::PathBuf,
        result: Result<ParsedAsset, String>,
    },
    SceneLoad {
        path: std::path::PathBuf,
        result: Result<LoadedScene, String>,
    },
}

pub enum IoJobPoll {
    Pending,
    Completed(Box<IoJobResult>),
    Failed { kind: IoJobKind, error: String },
}

struct ActiveJob {
    kind: IoJobKind,
    receiver: mpsc::Receiver<IoJobResult>,
}

#[derive(Default)]
pub struct IoJobQueue {
    active: Option<ActiveJob>,
}

impl IoJobQueue {
    pub(crate) fn start_asset_import(&mut self, path: std::path::PathBuf) -> std::io::Result<()> {
        if self.active.is_some() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "another I/O job is already running",
            ));
        }
        let (sender, receiver) = mpsc::channel();
        let worker_path = path.clone();
        thread::Builder::new()
            .name("model-import".to_owned())
            .spawn(move || {
                let result = crate::renderer::state::parse_asset(&worker_path);
                let _ = sender.send(IoJobResult::AssetImport {
                    path: worker_path,
                    result,
                });
            })?;
        self.active = Some(ActiveJob {
            kind: IoJobKind::AssetImport,
            receiver,
        });
        Ok(())
    }

    pub(crate) fn start_scene_load(&mut self, path: std::path::PathBuf) -> std::io::Result<()> {
        if self.active.is_some() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "another I/O job is already running",
            ));
        }
        let (sender, receiver) = mpsc::channel();
        let worker_path = path.clone();
        thread::Builder::new()
            .name("scene-load".to_owned())
            .spawn(move || {
                let _ = sender.send(IoJobResult::SceneLoad {
                    path: worker_path.clone(),
                    result: load_scene(&worker_path),
                });
            })?;
        self.active = Some(ActiveJob {
            kind: IoJobKind::SceneLoad,
            receiver,
        });
        Ok(())
    }

    pub(crate) fn cancel(&mut self) {
        self.active = None;
    }

    pub(crate) fn is_busy(&self) -> bool {
        self.active.is_some()
    }

    pub(crate) fn is_busy_kind(&self, kind: IoJobKind) -> bool {
        self.active
            .as_ref()
            .is_some_and(|active| active.kind == kind)
    }

    pub(crate) fn poll(&mut self) -> IoJobPoll {
        let result = match self.active.as_ref() {
            Some(active) => match active.receiver.try_recv() {
                Ok(result) => Some(IoJobPoll::Completed(Box::new(result))),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => Some(IoJobPoll::Failed {
                    kind: active.kind,
                    error: "I/O worker failed unexpectedly".to_owned(),
                }),
            },
            None => None,
        };
        match result {
            Some(IoJobPoll::Completed(result)) => {
                self.active = None;
                IoJobPoll::Completed(result)
            }
            Some(IoJobPoll::Failed { kind, error }) => {
                self.active = None;
                IoJobPoll::Failed { kind, error }
            }
            Some(IoJobPoll::Pending) => IoJobPoll::Pending,
            None => IoJobPoll::Pending,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_queue_tracks_asset_and_scene_kinds_without_overlap() {
        let mut jobs = IoJobQueue::default();
        assert!(!jobs.is_busy());
        assert!(
            jobs.start_asset_import(std::env::temp_dir().join("missing-model.glb"))
                .is_ok()
        );
        assert!(jobs.is_busy_kind(IoJobKind::AssetImport));
        assert!(
            jobs.start_scene_load(std::env::temp_dir().join("missing-scene.json"))
                .is_err()
        );
        jobs.cancel();
        assert!(!jobs.is_busy());
    }

    #[test]
    fn canceled_job_cannot_report_completion() {
        let mut jobs = IoJobQueue::default();
        jobs.start_asset_import(std::env::temp_dir().join("missing-model.glb"))
            .unwrap();
        jobs.cancel();
        assert!(matches!(jobs.poll(), IoJobPoll::Pending));
    }
}
