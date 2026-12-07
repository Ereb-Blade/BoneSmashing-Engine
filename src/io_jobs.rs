use std::sync::mpsc;
use std::thread;

use crate::asset::{ParsedAsset, parse_asset};
use crate::scene::{LoadedScene, load_scene};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IoJobKind {
    AssetImport,
    SceneLoad,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct IoJobId(u64);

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
    Completed {
        id: IoJobId,
        result: Box<IoJobResult>,
    },
    Failed {
        id: IoJobId,
        kind: IoJobKind,
        error: String,
    },
}

struct ActiveJob {
    id: IoJobId,
    kind: IoJobKind,
    receiver: mpsc::Receiver<IoJobResult>,
}

pub struct IoJobQueue {
    active: Vec<ActiveJob>,
    next_id: u64,
}

impl Default for IoJobQueue {
    fn default() -> Self {
        Self {
            active: Vec::new(),
            next_id: 1,
        }
    }
}

impl IoJobQueue {
    pub(crate) fn start_asset_import(
        &mut self,
        path: std::path::PathBuf,
    ) -> std::io::Result<IoJobId> {
        let (sender, receiver) = mpsc::channel();
        let worker_path = path.clone();
        thread::Builder::new()
            .name("model-import".to_owned())
            .spawn(move || {
                let result = parse_asset(&worker_path);
                let _ = sender.send(IoJobResult::AssetImport {
                    path: worker_path,
                    result,
                });
            })?;
        let id = self.allocate_id();
        self.active.push(ActiveJob {
            id,
            kind: IoJobKind::AssetImport,
            receiver,
        });
        Ok(id)
    }

    pub(crate) fn start_scene_load(
        &mut self,
        path: std::path::PathBuf,
    ) -> std::io::Result<IoJobId> {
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
        let id = self.allocate_id();
        self.active.push(ActiveJob {
            id,
            kind: IoJobKind::SceneLoad,
            receiver,
        });
        Ok(id)
    }

    fn allocate_id(&mut self) -> IoJobId {
        let id = IoJobId(self.next_id);
        self.next_id = self.next_id.wrapping_add(1).max(1);
        id
    }

    pub(crate) fn cancel(&mut self) {
        self.active.clear();
    }

    pub(crate) fn cancel_job(&mut self, id: IoJobId) {
        if let Some(index) = self.active.iter().position(|active| active.id == id) {
            self.active.remove(index);
        }
    }

    pub(crate) fn is_busy(&self) -> bool {
        !self.active.is_empty()
    }

    pub(crate) fn is_busy_kind(&self, kind: IoJobKind) -> bool {
        self.active.iter().any(|active| active.kind == kind)
    }

    pub(crate) fn poll(&mut self) -> IoJobPoll {
        for index in 0..self.active.len() {
            let active = &self.active[index];
            match active.receiver.try_recv() {
                Ok(result) => {
                    let id = active.id;
                    self.active.remove(index);
                    return IoJobPoll::Completed {
                        id,
                        result: Box::new(result),
                    };
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    let active = self.active.remove(index);
                    return IoJobPoll::Failed {
                        id: active.id,
                        kind: active.kind,
                        error: "I/O worker failed unexpectedly".to_owned(),
                    };
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        IoJobPoll::Pending
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_queue_tracks_asset_and_scene_kinds_concurrently() {
        let mut jobs = IoJobQueue::default();
        assert!(!jobs.is_busy());
        let asset_id = jobs
            .start_asset_import(std::env::temp_dir().join("missing-model.glb"))
            .unwrap();
        assert!(jobs.is_busy_kind(IoJobKind::AssetImport));
        let scene_id = jobs
            .start_scene_load(std::env::temp_dir().join("missing-scene.json"))
            .unwrap();
        assert!(jobs.is_busy_kind(IoJobKind::SceneLoad));
        assert_ne!(asset_id, scene_id);
        jobs.cancel_job(asset_id);
        assert!(jobs.is_busy_kind(IoJobKind::SceneLoad));
        assert!(!jobs.is_busy_kind(IoJobKind::AssetImport));
        jobs.cancel_job(scene_id);
        assert!(!jobs.is_busy());
    }

    #[test]
    fn canceled_job_cannot_report_completion() {
        let mut jobs = IoJobQueue::default();
        let id = jobs
            .start_asset_import(std::env::temp_dir().join("missing-model.glb"))
            .unwrap();
        jobs.cancel_job(id);
        assert!(matches!(jobs.poll(), IoJobPoll::Pending));
    }
}
