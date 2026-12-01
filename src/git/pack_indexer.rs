use std::fs;
use std::io::{self, BufRead, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use git2::{
    Error, ErrorClass, ErrorCode, OdbWritepack, OdbWritepackBackend, Repository, WritepackProgress,
};
use gix_utils::progress::{
    AtomicStep, Count, Id, MessageLevel, NestedProgress, Progress, Step, StepShared, Unit, UNKNOWN,
};

// Higher than libgit2's built-in loose (1) and pack (2) ODB backends so clone pack writes
// route through the parallel indexer while all object reads still fall through to libgit2.
const PARALLEL_WRITEPACK_PRIORITY: i32 = 10;

// Bounded in-flight chunk queue between libgit2 transport reads (typically 64 KiB sideband
// frames) and the streaming pack indexer worker: 32 frames (~2 MiB) smooths I/O jitter
// without letting memory grow unbounded on multi-gigabyte packs.
const STREAM_CHANNEL_CAPACITY: usize = 32;

/// Cap individual gix-pack delta-tree and decoded-object allocations at 512 MiB:
/// gix-pack allocates `num_objects / 2 * size_of::<Item>()` (~24–32 B/obj), so 512 MiB
/// accommodates ~10M-object packs and 512 MiB blobs while rejecting malformed multi-GiB headers.
const DEFAULT_PACK_ALLOC_LIMIT_BYTES: usize = 512 * 1024 * 1024;

/// Cap retained recycled chunk capacity so one large transport write does not pin
/// oversized heap memory in the chunk pool across the rest of the pack stream.
const MAX_RECYCLED_CHUNK_CAPACITY: usize = 256 * 1024;

// Polling cadence on the libgit2 thread while waiting for parallel delta resolution so
// progress callbacks and cancellation stay responsive without busy-spinning.
const COMMIT_POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Installs a writepack-only ODB backend on a freshly initialized clone repository so pack
/// streaming and delta resolution run in parallel across all logical CPU cores while keeping
/// 100% of libgit2 transport, authentication, TLS, and reference negotiation unchanged.
pub(crate) fn install_parallel_pack_indexer(repository: &Repository) -> Result<(), Error> {
    let pack_dir = repository.path().join("objects").join("pack");
    fs::create_dir_all(&pack_dir).map_err(|err| {
        Error::new(
            ErrorCode::GenericError,
            ErrorClass::Os,
            format!(
                "failed to prepare pack directory {}: {err}",
                pack_dir.display()
            ),
        )
    })?;
    let odb = repository.odb()?;
    odb.add_writepack_backend(
        ParallelPackWritepackBackend { pack_dir },
        PARALLEL_WRITEPACK_PRIORITY,
    )
}

struct ParallelPackWritepackBackend {
    pack_dir: PathBuf,
}

impl OdbWritepackBackend for ParallelPackWritepackBackend {
    fn open(&self) -> Result<Box<dyn OdbWritepack>, Error> {
        Ok(Box::new(ParallelPackWritepack::new(self.pack_dir.clone())))
    }
}

struct SharedPackCounters {
    total_objects: AtomicUsize,
    received_objects: StepShared,
    resolve_total: AtomicUsize,
    resolved_objects: StepShared,
}

impl SharedPackCounters {
    fn new() -> Self {
        Self {
            total_objects: AtomicUsize::new(0),
            received_objects: Arc::new(AtomicStep::new(0)),
            resolve_total: AtomicUsize::new(0),
            resolved_objects: Arc::new(AtomicStep::new(0)),
        }
    }

    fn apply_to(&self, progress: &mut WritepackProgress, received_bytes: usize) {
        let total_objects = self.total_objects.load(Ordering::Relaxed);
        let received_objects = self.received_objects.load(Ordering::Relaxed);
        let resolve_total = self.resolve_total.load(Ordering::Relaxed);
        let resolved_objects = self.resolved_objects.load(Ordering::Relaxed);

        progress.received_bytes = received_bytes;
        progress.total_objects = total_objects;
        progress.received_objects = if resolve_total > 0 {
            total_objects.max(received_objects)
        } else {
            received_objects
        };
        // gix-pack's ResolveObjects counter tracks all resolved entries (both bases and deltas)
        // in one parallel tree traversal, so it maps honestly to indexed_objects while leaving
        // delta-only counters at 0 instead of reporting base objects as deltas.
        progress.indexed_objects = resolved_objects;
        progress.total_deltas = 0;
        progress.indexed_deltas = 0;
    }
}

enum ProgressRole {
    Root,
    IndexObjects,
    ResolveObjects,
    Ignored,
}

struct AtomicPackProgress {
    id: Id,
    role: ProgressRole,
    counters: Arc<SharedPackCounters>,
    step: StepShared,
    max: Option<Step>,
    unit: Option<Unit>,
    name: Option<String>,
}

impl AtomicPackProgress {
    fn root(counters: Arc<SharedPackCounters>) -> Self {
        Self {
            id: UNKNOWN,
            role: ProgressRole::Root,
            counters,
            step: Arc::new(AtomicStep::new(0)),
            max: None,
            unit: None,
            name: None,
        }
    }

    fn child(&self, id: Id, name: String) -> Self {
        let index_objects_id: Id = gix_pack::index::write::ProgressId::IndexObjects.into();
        let resolve_objects_id: Id = gix_pack::index::write::ProgressId::ResolveObjects.into();
        let (role, step) = if id == index_objects_id {
            (
                ProgressRole::IndexObjects,
                Arc::clone(&self.counters.received_objects),
            )
        } else if id == resolve_objects_id {
            (
                ProgressRole::ResolveObjects,
                Arc::clone(&self.counters.resolved_objects),
            )
        } else {
            (ProgressRole::Ignored, Arc::new(AtomicStep::new(0)))
        };
        Self {
            id,
            role,
            counters: Arc::clone(&self.counters),
            step,
            max: None,
            unit: None,
            name: Some(name),
        }
    }
}

impl Count for AtomicPackProgress {
    fn set(&self, step: Step) {
        self.step.store(step, Ordering::Relaxed);
    }

    fn step(&self) -> Step {
        self.step.load(Ordering::Relaxed)
    }

    fn inc_by(&self, step: Step) {
        self.step.fetch_add(step, Ordering::Relaxed);
    }

    fn counter(&self) -> StepShared {
        Arc::clone(&self.step)
    }
}

impl Progress for AtomicPackProgress {
    fn init(&mut self, max: Option<Step>, unit: Option<Unit>) {
        self.max = max;
        self.unit = unit;
        if let Some(limit) = max {
            match self.role {
                ProgressRole::IndexObjects => {
                    self.counters.total_objects.store(limit, Ordering::Relaxed);
                }
                ProgressRole::ResolveObjects => {
                    self.counters.resolve_total.store(limit, Ordering::Relaxed);
                    let _ = self.counters.total_objects.compare_exchange(
                        0,
                        limit,
                        Ordering::Relaxed,
                        Ordering::Relaxed,
                    );
                }
                ProgressRole::Root | ProgressRole::Ignored => {}
            }
        }
    }

    fn unit(&self) -> Option<Unit> {
        self.unit.clone()
    }

    fn max(&self) -> Option<Step> {
        self.max
    }

    fn set_max(&mut self, max: Option<Step>) -> Option<Step> {
        let prev = self.max;
        self.init(max, self.unit.clone());
        prev
    }

    fn set_name(&mut self, name: String) {
        self.name = Some(name);
    }

    fn name(&self) -> Option<String> {
        self.name.clone()
    }

    fn id(&self) -> Id {
        self.id
    }

    fn message(&self, _level: MessageLevel, _message: String) {}
}

impl NestedProgress for AtomicPackProgress {
    type SubProgress = Self;

    fn add_child(&mut self, name: impl Into<String>) -> Self::SubProgress {
        self.child(UNKNOWN, name.into())
    }

    fn add_child_with_id(&mut self, name: impl Into<String>, id: Id) -> Self::SubProgress {
        self.child(id, name.into())
    }
}

struct ChannelBufReader {
    rx: Receiver<Vec<u8>>,
    recycle_tx: SyncSender<Vec<u8>>,
    buf: Vec<u8>,
    pos: usize,
}

impl ChannelBufReader {
    fn new(rx: Receiver<Vec<u8>>, recycle_tx: SyncSender<Vec<u8>>) -> Self {
        Self {
            rx,
            recycle_tx,
            buf: Vec::new(),
            pos: 0,
        }
    }

    fn recycle_current_buf(&mut self) {
        if self.buf.capacity() == 0 {
            return;
        }
        let mut old = std::mem::take(&mut self.buf);
        if old.capacity() <= MAX_RECYCLED_CHUNK_CAPACITY {
            old.clear();
            let _ = self.recycle_tx.try_send(old);
        }
    }
}

impl Drop for ChannelBufReader {
    fn drop(&mut self) {
        self.recycle_current_buf();
    }
}

impl Read for ChannelBufReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let available = self.fill_buf()?;
        let take = available.len().min(out.len());
        out[..take].copy_from_slice(&available[..take]);
        self.consume(take);
        Ok(take)
    }
}

