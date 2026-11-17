//! Background task queue, ported from core/bgtask.py.
//!
//! Python submits blocking DB writes to a 1-worker ThreadPoolExecutor so the
//! response isn't delayed by log-table writes. Here a tokio task with an
//! unbounded mpsc channel of futures does the same.

use once_cell::sync::Lazy;
use tokio::sync::mpsc;

type Job = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'static>>;

static SENDER: Lazy<mpsc::UnboundedSender<Job>> = Lazy::new(|| {
    let (tx, mut rx) = mpsc::unbounded_channel::<Job>();
    tokio::spawn(async move {
        while let Some(job) = rx.recv().await {
            job.await;
        }
    });
    tx
});

/// Submit an async job to the background worker (single worker, FIFO).
pub fn spawn_bg<F>(fut: F)
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    let _ = SENDER.send(Box::pin(fut));
}
