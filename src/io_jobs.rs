use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;

use crate::asset::{ParsedAsset, parse_asset_cancellable};
use crate::scene::LoadedScene;
use crate::scene::io::load_scene_cancellable;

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
    Cancelled {
        id: IoJobId,
        kind: IoJobKind,
    },
}

struct ActiveJob {
    id: IoJobId,
    kind: IoJobKind,
    receiver: mpsc::Receiver<IoJobResult>,
    cancellation: Arc<AtomicBool>,
}

pub struct IoJobQueue {
    active: Vec<ActiveJob>,
    cancelled: Vec<(IoJobId, IoJobKind)>,
    next_id: u64,
}

impl Default for IoJobQueue {
    fn default() -> Self {
        Self {
            active: Vec::new(),
            cancelled: Vec::new(),
            next_id: 1,
        }
    }
}

impl IoJobQueue {
    pub(crate) fn start_asset_import(
        &mut self,
        path: std::path::PathBuf,
    ) -> std::io::Result<IoJobId> {
        self.start_job(
            path,
            IoJobKind::AssetImport,
            "model-import",
            |worker_path, cancellation| {
                let result = parse_asset_cancellable(&worker_path, Some(&cancellation));
                IoJobResult::AssetImport {
                    path: worker_path,
                    result,
                }
            },
        )
    }

    pub(crate) fn start_scene_load(
        &mut self,
        path: std::path::PathBuf,
    ) -> std::io::Result<IoJobId> {
        self.start_job(
            path,
            IoJobKind::SceneLoad,
            "scene-load",
            |worker_path, cancellation| IoJobResult::SceneLoad {
                result: load_scene_cancellable(&worker_path, Some(&cancellation)),
                path: worker_path,
            },
        )
    }

    fn start_job(
        &mut self,
        path: std::path::PathBuf,
        kind: IoJobKind,
        thread_name: &str,
        operation: impl FnOnce(std::path::PathBuf, Arc<AtomicBool>) -> IoJobResult + Send + 'static,
    ) -> std::io::Result<IoJobId> {
        let (sender, receiver) = mpsc::channel();
        let cancellation = Arc::new(AtomicBool::new(false));
        let worker_cancellation = Arc::clone(&cancellation);
        thread::Builder::new()
            .name(thread_name.to_owned())
            .spawn(move || {
                let result = operation(path, worker_cancellation);
                let _ = sender.send(result);
            })?;
        let id = self.allocate_id();
        self.active.push(ActiveJob {
            id,
            kind,
            receiver,
            cancellation,
        });
        Ok(id)
    }

    fn allocate_id(&mut self) -> IoJobId {
        let id = IoJobId(self.next_id);
        self.next_id = self.next_id.wrapping_add(1).max(1);
        id
    }

    pub(crate) fn cancel(&mut self) {
        for active in self.active.drain(..) {
            active.cancellation.store(true, Ordering::Release);
            self.cancelled.push((active.id, active.kind));
        }
    }

    pub(crate) fn cancel_job(&mut self, id: IoJobId) {
        if let Some(index) = self.active.iter().position(|active| active.id == id) {
            let active = self.active.remove(index);
            active.cancellation.store(true, Ordering::Release);
            self.cancelled.push((active.id, active.kind));
        }
    }

    pub(crate) fn is_busy(&self) -> bool {
        !self.active.is_empty()
    }

    pub(crate) fn is_busy_kind(&self, kind: IoJobKind) -> bool {
        self.active.iter().any(|active| active.kind == kind)
    }

    pub(crate) fn poll(&mut self) -> IoJobPoll {
        if let Some((id, kind)) = self.cancelled.pop() {
            return IoJobPoll::Cancelled { id, kind };
        }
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
    use std::time::{Duration, Instant};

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
        assert!(matches!(
            jobs.poll(),
            IoJobPoll::Cancelled {
                id,
                kind: IoJobKind::AssetImport
            } if id == asset_id
        ));
        assert!(jobs.is_busy_kind(IoJobKind::SceneLoad));
        assert!(!jobs.is_busy_kind(IoJobKind::AssetImport));
        jobs.cancel_job(scene_id);
        assert!(matches!(
            jobs.poll(),
            IoJobPoll::Cancelled {
                id,
                kind: IoJobKind::SceneLoad
            } if id == scene_id
        ));
        assert!(!jobs.is_busy());
    }

