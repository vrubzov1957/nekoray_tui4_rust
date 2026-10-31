use crate::{AppPaths, FileLogMode};
use neko_domain::{ErrorCode, PublicError};
use std::{
    fmt,
    fs::{File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{Receiver, SyncSender, TrySendError, sync_channel},
    },
    thread::{self, JoinHandle},
};
use tracing_subscriber::{
    Layer, filter::EnvFilter, fmt::MakeWriter, layer::SubscriberExt, util::SubscriberInitExt,
};

const DEFAULT_MAX_BYTES: u64 = 10 * 1024 * 1024;
const DEFAULT_ROTATED_FILES: usize = 4;
const DEFAULT_LOG_QUEUE_CAPACITY: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogComponent {
    Tui,
    Daemon,
}

impl LogComponent {
    const fn stem(self) -> &'static str {
        match self {
            Self::Tui => "nekotui",
            Self::Daemon => "nekotuid",
        }
    }
}

#[derive(Debug, Clone)]
pub struct LogPaths {
    pub full: Option<PathBuf>,
    pub lite: PathBuf,
    pub import: PathBuf,
}

pub struct LoggingGuards {
    guards: Vec<LogWorkerGuard>,
    paths: LogPaths,
}

impl fmt::Debug for LoggingGuards {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoggingGuards")
            .field("writer_count", &self.guards.len())
            .field("paths", &self.paths)
            .finish()
    }
}

impl LoggingGuards {
    #[must_use]
    pub const fn paths(&self) -> &LogPaths {
        &self.paths
    }

    #[must_use]
    pub fn dropped_events(&self) -> u64 {
        self.guards.iter().map(LogWorkerGuard::dropped_events).sum()
    }

    #[must_use]
    pub fn write_errors(&self) -> u64 {
        self.guards.iter().map(LogWorkerGuard::write_errors).sum()
    }
}

/// Installs the process-wide tracing subscriber and keeps non-blocking writer guards alive.
///
/// Runtime/app traces never share the import diagnostics file. `neko_import::pipeline` is routed
/// only to the private import stream so future pipeline diagnostics can remain intentionally
/// separate from normal support logs.
pub fn init_logging(
    paths: &AppPaths,
    mode: FileLogMode,
    component: LogComponent,
    mirror_stderr: bool,
) -> Result<LoggingGuards, PublicError> {
    std::fs::create_dir_all(&paths.log_dir).map_err(|error| io_error(&error))?;
    let stem = component.stem();
    let lite_path = paths.log_dir.join(format!("{stem}-lite.log"));
    let import_path = paths.log_dir.join(format!("{stem}-import.log"));
    let full_path =
        matches!(mode, FileLogMode::Full).then(|| paths.log_dir.join(format!("{stem}.log")));

    let (lite_writer, lite_guard) = non_blocking_writer(&lite_path)?;
    let (import_writer, import_guard) = non_blocking_writer(&import_path)?;
    let mut guards = vec![lite_guard, import_guard];

    let lite_filter = EnvFilter::try_new(
        "info,sing_box=warn,neko_runtime::supervisor=warn,neko_import::pipeline=off",
    )
    .map_err(|error| filter_error(&error))?;
    let import_filter = EnvFilter::try_new("off,neko_import::pipeline=trace")
        .map_err(|error| filter_error(&error))?;

    let lite_layer = tracing_subscriber::fmt::layer()
        .with_ansi(false)
        .with_target(true)
        .with_writer(lite_writer)
        .with_filter(lite_filter);
    let import_layer = tracing_subscriber::fmt::layer()
        .with_ansi(false)
        .with_target(true)
        .with_writer(import_writer)
        .with_filter(import_filter);

    let full_layer = if let Some(path) = full_path.as_ref() {
        let (writer, guard) = non_blocking_writer(path)?;
        guards.push(guard);
        let configured = std::env::var("NEKOTUI_LOG").unwrap_or_else(|_| "debug".into());
        let filter = EnvFilter::try_new(format!("{configured},neko_import::pipeline=off"))
            .map_err(|error| filter_error(&error))?;
        Some(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_target(true)
                .with_writer(writer)
                .with_filter(filter),
        )
    } else {
        None
    };

    let stderr_layer = if mirror_stderr {
        let filter = EnvFilter::try_new(
            "info,sing_box=warn,neko_runtime::supervisor=warn,neko_import::pipeline=off",
        )
        .map_err(|error| filter_error(&error))?;
        Some(
            tracing_subscriber::fmt::layer()
                .with_target(false)
                .with_writer(std::io::stderr)
                .with_filter(filter),
        )
    } else {
        None
    };

    tracing_subscriber::registry()
        .with(lite_layer)
        .with(import_layer)
        .with(full_layer)
        .with(stderr_layer)
        .try_init()
        .map_err(|error| {
            PublicError::new(ErrorCode::Internal, "initialize tracing subscriber failed")
                .detail(error.to_string())
        })?;

    Ok(LoggingGuards {
        guards,
        paths: LogPaths {
            full: full_path,
            lite: lite_path,
            import: import_path,
        },
    })
}