impl BufRead for ChannelBufReader {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        while self.pos >= self.buf.len() {
            self.recycle_current_buf();
            match self.rx.recv() {
                Ok(chunk) if chunk.is_empty() => continue,
                Ok(chunk) => {
                    self.buf = chunk;
                    self.pos = 0;
                }
                Err(_) => {
                    self.buf.clear();
                    self.pos = 0;
                    return Ok(&[]);
                }
            }
        }
        Ok(&self.buf[self.pos..])
    }

    fn consume(&mut self, amt: usize) {
        self.pos = (self.pos + amt).min(self.buf.len());
    }
}

type WorkerResult = Result<gix_pack::bundle::write::Outcome, String>;

struct ActiveWorker {
    tx: Option<SyncSender<Vec<u8>>>,
    recycle_rx: Receiver<Vec<u8>>,
    done_rx: Receiver<WorkerResult>,
    handle: Option<JoinHandle<()>>,
    should_interrupt: Arc<AtomicBool>,
    counters: Arc<SharedPackCounters>,
}

struct ParallelPackWritepack {
    pack_dir: PathBuf,
    alloc_limit_bytes: usize,
    received_bytes: usize,
    header_buf: [u8; 12],
    header_len: usize,
    header_total_objects: Option<usize>,
    emitted_receive_done: bool,
    worker: Option<ActiveWorker>,
}

