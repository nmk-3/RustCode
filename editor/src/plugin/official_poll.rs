//! Poll only the currently used, verified official data-only language pack.
//! Fetch work never touches the installed plugin or app data.
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use eframe::egui;

use super::{
    official_packs::{self, Target},
    official_release::{self, Offer},
};

const START_DELAY: Duration = Duration::from_secs(5);
const INTERVAL: Duration = Duration::from_secs(12 * 60 * 60);

pub(super) struct Ready {
    pub(super) target: Target,
    pub(super) offer: Offer,
    pub(super) text: String,
}

struct Job {
    stop: Arc<AtomicBool>,
    inbox: mpsc::Receiver<Result<Option<Ready>, official_release::Failure>>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
pub(super) struct Updater {
    active: bool,
    selected: Option<Target>,
    dirty: bool,
    revision: u64,
    next: Option<Instant>,
    job: Option<Job>,
}

impl Updater {
    pub(super) fn activate(&mut self) {
        self.active = true;
        self.dirty = true;
    }

    pub(super) fn refresh_selection(&mut self) {
        self.dirty = true;
    }

    pub(super) fn check_now(&mut self) {
        if self.active {
            self.next = Some(Instant::now());
        }
    }

    fn cancel_pending(&mut self) {
        // Keep the channel until its worker has actually exited. Repeatedly
        // switching the update setting cannot create an unlimited worker pool.
        if let Some(job) = &self.job {
            job.stop.store(true, Ordering::Relaxed);
        }
    }

    pub(super) fn poll(
        &mut self,
        ctx: &egui::Context,
        enabled: bool,
        targets: &[Target],
        data: &Path,
    ) -> Option<Ready> {
        if !self.active {
            return None;
        }
        let now = Instant::now();
        let revision = crate::i18n::revision();
        if self.dirty || self.revision != revision {
            self.dirty = false;
            self.revision = revision;
            let locale = crate::i18n::effective_language();
            let selected = targets
                .iter()
                .find(|target| target.locale.eq_ignore_ascii_case(&locale))
                .cloned();
            if selected != self.selected {
                self.cancel_pending();
                self.selected = selected;
                self.next = Some(now + START_DELAY);
            }
        }
        if !enabled || self.selected.is_none() {
            self.cancel_pending();
            self.next = None;
        }
        if let Some(job) = &self.job {
            match job.inbox.try_recv() {
                Ok(result) => {
                    let cancelled = job.stop.load(Ordering::Relaxed);
                    self.job = None;
                    if enabled && !cancelled {
                        self.next = Some(now + INTERVAL);
                        if let Ok(Some(ready)) = result
                            && self.selected.as_ref() == Some(&ready.target)
                        {
                            // Schedule the next check even if persistence fails.
                            ctx.request_repaint_after(INTERVAL);
                            return Some(ready);
                        }
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    let cancelled = job.stop.load(Ordering::Relaxed);
                    self.job = None;
                    if enabled && !cancelled {
                        self.next = Some(now + INTERVAL);
                    }
                }
                Err(mpsc::TryRecvError::Empty) => return None,
            }
        }
        if !enabled || self.selected.is_none() {
            return None;
        }
        let next = *self.next.get_or_insert(now + START_DELAY);
        if next > now {
            ctx.request_repaint_after(next.saturating_duration_since(now));
            return None;
        }
        self.next = Some(now + INTERVAL);
        let target = self.selected.clone()?;
        let data = data.to_path_buf();
        let (sender, inbox) = mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = stop.clone();
        let repaint = ctx.clone();
        let worker = std::thread::Builder::new()
            .name("rustcode-official-pack-update".into())
            .spawn(move || {
                let result = (|| {
                    if cancelled.load(Ordering::Relaxed) {
                        return Err(official_release::Failure::Cancelled);
                    }
                    if !official_packs::is_current(&target) {
                        return Ok(None);
                    }
                    let current = official_packs::current_version(&data, &target);
                    let Some(offer) = official_release::latest(target.id, &current, &cancelled)? else {
                        return Ok(None);
                    };
                    if !official_packs::is_current(&target) {
                        return Ok(None);
                    }
                    let text = official_release::fetch(&offer, &cancelled)?;
                    Ok(Some(Ready {
                        target,
                        offer,
                        text,
                    }))
                })();
                let _ = sender.send(result);
                repaint.request_repaint();
            });
        if worker.is_ok() {
            self.job = Some(Job { stop, inbox });
        } else {
            ctx.request_repaint_after(INTERVAL);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inactive_updater_never_schedules_network_work() {
        let ctx = egui::Context::default();
        let mut updater = Updater::default();
        updater.check_now();
        assert!(updater.poll(&ctx, true, &[], Path::new(".")).is_none());
        assert!(updater.next.is_none() && updater.job.is_none());
    }

    #[test]
    fn cancellation_keeps_worker_until_it_drains() {
        let ctx = egui::Context::default();
        let mut updater = Updater::default();
        updater.activate();
        let (sender, inbox) = mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        updater.job = Some(Job {
            stop: stop.clone(),
            inbox,
        });
        assert!(updater.poll(&ctx, false, &[], Path::new(".")).is_none());
        assert!(stop.load(Ordering::Relaxed) && updater.job.is_some());
        sender.send(Ok(None)).unwrap();
        assert!(updater.poll(&ctx, false, &[], Path::new(".")).is_none());
        assert!(updater.job.is_none() && updater.next.is_none());
    }
}