fn non_blocking_writer(path: &Path) -> Result<(LogMakeWriter, LogWorkerGuard), PublicError> {
    let mut writer =
        RotatingWriter::new(path.to_path_buf(), DEFAULT_MAX_BYTES, DEFAULT_ROTATED_FILES)
            .map_err(|error| io_error(&error))?;
    let (sender, receiver) = sync_channel(DEFAULT_LOG_QUEUE_CAPACITY);
    let dropped = Arc::new(AtomicU64::new(0));
    let write_errors = Arc::new(AtomicU64::new(0));
    let thread_errors = Arc::clone(&write_errors);
    let thread_name = format!(
        "nekotui-log-{}",
        path.file_stem()
            .and_then(|value| value.to_str())
            .unwrap_or("worker")
    );
    let worker = thread::Builder::new()
        .name(thread_name)
        .spawn(move || log_worker(&receiver, &mut writer, &thread_errors))
        .map_err(|error| io_error(&error))?;
    let make_writer = LogMakeWriter {
        sender: sender.clone(),
        dropped: Arc::clone(&dropped),
    };
    let guard = LogWorkerGuard {
        sender,
        worker: Some(worker),
        dropped,
        write_errors,
    };
    Ok((make_writer, guard))
}

#[derive(Debug)]
enum LogMessage {
    Event(Vec<u8>),
    Shutdown,
}

#[derive(Clone)]
struct LogMakeWriter {
    sender: SyncSender<LogMessage>,
    dropped: Arc<AtomicU64>,
}

impl fmt::Debug for LogMakeWriter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LogMakeWriter")
            .field("dropped", &self.dropped.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

impl<'a> MakeWriter<'a> for LogMakeWriter {
    type Writer = LogEventWriter;

    fn make_writer(&'a self) -> Self::Writer {
        LogEventWriter {
            sender: self.sender.clone(),
            dropped: Arc::clone(&self.dropped),
            buffer: Vec::with_capacity(256),
        }
    }
}

struct LogEventWriter {
    sender: SyncSender<LogMessage>,
    dropped: Arc<AtomicU64>,
    buffer: Vec<u8>,
}

impl fmt::Debug for LogEventWriter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LogEventWriter")
            .field("buffered_bytes", &self.buffer.len())
            .finish_non_exhaustive()
    }
}

