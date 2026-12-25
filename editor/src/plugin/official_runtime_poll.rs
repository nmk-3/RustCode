//! One bounded verification worker and one immutable user-confirmable offer.
//! No network work unless an installed plugin has an official receipt marker.
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use super::official_bundle_release::{self, Ready};
use eframe::egui;

const START_DELAY: Duration = Duration::from_secs(8);
const INTERVAL: Duration = Duration::from_secs(12 * 60 * 60);
const BETWEEN_PLUGINS: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Candidate {
    pub(super) dir: PathBuf,
    pub(super) id: String,
    pub(super) version: String,
}

struct Job {
    stop: Arc<AtomicBool>,
    inbox: mpsc::Receiver<Option<Ready>>,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
pub(super) struct Updater {
    active: bool,
    candidates: Vec<Candidate>,
    next: Option<Instant>,
    cursor: usize,
    job: Option<Job>,
    pub(super) pending: Option<Ready>,
    pub(super) generation: u64,
}

impl Updater {
    pub(super) fn activate(&mut self) {
        self.active = true;
    }
    fn cancel(&mut self) {
        if let Some(job) = &self.job {
            job.stop.store(true, Ordering::Relaxed);
        }
        self.pending = None;
    }
    pub(super) fn replace_candidates(&mut self, candidates: Vec<Candidate>) {
        if self.candidates != candidates {
            self.cancel();
            self.candidates = candidates;
            self.cursor = 0;
            self.next = None;
        }
    }
    pub(super) fn check_now(&mut self) {
        if self.active {
            self.cursor = 0;
            self.next = Some(Instant::now());
        }
    }
    pub(super) fn poll(&mut self, ctx: &egui::Context, enabled: bool) {
        if !self.active {
            return;
        }
        let now = Instant::now();
        if !enabled || self.candidates.is_empty() {
            self.cancel();
            self.cursor = 0;
            self.next = None;
        }
        if let Some(job) = &self.job {
            match job.inbox.try_recv() {
                Ok(result) => {
                    let cancelled = job.stop.load(Ordering::Relaxed);
                    self.job = None;
                    if enabled && !cancelled && result.is_some() {
                        self.generation = self.generation.wrapping_add(1);
                        self.pending = result;
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.job = None;
                }
                Err(mpsc::TryRecvError::Empty) => return,
            }
        }
        if !enabled || self.candidates.is_empty() || self.pending.is_some() {
            return;
        }
        let next = *self.next.get_or_insert(now + START_DELAY);
        if now < next {
            ctx.request_repaint_after(next.saturating_duration_since(now));
            return;
        }
        let candidate = self.candidates[self.cursor].clone();
        self.cursor += 1;
        let delay = if self.cursor == self.candidates.len() {
            self.cursor = 0;
            INTERVAL
        } else {
            BETWEEN_PLUGINS
        };
        self.next = Some(now + delay);
        let (sender, inbox) = mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = stop.clone();
        let repaint = ctx.clone();
        let worker = std::thread::Builder::new()
            .name("rustcode-official-plugin-update".into())
            .spawn(move || {
                let result = official_bundle_release::check(
                    &candidate.dir,
                    &candidate.id,
                    &candidate.version,
                    &cancelled,
                )
                .ok()
                .flatten();
                let _ = sender.send(result);
                repaint.request_repaint();
            });
        if worker.is_ok() {
            self.job = Some(Job { stop, inbox });
        } else {
            ctx.request_repaint_after(delay);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn disabled_and_empty_updater_does_not_spawn() {
        let ctx = egui::Context::default();
        let mut updater = Updater::default();
        updater.activate();
        updater.poll(&ctx, true);
        assert!(updater.job.is_none());
        updater.replace_candidates(vec![Candidate {
            dir: PathBuf::from("fixture"),
            id: "fixture".into(),
            version: "1.0.0".into(),
        }]);
        updater.poll(&ctx, false);
        assert!(updater.job.is_none());
        assert!(updater.next.is_none());
    }
}
