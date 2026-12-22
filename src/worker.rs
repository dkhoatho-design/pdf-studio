//! Background task runner with cooperative cancellation between pages and progress channel.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;

#[derive(Debug, Clone)]
pub enum WorkerEvent {
    Progress { current: usize, total: usize, message: String },
    Finished { message: String, latex_update: Option<String> },
    Cancelled,
    Error(String),
}

pub struct BackgroundWorker {
    cancel_flag: Arc<AtomicBool>,
    rx: Option<Receiver<WorkerEvent>>,
    pub running: bool,
}

impl BackgroundWorker {
    pub fn new() -> Self {
        Self {
            cancel_flag: Arc::new(AtomicBool::new(false)),
            rx: None,
            running: false,
        }
    }

    pub fn cancel(&self) {
        self.cancel_flag.store(true, Ordering::Relaxed);
    }

    pub fn spawn<F>(&mut self, job: F) -> bool
    where
        F: FnOnce(Arc<AtomicBool>, mpsc::Sender<WorkerEvent>) + Send + 'static,
    {
        if self.running {
            return false;
        }
        self.cancel_flag.store(false, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        let flag = Arc::clone(&self.cancel_flag);
        self.rx = Some(rx);
        self.running = true;

        std::thread::spawn(move || {
            job(flag, tx);
        });
        true
    }

    pub fn poll(&mut self) -> Vec<WorkerEvent> {
        let mut events = Vec::new();
        if let Some(ref rx) = self.rx {
            while let Ok(ev) = rx.try_recv() {
                if matches!(
                    ev,
                    WorkerEvent::Finished { .. } | WorkerEvent::Cancelled | WorkerEvent::Error(_)
                ) {
                    self.running = false;
                }
                events.push(ev);
            }
        }
        if !self.running {
            self.rx = None;
        }
        events
    }
}