impl ParallelPackWritepack {
    fn new(pack_dir: PathBuf) -> Self {
        Self::with_alloc_limit(pack_dir, DEFAULT_PACK_ALLOC_LIMIT_BYTES)
    }

    fn with_alloc_limit(pack_dir: PathBuf, alloc_limit_bytes: usize) -> Self {
        Self {
            pack_dir,
            alloc_limit_bytes,
            received_bytes: 0,
            header_buf: [0u8; 12],
            header_len: 0,
            header_total_objects: None,
            emitted_receive_done: false,
            worker: None,
        }
    }

    fn parse_pack_header(&mut self, data: &[u8]) {
        if self.header_len >= self.header_buf.len() {
            return;
        }
        let need = self.header_buf.len() - self.header_len;
        let take = need.min(data.len());
        self.header_buf[self.header_len..self.header_len + take].copy_from_slice(&data[..take]);
        self.header_len += take;
        if self.header_len == self.header_buf.len() && &self.header_buf[0..4] == b"PACK" {
            let count = u32::from_be_bytes([
                self.header_buf[8],
                self.header_buf[9],
                self.header_buf[10],
                self.header_buf[11],
            ]) as usize;
            self.header_total_objects = Some(count);
        }
    }

    fn emit_receive_done_if_needed(
        &mut self,
        total_objects: usize,
        progress: &mut WritepackProgress,
        report: &mut dyn FnMut(&WritepackProgress) -> bool,
    ) -> bool {
        if self.emitted_receive_done || total_objects == 0 {
            return true;
        }
        self.emitted_receive_done = true;
        progress.total_objects = total_objects;
        progress.received_objects = total_objects;
        progress.indexed_objects = 0;
        progress.total_deltas = 0;
        progress.indexed_deltas = 0;
        progress.received_bytes = self.received_bytes;
        report(progress)
    }