impl LogEventWriter {
    fn submit(&mut self) {
        if self.buffer.is_empty() {
            return;
        }
        let event = std::mem::take(&mut self.buffer);
        match self.sender.try_send(LogMessage::Event(event)) {
            Ok(()) => {}
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {
                self.dropped.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

impl Write for LogEventWriter {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.buffer.extend_from_slice(buffer);
        Ok(buffer.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.submit();
        Ok(())
    }
}

impl Drop for LogEventWriter {
    fn drop(&mut self) {
        self.submit();
    }
}

struct LogWorkerGuard {
    sender: SyncSender<LogMessage>,
    worker: Option<JoinHandle<()>>,
    dropped: Arc<AtomicU64>,
    write_errors: Arc<AtomicU64>,
}

impl fmt::Debug for LogWorkerGuard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LogWorkerGuard")
            .field("dropped", &self.dropped_events())
            .field("write_errors", &self.write_errors())
            .finish_non_exhaustive()
    }
}

impl LogWorkerGuard {
    fn dropped_events(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    fn write_errors(&self) -> u64 {
        self.write_errors.load(Ordering::Relaxed)
    }
}

impl Drop for LogWorkerGuard {
    fn drop(&mut self) {
        let _ = self.sender.send(LogMessage::Shutdown);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn log_worker(
    receiver: &Receiver<LogMessage>,
    writer: &mut RotatingWriter,
    write_errors: &AtomicU64,
) {
    while let Ok(message) = receiver.recv() {
        match message {
            LogMessage::Event(event) => {
                if writer.write_all(&event).is_err() {
                    write_errors.fetch_add(1, Ordering::Relaxed);
                }
            }
            LogMessage::Shutdown => break,
        }
    }
    if writer.flush().is_err() {
        write_errors.fetch_add(1, Ordering::Relaxed);
    }
}

struct RotatingWriter {
    path: PathBuf,
    file: Option<File>,
    bytes_written: u64,
    max_bytes: u64,
    keep_rotated: usize,
}

impl fmt::Debug for RotatingWriter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RotatingWriter")
            .field("path", &self.path)
            .field("bytes_written", &self.bytes_written)
            .field("max_bytes", &self.max_bytes)
            .field("keep_rotated", &self.keep_rotated)
            .finish_non_exhaustive()
    }
}

impl RotatingWriter {
    fn new(path: PathBuf, max_bytes: u64, keep_rotated: usize) -> io::Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let file = open_private_append(&path)?;
        let bytes_written = file.metadata().map_or(0, |metadata| metadata.len());
        Ok(Self {
            path,
            file: Some(file),
            bytes_written,
            max_bytes: max_bytes.max(1),
            keep_rotated,
        })
    }

    fn rotated_path(&self, index: usize) -> PathBuf {
        let file_name = self
            .path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("nekotui.log");
        self.path.with_file_name(format!("{file_name}.{index}"))
    }

    fn rotate(&mut self) -> io::Result<()> {
        if let Some(mut file) = self.file.take() {
            file.flush()?;
            drop(file);
        }
        if self.keep_rotated > 0 {
            let oldest = self.rotated_path(self.keep_rotated);
            if oldest.exists() {
                std::fs::remove_file(oldest)?;
            }
            for index in (1..self.keep_rotated).rev() {
                let from = self.rotated_path(index);
                if from.exists() {
                    std::fs::rename(from, self.rotated_path(index + 1))?;
                }
            }
            if self.path.exists() {
                std::fs::rename(&self.path, self.rotated_path(1))?;
            }
        } else if self.path.exists() {
            std::fs::remove_file(&self.path)?;
        }
        self.file = Some(open_private_append(&self.path)?);
        self.bytes_written = 0;
        Ok(())
    }
}

impl Write for RotatingWriter {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        let incoming = u64::try_from(buffer.len()).unwrap_or(u64::MAX);
        if self.bytes_written > 0
            && (self.bytes_written >= self.max_bytes
                || self.bytes_written.saturating_add(incoming) > self.max_bytes)
        {
            self.rotate()?;
        }
        let file = self.file.as_mut().ok_or_else(|| {
            io::Error::new(io::ErrorKind::BrokenPipe, "rotating log file is closed")
        })?;
        let written = file.write(buffer)?;
        self.bytes_written = self
            .bytes_written
            .saturating_add(u64::try_from(written).unwrap_or(u64::MAX));
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Some(file) = self.file.as_mut() {
            file.flush()?;
        }
        Ok(())
    }
}

fn open_private_append(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.create(true).append(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(file)
}

fn filter_error(error: &tracing_subscriber::filter::ParseError) -> PublicError {
    PublicError::new(ErrorCode::InvalidArgument, "invalid tracing filter").detail(error.to_string())
}

fn io_error(error: &std::io::Error) -> PublicError {
    PublicError::new(ErrorCode::IoError, "log file operation failed").detail(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_blocking_worker_flushes_queued_event_on_shutdown() {
        let root =
            std::env::temp_dir().join(format!("nekotui-log-worker-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&root).expect("create temp log dir");
        let path = root.join("test.log");
        let (make_writer, guard) = non_blocking_writer(&path).expect("open worker");
        {
            let mut event = make_writer.make_writer();
            event.write_all(b"queued event\n").expect("queue log event");
        }
        drop(guard);
        assert_eq!(
            std::fs::read(&path).expect("read flushed log"),
            b"queued event\n"
        );
        assert_eq!(make_writer.dropped.load(Ordering::Relaxed), 0);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn size_rotation_preserves_bounded_history() {
        let root =
            std::env::temp_dir().join(format!("nekotui-log-rotation-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&root).expect("create temp log dir");
        let path = root.join("test.log");
        let mut writer = RotatingWriter::new(path.clone(), 12, 2).expect("open writer");
        writer.write_all(b"1234567890").expect("first write");
        writer.write_all(b"abcdefghij").expect("rotating write");
        writer.flush().expect("flush");
        assert_eq!(std::fs::read(&path).expect("current log"), b"abcdefghij");
        assert_eq!(
            std::fs::read(root.join("test.log.1")).expect("rotated log"),
            b"1234567890"
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path)
                    .expect("metadata")
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
        drop(writer);
        let _ = std::fs::remove_dir_all(root);
    }
}