    #[test]
    fn canceled_job_cannot_report_completion() {
        let mut jobs = IoJobQueue::default();
        let id = jobs
            .start_asset_import(std::env::temp_dir().join("missing-model.glb"))
            .unwrap();
        jobs.cancel_job(id);
        assert!(matches!(
            jobs.poll(),
            IoJobPoll::Cancelled {
                id: cancelled_id,
                kind: IoJobKind::AssetImport
            } if cancelled_id == id
        ));
    }

    #[test]
    fn cancelling_running_worker_sets_token_and_worker_exits() {
        let mut jobs = IoJobQueue::default();
        let (started_sender, started_receiver) = mpsc::channel();
        let (stopped_sender, stopped_receiver) = mpsc::channel();
        let id = jobs
            .start_job(
                std::env::temp_dir().join("cooperative-cancel-test.obj"),
                IoJobKind::AssetImport,
                "test-cancellable-import",
                move |path, cancellation| {
                    started_sender.send(()).unwrap();
                    let deadline = Instant::now() + Duration::from_secs(2);
                    while !cancellation.load(Ordering::Acquire) && Instant::now() < deadline {
                        thread::yield_now();
                    }
                    let observed_cancellation = cancellation.load(Ordering::Acquire);
                    stopped_sender.send(observed_cancellation).unwrap();
                    IoJobResult::AssetImport {
                        path,
                        result: Err("test worker stopped".to_owned()),
                    }
                },
            )
            .unwrap();

        started_receiver
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        jobs.cancel_job(id);
        assert!(matches!(
            jobs.poll(),
            IoJobPoll::Cancelled {
                id: cancelled_id,
                kind: IoJobKind::AssetImport
            } if cancelled_id == id
        ));
        assert!(
            stopped_receiver
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
        );
        assert!(matches!(jobs.poll(), IoJobPoll::Pending));
    }

    #[test]
    fn completed_worker_cannot_be_cancelled_after_completion_is_polled() {
        let mut jobs = IoJobQueue::default();
        let path = std::env::temp_dir().join("completed-cancel-race.obj");
        let id = jobs
            .start_job(
                path.clone(),
                IoJobKind::AssetImport,
                "test-completed-import",
                move |path, _| IoJobResult::AssetImport {
                    path,
                    result: Err("test completion".to_owned()),
                },
            )
            .unwrap();

        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match jobs.poll() {
                IoJobPoll::Completed {
                    id: completed_id, ..
                } => {
                    assert_eq!(completed_id, id);
                    break;
                }
                IoJobPoll::Pending if Instant::now() < deadline => thread::yield_now(),
                IoJobPoll::Pending => panic!("worker did not complete before timeout"),
                IoJobPoll::Cancelled { .. } => panic!("worker was cancelled unexpectedly"),
                IoJobPoll::Failed { error, .. } => panic!("worker failed: {error}"),
            }
        }

        jobs.cancel_job(id);
        assert!(matches!(jobs.poll(), IoJobPoll::Pending));
    }

    #[test]
    fn cancel_all_reports_each_job_as_cancelled() {
        let mut jobs = IoJobQueue::default();
        let asset_id = jobs
            .start_asset_import(std::env::temp_dir().join("missing-model.glb"))
            .unwrap();
        let scene_id = jobs
            .start_scene_load(std::env::temp_dir().join("missing-scene.json"))
            .unwrap();

        jobs.cancel();

        let mut cancelled = Vec::new();
        while let IoJobPoll::Cancelled { id, kind } = jobs.poll() {
            cancelled.push((id, kind));
        }
        assert_eq!(cancelled.len(), 2);
        assert!(cancelled.contains(&(asset_id, IoJobKind::AssetImport)));
        assert!(cancelled.contains(&(scene_id, IoJobKind::SceneLoad)));
        assert!(!jobs.is_busy());
    }
}