    fn ensure_worker(&mut self) -> Result<&mut ActiveWorker, Error> {
        if self.worker.is_none() {
            let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(STREAM_CHANNEL_CAPACITY);
            let (recycle_tx, recycle_rx) = mpsc::sync_channel::<Vec<u8>>(STREAM_CHANNEL_CAPACITY);
            let (done_tx, done_rx) = mpsc::sync_channel::<WorkerResult>(1);
            let should_interrupt = Arc::new(AtomicBool::new(false));
            let counters = Arc::new(SharedPackCounters::new());

            let worker_dir = self.pack_dir.clone();
            let alloc_limit_bytes = self.alloc_limit_bytes;
            let worker_interrupt = Arc::clone(&should_interrupt);
            let worker_counters = Arc::clone(&counters);

            let handle = thread::Builder::new()
                .name("sd-pack-indexer".to_owned())
                .spawn(move || {
                    let result = run_gix_pack_indexer(
                        rx,
                        recycle_tx,
                        &worker_dir,
                        alloc_limit_bytes,
                        &worker_interrupt,
                        worker_counters,
                    );
                    let _ = done_tx.send(result);
                })
                .map_err(|err| {
                    Error::new(
                        ErrorCode::GenericError,
                        ErrorClass::Os,
                        format!("failed to spawn parallel pack indexer thread: {err}"),
                    )
                })?;

            return Ok(self.worker.insert(ActiveWorker {
                tx: Some(tx),
                recycle_rx,
                done_rx,
                handle: Some(handle),
                should_interrupt,
                counters,
            }));
        }
        self.worker.as_mut().ok_or_else(|| {
            Error::new(
                ErrorCode::GenericError,
                ErrorClass::Indexer,
                "pack indexer worker not initialized",
            )
        })
    }

    fn finish_worker_early(&mut self) -> Error {
        if let Some(mut worker) = self.worker.take() {
            worker.tx.take();
            if let Some(handle) = worker.handle.take() {
                let _ = handle.join();
            }
            if let Ok(Err(msg)) = worker.done_rx.try_recv() {
                return Error::new(ErrorCode::GenericError, ErrorClass::Indexer, msg);
            }
        }
        Error::new(
            ErrorCode::GenericError,
            ErrorClass::Indexer,
            "pack indexer worker exited unexpectedly",
        )
    }

    fn cancel_worker(&mut self) -> Error {
        if let Some(mut worker) = self.worker.take() {
            worker.should_interrupt.store(true, Ordering::Relaxed);
            worker.tx.take();
            if let Some(handle) = worker.handle.take() {
                let _ = handle.join();
            }
        }
        Error::new(
            ErrorCode::User,
            ErrorClass::Callback,
            "pack indexing cancelled",
        )
    }
}

impl Drop for ParallelPackWritepack {
    fn drop(&mut self) {
        if let Some(mut worker) = self.worker.take() {
            worker.should_interrupt.store(true, Ordering::Relaxed);
            worker.tx.take();
            if let Some(handle) = worker.handle.take() {
                let _ = handle.join();
            }
        }
    }
}

impl OdbWritepack for ParallelPackWritepack {
    fn append(
        &mut self,
        data: &[u8],
        progress: &mut WritepackProgress,
        report: &mut dyn FnMut(&WritepackProgress) -> bool,
    ) -> Result<(), Error> {
        if data.is_empty() {
            return Ok(());
        }
        let received_bytes = self.received_bytes.saturating_add(data.len());
        self.received_bytes = received_bytes;
        self.parse_pack_header(data);
        let header_total = self.header_total_objects;

        let worker = self.ensure_worker()?;
        if let Some(count) = header_total {
            let _ = worker.counters.total_objects.compare_exchange(
                0,
                count,
                Ordering::Relaxed,
                Ordering::Relaxed,
            );
        }
        let mut chunk = match worker.recycle_rx.try_recv() {
            Ok(mut reused) => {
                reused.clear();
                reused.extend_from_slice(data);
                reused
            }
            Err(_) => data.to_vec(),
        };
        let send_failed = match &worker.tx {
            Some(tx) => tx.send(std::mem::take(&mut chunk)).is_err(),
            None => true,
        };
        if send_failed {
            return Err(self.finish_worker_early());
        }

        worker.counters.apply_to(progress, received_bytes);
        if progress.total_objects > 0 && progress.received_objects >= progress.total_objects {
            if !self.emit_receive_done_if_needed(progress.total_objects, progress, report) {
                return Err(self.cancel_worker());
            }
            if progress.indexed_objects == 0 {
                return Ok(());
            }
        }
        if !report(progress) {
            return Err(self.cancel_worker());
        }
        Ok(())
    }

