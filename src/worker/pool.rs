//! ASGI worker pool and process-wide pool registry.
use crate::worker::{AsgiResponse, AsgiWorker};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};

/// Worker pool type alias
type WorkerPool = OnceLock<Mutex<HashMap<(String, String), Arc<AsgiWorkerPool>>>>;

static WORKER_POOLS: WorkerPool = OnceLock::new();

fn registry() -> &'static Mutex<HashMap<(String, String), Arc<AsgiWorkerPool>>> {
    WORKER_POOLS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// A set of already-running Python ASGI workers for a single application.
pub(crate) struct AsgiWorkerPool {
    workers: Vec<AsgiWorker>,
    next_worker: AtomicUsize,
}

impl AsgiWorkerPool {
    /// Start a pool with one worker per available CPU (or one if detection fails).
    pub(crate) fn new(directory: &str, target: &str) -> Result<Self, String> {
        let size = std::thread::available_parallelism()
            .map(usize::from)
            .unwrap_or(1)
            .max(1);
        let mut workers = Vec::with_capacity(size);
        for _ in 0..size {
            workers.push(AsgiWorker::new(directory.to_owned(), target.to_owned())?);
        }
        Ok(Self { workers, next_worker: AtomicUsize::new(0) })
    }

    /// Dispatch to one of the pool's already-running workers.
    pub(crate) fn call(&self, request: crate::worker::AsgiRequest) -> Result<AsgiResponse, String> {
        let index = self
            .next_worker
            .fetch_add(1, Ordering::Relaxed)
            % self.workers.len();
        self.workers[index].call(request)
    }
}

/// Get an existing pool for an application or initialize and register one.
pub(crate) fn get_or_start(directory: &str, target: &str) -> Result<Arc<AsgiWorkerPool>, String> {
    let key = (directory.to_owned(), target.to_owned());
    let pools = registry();
    if let Some(pool) = pools
        .lock()
        .map_err(|_| "ASGI worker pool registry lock was poisoned".to_owned())?
        .get(&key)
        .cloned()
    {
        return Ok(pool);
    }

    // Start outside the registry lock: importing Python modules can take time.
    let pool = Arc::new(AsgiWorkerPool::new(directory, target)?);
    let mut pools = pools
        .lock()
        .map_err(|_| "ASGI worker pool registry lock was poisoned".to_owned())?;
    Ok(pools
        .entry(key)
        .or_insert_with(|| pool.clone())
        .clone())
}
