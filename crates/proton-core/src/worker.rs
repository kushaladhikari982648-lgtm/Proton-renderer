//! Bounded single-worker CPU chunk meshing; no GL calls are made here.
use crate::world::{MeshBuild, MeshSnapshot};
use std::sync::{atomic::{AtomicBool, Ordering}, mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError}, Arc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// A bounded worker. Snapshot creation happens on the caller's thread and copies
/// up to seven chunks; completed meshes must be checked against world revision.
/// The job and result queues each hold at most `capacity` entries, plus one
/// in-flight build. Dropping the worker cancels queued work and joins its thread;
/// drop may block until an in-progress CPU mesh finishes.
pub struct MeshWorker {
    jobs: Option<SyncSender<MeshSnapshot>>,
    results: Option<Receiver<MeshBuild>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}
/// On backpressure or disconnection, ownership of the snapshot is returned.
pub enum SubmitError { Full(MeshSnapshot), Disconnected(MeshSnapshot) }
impl MeshWorker {
    pub fn new(capacity: usize) -> std::io::Result<Self> {
        if capacity == 0 { return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "worker capacity must be nonzero")); }
        let (job_tx, job_rx) = mpsc::sync_channel::<MeshSnapshot>(capacity);
        let (result_tx, result_rx) = mpsc::sync_channel::<MeshBuild>(capacity);
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);
        let thread = thread::Builder::new().name("proton-mesh".into()).spawn(move || {
            while let Ok(snapshot) = job_rx.recv() {
                if worker_stop.load(Ordering::Acquire) { break; }
                let result = snapshot.build();
                if worker_stop.load(Ordering::Acquire) || result_tx.send(result).is_err() { break; }
            }
        })?;
        Ok(Self { jobs: Some(job_tx), results: Some(result_rx), stop, thread: Some(thread) })
    }
    /// Never blocks. Full queues return the snapshot for later retry.
    pub fn try_submit(&self, snapshot: MeshSnapshot) -> Result<(), SubmitError> {
        let Some(jobs) = &self.jobs else { return Err(SubmitError::Disconnected(snapshot)); };
        match jobs.try_send(snapshot) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(snapshot)) => Err(SubmitError::Full(snapshot)),
            Err(TrySendError::Disconnected(snapshot)) => Err(SubmitError::Disconnected(snapshot)),
        }
    }
    /// Wait up to `timeout` for a result. Do not call from a latency-sensitive
    /// render loop; prefer `try_receive` there. Results may be stale.
    pub fn receive_timeout(&self, timeout: Duration) -> Result<MeshBuild, mpsc::RecvTimeoutError> {
        match &self.results {
            Some(results) => results.recv_timeout(timeout),
            None => Err(mpsc::RecvTimeoutError::Disconnected),
        }
    }
    /// Never blocks. A result may be stale; verify it against the live world.
    pub fn try_receive(&self) -> Result<Option<MeshBuild>, TryRecvError> {
        let Some(results) = &self.results else { return Err(TryRecvError::Disconnected) };
        match results.try_recv() {
            Ok(result) => Ok(Some(result)),
            Err(TryRecvError::Empty) => Ok(None),
            Err(error) => Err(error),
        }
    }
}
impl Drop for MeshWorker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // Dropping both ends releases a worker waiting for a job or a result slot.
        self.jobs.take();
        self.results.take();
        if let Some(thread) = self.thread.take() { let _ = thread.join(); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{mesh::Chunk, world::{ChunkPos, ChunkWorld}};
    #[test]
    fn worker_builds_and_preserves_revision() {
        assert!(MeshWorker::new(0).is_err());
        let mut world = ChunkWorld::new();
        let pos = ChunkPos { x: 0, y: 0, z: 0 };
        let mut chunk = Chunk::new(); chunk.set(0,0,0,1); world.insert(pos, chunk);
        let worker = MeshWorker::new(1).unwrap();
        assert!(worker.try_submit(world.snapshot(pos).unwrap()).is_ok());
        let result = worker.receive_timeout(Duration::from_secs(5)).unwrap();
        assert!(result.is_current(&world));
        assert_eq!(result.mesh.indices.len(), 36);
        world.set_block(pos, 0,0,0,0).unwrap();
        assert!(!result.is_current(&world));
    }
    #[test]
    fn bounded_backpressure_and_drop() {
        let mut world = ChunkWorld::new(); let pos = ChunkPos { x:0, y:0, z:0 };
        world.insert(pos, Chunk::new());
        let worker = MeshWorker::new(1).unwrap();
        let mut full = false;
        // Without consuming results, at most one result, one in-flight build and
        // one queued job can exist. Further nonblocking submissions must fail.
        for _ in 0..8 {
            match worker.try_submit(world.snapshot(pos).unwrap()) {
                Ok(()) => {},
                Err(SubmitError::Full(_)) => { full = true; break; },
                Err(SubmitError::Disconnected(_)) => panic!("worker disconnected"),
            }
        }
        assert!(full);
        // Drop closes both channels before joining, even if the result queue is full.
        drop(worker);
    }
}