    fn commit(
        &mut self,
        progress: &mut WritepackProgress,
        report: &mut dyn FnMut(&WritepackProgress) -> bool,
    ) -> Result<(), Error> {
        let Some(mut worker) = self.worker.take() else {
            return Ok(());
        };
        // Closing the sender signals EOF to ChannelBufReader so gix-pack finishes reading
        // and proceeds into parallel delta resolution and index persistence.
        worker.tx.take();

        let worker_result = loop {
            match worker.done_rx.recv_timeout(COMMIT_POLL_INTERVAL) {
                Ok(result) => break result,
                Err(RecvTimeoutError::Timeout) => {
                    worker.counters.apply_to(progress, self.received_bytes);
                    if progress.indexed_objects > 0
                        && !self.emit_receive_done_if_needed(
                            progress.total_objects,
                            progress,
                            report,
                        )
                    {
                        worker.should_interrupt.store(true, Ordering::Relaxed);
                        if let Some(handle) = worker.handle.take() {
                            let _ = handle.join();
                        }
                        return Err(Error::new(
                            ErrorCode::User,
                            ErrorClass::Callback,
                            "pack indexing cancelled",
                        ));
                    }
                    worker.counters.apply_to(progress, self.received_bytes);
                    if !report(progress) {
                        worker.should_interrupt.store(true, Ordering::Relaxed);
                        if let Some(handle) = worker.handle.take() {
                            let _ = handle.join();
                        }
                        return Err(Error::new(
                            ErrorCode::User,
                            ErrorClass::Callback,
                            "pack indexing cancelled",
                        ));
                    }
                }
                Err(RecvTimeoutError::Disconnected) => {
                    break Err("pack indexer worker terminated without result".to_owned());
                }
            }
        };

        if let Some(handle) = worker.handle.take() {
            let _ = handle.join();
        }

        let outcome = worker_result
            .map_err(|msg| Error::new(ErrorCode::GenericError, ErrorClass::Indexer, msg))?;

        // Remove gix-pack's transient .keep file once pack + idx are atomically in place so
        // no stray .keep files remain in .git/objects/pack/.
        if let Some(keep_path) = outcome.keep_path {
            let _ = fs::remove_file(keep_path);
        }

        let num_objects = outcome.index.num_objects as usize;
        if !self.emit_receive_done_if_needed(num_objects, progress, report) {
            return Err(Error::new(
                ErrorCode::User,
                ErrorClass::Callback,
                "pack indexing cancelled",
            ));
        }

        worker.counters.apply_to(progress, self.received_bytes);
        progress.total_objects = num_objects;
        progress.received_objects = num_objects;
        progress.indexed_objects = num_objects;
        progress.total_deltas = 0;
        progress.indexed_deltas = 0;
        if !report(progress) {
            return Err(Error::new(
                ErrorCode::User,
                ErrorClass::Callback,
                "pack indexing cancelled",
            ));
        }

        Ok(())
    }
}

