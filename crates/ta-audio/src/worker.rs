//! Capture thread lifecycle shared by the backends.
//!
//! Backend streams (cpal `Stream`, WASAPI COM objects) are not `Send`, so each
//! source owns a dedicated thread that opens the device, reports whether it
//! succeeded, then pumps audio until asked to stop.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use ta_core::audio::SourceInfo;
use ta_core::{Error, Result};

/// How long `start()` waits for the device to open.
const OPEN_TIMEOUT: Duration = Duration::from_secs(10);

/// Sent once by the capture thread: the opened device, or why it failed.
pub(crate) type Ready = SyncSender<Result<SourceInfo>>;

pub(crate) struct Worker {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl Worker {
    /// Spawns `body` on a named thread and waits until it reports the opened
    /// device.
    pub(crate) fn spawn<F>(name: &str, body: F) -> Result<(Self, SourceInfo)>
    where
        F: FnOnce(Arc<AtomicBool>, Ready) + Send + 'static,
    {
        let stop = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let thread_stop = stop.clone();
        let handle = thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || body(thread_stop, ready_tx))
            .map_err(Error::Io)?;
        let mut worker = Self {
            stop,
            handle: Some(handle),
        };
        match ready_rx.recv_timeout(OPEN_TIMEOUT) {
            Ok(Ok(info)) => Ok((worker, info)),
            Ok(Err(e)) => {
                worker.stop();
                Err(e)
            }
            Err(RecvTimeoutError::Timeout) => {
                // Detach: the thread exits on its own once the open returns.
                worker.stop.store(true, Ordering::SeqCst);
                worker.handle.take();
                Err(Error::Audio(format!(
                    "{name}: device did not open within {OPEN_TIMEOUT:?}"
                )))
            }
            Err(RecvTimeoutError::Disconnected) => {
                worker.stop();
                Err(Error::Audio(format!("{name}: capture thread exited")))
            }
        }
    }

    /// Asks the thread to stop and waits for it (it flushes its last audio).
    pub(crate) fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop();
    }
}
