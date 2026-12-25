use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use crate::asset::prepared::CpuPreparedAsset;
use crate::asset::{check_cancelled, parse_asset_cancellable};
use crate::scene::io::load_scene_cancellable;

const IO_WORKER_COUNT: usize = 2;
const IO_WORKER_QUEUE_CAPACITY: usize = 8;
const MAX_ACTIVE_IO_JOBS: usize = IO_WORKER_COUNT + IO_WORKER_QUEUE_CAPACITY;

type WorkerTask = Box<dyn FnOnce() + Send + 'static>;

struct WorkerPool {
    sender: mpsc::SyncSender<WorkerTask>,
}

impl WorkerPool {
    fn new(worker_count: usize, queue_capacity: usize) -> std::io::Result<Self> {
        let (sender, receiver) = mpsc::sync_channel::<WorkerTask>(queue_capacity);
        let receiver = Arc::new(Mutex::new(receiver));
        for index in 0..worker_count {
            let receiver = Arc::clone(&receiver);
            thread::Builder::new()
                .name(format!("asset-cpu-worker-{index}"))
                .spawn(move || {
                    loop {
                        let task = match receiver.lock() {
                            Ok(receiver) => receiver.recv(),
                            Err(_) => return,
                        };
                        match task {
                            Ok(task) => task(),
                            Err(_) => return,
                        }
                    }
                })?;
        }
        Ok(Self { sender })
    }

    fn try_submit(&self, task: WorkerTask) -> std::io::Result<()> {
        self.sender.try_send(task).map_err(|error| match error {
            mpsc::TrySendError::Full(_) => {
                std::io::Error::new(std::io::ErrorKind::WouldBlock, "CPU worker queue is full")
            }
            mpsc::TrySendError::Disconnected(_) => std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "CPU worker pool stopped unexpectedly",
            ),
        })
    }
}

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
        result: Result<CpuPreparedAsset, String>,
    },
    SceneLoad {
        path: std::path::PathBuf,
        result: Result<CpuPreparedScene, String>,
    },
}

#[derive(Debug)]
pub struct CpuPreparedScene {
    pub(crate) file: crate::scene::SceneFile,
    pub(crate) assets: std::collections::BTreeMap<std::path::PathBuf, CpuPreparedAsset>,
}

pub enum IoJobPoll {
    Pending,
    Completed {
        id: IoJobId,
        result: Box<IoJobResult>,
        cpu_prepare_time: Duration,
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
    receiver: mpsc::Receiver<(IoJobResult, Duration)>,
    cancellation: Arc<AtomicBool>,
}

pub struct IoJobQueue {
    worker_pool: Option<WorkerPool>,
    active: Vec<ActiveJob>,
    cancelled: Vec<(IoJobId, IoJobKind)>,
    next_id: u64,
}

impl Default for IoJobQueue {
    fn default() -> Self {
        Self {
            worker_pool: None,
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
        self.start_job(path, IoJobKind::AssetImport, |worker_path, cancellation| {
            let result = parse_asset_cancellable(&worker_path, Some(&cancellation))
                .and_then(|parsed| CpuPreparedAsset::prepare(parsed, Some(&cancellation)));
            IoJobResult::AssetImport {
                path: worker_path,
                result,
            }
        })
    }

    pub(crate) fn start_scene_load(
        &mut self,
        path: std::path::PathBuf,
    ) -> std::io::Result<IoJobId> {
        self.start_job(path, IoJobKind::SceneLoad, |worker_path, cancellation| {
            let result =
                load_scene_cancellable(&worker_path, Some(&cancellation)).and_then(|loaded| {
                    let crate::scene::LoadedScene { file, assets } = loaded;
                    let mut prepared_assets = std::collections::BTreeMap::new();
                    for (path, parsed) in assets {
                        check_job_cancelled(&cancellation)?;
                        let prepared = CpuPreparedAsset::prepare(parsed, Some(&cancellation))?;
                        prepared_assets.insert(path, prepared);
                    }
                    Ok(CpuPreparedScene {
                        file,
                        assets: prepared_assets,
                    })
                });
            IoJobResult::SceneLoad {
                result,
                path: worker_path,
            }
        })
    }

    fn start_job(
        &mut self,
        path: std::path::PathBuf,
        kind: IoJobKind,
        operation: impl FnOnce(std::path::PathBuf, Arc<AtomicBool>) -> IoJobResult + Send + 'static,
    ) -> std::io::Result<IoJobId> {
        if self.active.len() >= MAX_ACTIVE_IO_JOBS {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "CPU asset job limit reached",
            ));
        }
        if self.worker_pool.is_none() {
            self.worker_pool = Some(WorkerPool::new(IO_WORKER_COUNT, IO_WORKER_QUEUE_CAPACITY)?);
        }
        let (sender, receiver) = mpsc::sync_channel(1);
        let cancellation = Arc::new(AtomicBool::new(false));
        let worker_cancellation = Arc::clone(&cancellation);
        let id = self.allocate_id();
        let task = Box::new(move || {
            let started = Instant::now();
            let result = operation(path, worker_cancellation);
            let _ = sender.send((result, started.elapsed()));
        });
        self.worker_pool
            .as_ref()
            .expect("worker pool was initialized")
            .try_submit(task)?;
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
                Ok((result, cpu_prepare_time)) => {
                    let id = active.id;
                    self.active.remove(index);
                    return IoJobPoll::Completed {
                        id,
                        result: Box::new(result),
                        cpu_prepare_time,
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

fn check_job_cancelled(cancellation: &AtomicBool) -> Result<(), String> {
    check_cancelled(Some(cancellation)).map_err(|error| error.to_string())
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
            .start_job(path.clone(), IoJobKind::AssetImport, move |path, _| {
                IoJobResult::AssetImport {
                    path,
                    result: Err("test completion".to_owned()),
                }
            })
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