fn run_gix_pack_indexer(
    rx: Receiver<Vec<u8>>,
    recycle_tx: SyncSender<Vec<u8>>,
    pack_dir: &Path,
    alloc_limit_bytes: usize,
    should_interrupt: &AtomicBool,
    counters: Arc<SharedPackCounters>,
) -> WorkerResult {
    let mut reader = ChannelBufReader::new(rx, recycle_tx);
    let mut progress_root = AtomicPackProgress::root(counters);
    let options = gix_pack::bundle::write::Options {
        thread_limit: None,
        iteration_mode: gix_pack::data::input::Mode::Verify,
        index_version: gix_pack::index::Version::default(),
        alloc_limit_bytes: Some(alloc_limit_bytes),
        compression: Default::default(),
    };
    gix_pack::Bundle::write_to_directory(
        &mut reader,
        Some(pack_dir),
        &mut progress_root,
        should_interrupt,
        None::<gix_object::find::Never>,
        gix_hash::Kind::Sha1,
        options,
    )
    .map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests {
    use super::install_parallel_pack_indexer;
    use crate::test_support::Required;
    use git2::{Oid, Repository, Signature};
    use sha1::{Digest, Sha1};
    use std::cell::RefCell;
    use std::fs;
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEST_ID: AtomicU64 = AtomicU64::new(1);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let id = NEXT_TEST_ID.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "sd-pack-indexer-{label}-{}-{id}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).required("create temp test dir");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct DeltaPackFixture {
        _repo: Repository,
        pack_bytes: Vec<u8>,
        expected_blobs: Vec<(Oid, Vec<u8>)>,
        head_oid: Oid,
    }

    fn build_delta_pack_repo(root: &Path) -> DeltaPackFixture {
        let repo = Repository::init_bare(root).required("init bare repo");
        let sig = Signature::now("Test", "test@example.com").required("signature");

        // Include a >1 MiB blob with multi-step edits (which previously skipped libgit2's
        // 1 MiB delta base cache) plus multiple smaller delta chains.
        let mut large_blob = vec![b'A'; 1_200_000];
        let mut small_blobs: Vec<Vec<u8>> = (0..12)
            .map(|i| format!("base-file-{i:02}-{}", "x".repeat(4096)).into_bytes())
            .collect();

        let mut expected_blobs = Vec::new();
        let mut parent_oid: Option<Oid> = None;
        for step in 0..8usize {
            let mut tb = repo.treebuilder(None).required("treebuilder");
            if step > 0 {
                let offset = step * 8192;
                let tag = format!("large-edit-step-{step:02}");
                large_blob[offset..offset + tag.len()].copy_from_slice(tag.as_bytes());
            }
            let large_oid = repo.blob(&large_blob).required("write large blob");
            if step == 7 {
                expected_blobs.push((large_oid, large_blob.clone()));
            }
            tb.insert("large.bin", large_oid, 0o100644)
                .required("insert large");

            for (idx, buf) in small_blobs.iter_mut().enumerate() {
                if step > 0 {
                    let offset = step * 128;
                    let tag = format!("small-{idx:02}-step-{step:02}");
                    buf[offset..offset + tag.len()].copy_from_slice(tag.as_bytes());
                }
                let oid = repo.blob(buf).required("write small blob");
                if step == 7 {
                    expected_blobs.push((oid, buf.clone()));
                }
                tb.insert(format!("small_{idx:02}.txt"), oid, 0o100644)
                    .required("insert small");
            }

            let tree_oid = tb.write().required("write tree");
            let tree = repo.find_tree(tree_oid).required("find tree");
            let commit_oid = if let Some(parent) = parent_oid {
                let parent_commit = repo.find_commit(parent).required("find parent");
                repo.commit(
                    Some("refs/heads/main"),
                    &sig,
                    &sig,
                    &format!("commit {step}"),
                    &tree,
                    &[&parent_commit],
                )
                .required("commit")
            } else {
                repo.commit(Some("refs/heads/main"), &sig, &sig, "initial", &tree, &[])
                    .required("initial commit")
            };
            parent_oid = Some(commit_oid);
        }
        repo.set_head("refs/heads/main").required("set head");

        let mut pack_bytes = Vec::new();
        {
            let mut pb = repo.packbuilder().required("packbuilder");
            pb.set_threads(0);
            let mut walk = repo.revwalk().required("revwalk");
            walk.push_head().required("push head");
            pb.insert_walk(&mut walk).required("insert walk");
            pb.foreach(|chunk| {
                pack_bytes.extend_from_slice(chunk);
                true
            })
            .required("build pack");
        }

        DeltaPackFixture {
            _repo: repo,
            pack_bytes,
            expected_blobs,
            head_oid: parent_oid.required("head"),
        }
    }

    #[test]
    fn parallel_pack_indexer_ingests_delta_chain_and_large_blobs() {
        let src_dir = TempDir::new("delta-src");
        let dst_dir = TempDir::new("delta-dst");
        let DeltaPackFixture {
            pack_bytes,
            expected_blobs,
            head_oid,
            ..
        } = build_delta_pack_repo(src_dir.path());

        let dst_repo = Repository::init(dst_dir.path()).required("init dst repo");
        install_parallel_pack_indexer(&dst_repo).required("install parallel indexer");

        // Capture progress on a !Send Rc<RefCell<...>> to lock thread-affinity of callbacks.
        type ProgressSnapshot = (usize, usize, usize, usize, usize, usize);
        let snapshots = Rc::new(RefCell::new(Vec::<ProgressSnapshot>::new()));
        let snapshots_cb = Rc::clone(&snapshots);
        {
            let odb = dst_repo.odb().required("odb");
            let mut writer = odb.packwriter().required("packwriter");
            writer.progress(move |progress| {
                snapshots_cb.borrow_mut().push((
                    progress.total_objects(),
                    progress.received_objects(),
                    progress.indexed_objects(),
                    progress.total_deltas(),
                    progress.indexed_deltas(),
                    progress.received_bytes(),
                ));
                true
            });
            for chunk in pack_bytes.chunks(4096) {
                writer.write_all(chunk).required("write pack chunk");
            }
            writer.commit().required("commit pack");
        }

        // Verify all expected objects are immediately readable through libgit2's ODB.
        let head_commit = dst_repo.find_commit(head_oid).required("find head commit");
        assert_eq!(head_commit.summary(), Ok(Some("commit 7")));
        for (oid, expected_bytes) in &expected_blobs {
            let blob = dst_repo.find_blob(*oid).required("find indexed blob");
            assert_eq!(blob.content(), expected_bytes.as_slice());
        }

        // Verify git_odb_foreach works with the writepack-only backend installed.
        let mut enumerated = 0usize;
        dst_repo
            .odb()
            .required("odb")
            .foreach(|_| {
                enumerated += 1;
                true
            })
            .required("odb.foreach must succeed with writepack-only backend");
        assert!(enumerated >= expected_blobs.len() + 8);

        // Verify exactly one .pack and one .idx remain with no stray .keep or temp files.
        let pack_dir = dst_repo.path().join("objects").join("pack");
        let entries: Vec<String> = fs::read_dir(&pack_dir)
            .required("read pack dir")
            .map(|e| {
                e.required("dir entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        let pack_count = entries.iter().filter(|n| n.ends_with(".pack")).count();
        let idx_count = entries.iter().filter(|n| n.ends_with(".idx")).count();
        assert_eq!(pack_count, 1, "expected 1 .pack file, got {entries:?}");
        assert_eq!(idx_count, 1, "expected 1 .idx file, got {entries:?}");
        assert_eq!(
            entries.len(),
            2,
            "expected only .pack and .idx with no leftover .keep/temp files: {entries:?}"
        );

        // Verify progress callback received honest object-resolution stats without fabricating
        // delta-only counts from whole-pack resolution progress.
        let recorded = snapshots.borrow();
        assert!(
            recorded
                .iter()
                .all(|&(_, _, _, total_deltas, indexed_deltas, _)| {
                    total_deltas == 0 && indexed_deltas == 0
                }),
            "whole-pack object resolution must not report base objects as deltas: {recorded:?}"
        );
        let last = recorded
            .last()
            .copied()
            .required("at least one progress callback");
        assert!(last.0 > 0, "total_objects must be > 0");
        assert_eq!(last.1, last.0, "received_objects must reach total_objects");
        assert_eq!(last.2, last.0, "indexed_objects must reach total_objects");
        assert_eq!(last.3, 0, "total_deltas must remain 0");
        assert_eq!(last.4, 0, "indexed_deltas must remain 0");
        assert_eq!(
            last.5,
            pack_bytes.len(),
            "received_bytes must match pack size"
        );
    }

    #[test]
    fn parallel_pack_indexer_handles_empty_pack_and_zero_byte_commit() {
        let dst_dir = TempDir::new("empty-pack");
        let dst_repo = Repository::init(dst_dir.path()).required("init dst repo");
        install_parallel_pack_indexer(&dst_repo).required("install parallel indexer");
        let odb = dst_repo.odb().required("odb");

        // Zero-byte commit without any append.
        {
            let mut writer = odb.packwriter().required("packwriter");
            writer.commit().required("zero-byte commit must succeed");
        }

        // Valid 32-byte empty packfile (PACK v2, 0 objects, valid SHA-1 trailer).
        let mut empty_pack = Vec::with_capacity(32);
        empty_pack.extend_from_slice(b"PACK");
        empty_pack.extend_from_slice(&2u32.to_be_bytes());
        empty_pack.extend_from_slice(&0u32.to_be_bytes());
        let digest = Sha1::digest(&empty_pack);
        empty_pack.extend_from_slice(&digest);
        {
            let mut writer = odb.packwriter().required("packwriter");
            writer.write_all(&empty_pack).required("write empty pack");
            writer.commit().required("empty pack commit must succeed");
        }

        let pack_dir = dst_repo.path().join("objects").join("pack");
        let leftover: Vec<_> = fs::read_dir(&pack_dir).required("read pack dir").collect();
        assert!(
            leftover.is_empty(),
            "empty pack should not leave pack or temp files behind"
        );
    }

    #[test]
    fn parallel_pack_indexer_propagates_corrupt_pack_error_and_cleans_up() {
        let dst_dir = TempDir::new("corrupt-pack");
        let dst_repo = Repository::init(dst_dir.path()).required("init dst repo");
        install_parallel_pack_indexer(&dst_repo).required("install parallel indexer");
        let odb = dst_repo.odb().required("odb");

        let corrupt = b"PACK\x00\x00\x00\x02\x00\x00\x00\x01not-a-valid-zlib-entry";
        let mut writer = odb.packwriter().required("packwriter");
        let write_result = writer.write_all(corrupt);
        let commit_result = writer.commit();
        assert!(
            write_result.is_err() || commit_result.is_err(),
            "corrupt pack must fail during write or commit"
        );
        drop(writer);

        let pack_dir = dst_repo.path().join("objects").join("pack");
        let leftover: Vec<_> = fs::read_dir(&pack_dir).required("read pack dir").collect();
        assert!(
            leftover.is_empty(),
            "failed pack ingestion must not leave temp or partial pack files behind"
        );
    }

    #[test]
    fn parallel_pack_indexer_respects_progress_cancellation() {
        let src_dir = TempDir::new("cancel-src");
        let dst_dir = TempDir::new("cancel-dst");
        let DeltaPackFixture { pack_bytes, .. } = build_delta_pack_repo(src_dir.path());

        let dst_repo = Repository::init(dst_dir.path()).required("init dst repo");
        install_parallel_pack_indexer(&dst_repo).required("install parallel indexer");
        let odb = dst_repo.odb().required("odb");

        let mut writer = odb.packwriter().required("packwriter");
        writer.progress(|_| false);
        let err = writer
            .write_all(&pack_bytes[..4096.min(pack_bytes.len())])
            .expect_err("returning false from progress must cancel pack write");
        assert_eq!(err.kind(), std::io::ErrorKind::Other);
        drop(writer);

        let pack_dir = dst_repo.path().join("objects").join("pack");
        let leftover: Vec<_> = fs::read_dir(&pack_dir).required("read pack dir").collect();
        assert!(
            leftover.is_empty(),
            "cancelled pack ingestion must not leave temp or partial pack files behind"
        );
    }

    #[test]
    fn pack_indexer_enforces_configured_alloc_limit_and_recycles_chunk_buffers() {
        let src_dir = TempDir::new("limit-src");
        let dst_dir = TempDir::new("limit-dst");
        let DeltaPackFixture { pack_bytes, .. } = build_delta_pack_repo(src_dir.path());
        let pack_dir = dst_dir.path().join("pack");
        fs::create_dir_all(&pack_dir).required("create pack dir");

        let (tx, rx) = std::sync::mpsc::sync_channel(4);
        let (recycle_tx, recycle_rx) = std::sync::mpsc::sync_channel(4);
        let first_chunk = vec![1u8; 4096];
        let first_ptr = first_chunk.as_ptr();
        tx.send(first_chunk).required("send first chunk");
        tx.send(vec![2u8; 4096]).required("send second chunk");
        drop(tx);
        let mut reader = super::ChannelBufReader::new(rx, recycle_tx);
        let mut sink = Vec::new();
        std::io::Read::read_to_end(&mut reader, &mut sink).required("read chunks");
        drop(reader);
        let mut recycled_ptrs = Vec::new();
        while let Ok(buf) = recycle_rx.try_recv() {
            recycled_ptrs.push(buf.as_ptr());
        }
        assert!(
            recycled_ptrs.contains(&first_ptr),
            "consumed chunk buffer should be recycled for reuse"
        );

        use git2::OdbWritepack;
        let mut writer =
            super::ParallelPackWritepack::with_alloc_limit(pack_dir.clone(), 16 * 1024);
        let mut progress = git2::WritepackProgress::default();
        let mut report = |_: &git2::WritepackProgress| true;
        let append_res = writer.append(&pack_bytes, &mut progress, &mut report);
        let commit_res = writer.commit(&mut progress, &mut report);
        assert!(
            append_res.is_err() || commit_res.is_err(),
            "pack containing >1 MiB blob must fail when alloc_limit_bytes is 16 KiB"
        );
    }
}
