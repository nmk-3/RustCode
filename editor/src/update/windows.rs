//! インストーラー版だけで、GitHub の安定版を取得する。通信は描画スレッドで行わない。
#[path = "install.rs"]
mod install;
pub(crate) use install::selected_language as installer_language;
#[path = "release.rs"]
mod release;
#[cfg(test)]
#[path = "tests.rs"]
mod tests;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use eframe::egui;

use crate::i18n::{t, tf};
use install::{Installation, Ready};

const CURRENT: &str = env!("CARGO_PKG_VERSION");
const INTERVAL: Duration = Duration::from_secs(12 * 60 * 60);
const RETRY: Duration = Duration::from_secs(60 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Failure {
    Network,
    Invalid,
    Disk,
    Cancelled,
}

enum Message {
    Downloading(String),
    Finished(Result<Option<Ready>, Failure>),
}

struct Job {
    stop: Arc<AtomicBool>,
    inbox: mpsc::Receiver<Message>,
    manual: bool,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// テストの画面やポータブル版では既定のまま。通信も設定フォルダーへの書き込みもしない。
#[derive(Default)]
pub(crate) struct Updater {
    installation: Option<Installation>,
    notes: super::archive::Notes,
    job: Option<Job>,
    ready: Option<Ready>,
    next: Option<Instant>,
}

fn ready_notice(version: &str) -> String {
    tf(
        "RustCode {version} is ready. It will install when you close the last RustCode window.",
        &[("version", &version)],
    )
}

impl Updater {
    pub fn new() -> Self {
        let installation = Installation::detect();
        let notes = installation.as_ref().map_or_else(super::archive::Notes::default, Installation::release_notes);
        Self {
            installation,
            notes,
            next: Some(Instant::now() + Duration::from_secs(5)),
            ..Self::default()
        }
    }

    pub fn changelog(&self) -> Option<&str> {
        self.notes.body()
    }

    pub fn acknowledge_changelog(&mut self) -> bool {
        self.notes.acknowledge()
    }

    fn cancel(&mut self) {
        self.job = None;
        self.ready = None;
        self.next = None;
    }

    fn start(&mut self, ctx: &egui::Context, manual: bool) -> Result<(), Failure> {
        let installation = self.installation.as_ref().ok_or(Failure::Disk)?;
        let cache = installation.cache.clone();
        let worker_lease = installation.worker_lease()?;
        let (sender, inbox) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = stop.clone();
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("rustcode-update".into())
            .spawn(move || {
                let result = release::latest(CURRENT).and_then(|release| {
                    let Some(release) = release else { return Ok(None) };
                    if cancelled.load(Ordering::Relaxed) {
                        return Err(Failure::Cancelled);
                    }
                    install::prepare(&cache, &release, &cancelled, || {
                        let _ = sender.send(Message::Downloading(release.version.clone()));
                        ctx.request_repaint();
                        Ok(release::download(&release)?.into_reader())
                    })
                    .map(Some)
                });
                drop(worker_lease);
                let _ = sender.send(Message::Finished(result));
                ctx.request_repaint();
            })
            .map_err(|_| Failure::Disk)?;
        self.job = Some(Job { stop, inbox, manual });
        self.next = None;
        Ok(())
    }

    /// 手動確認でも、設定を無視してダウンロードしたりインストールしたりしない。
    pub fn check_now(&mut self, ctx: &egui::Context, enabled: bool) -> String {
        if self.installation.is_none() {
            return t("Automatic updates require the installed version of RustCode.").into_owned();
        }
        if !enabled {
            return t("Turn on Automatic Updates in Settings to check for updates.").into_owned();
        }
        if let Some(ready) = &self.ready {
            return ready_notice(&ready.version);
        }
        if let Some(job) = &mut self.job {
            job.manual = true;
        } else if self.start(ctx, true).is_err() {
            return t("Could not check for updates. Try again later.").into_owned();
        }
        t("Checking for updates…").into_owned()
    }

    /// 待機中はタイマーか受信時の再描画だけで起きる。
    pub fn poll(&mut self, ctx: &egui::Context, enabled: bool) -> Option<String> {
        if !enabled {
            self.cancel();
            return None;
        }
        self.installation.as_ref()?;
        if self.ready.is_some() {
            return None;
        }
        if self.job.is_none() {
            let now = Instant::now();
            if let Some(next) = self.next
                && next > now
            {
                ctx.request_repaint_after(next - now);
                return None;
            }
            if self.start(ctx, false).is_err() {
                self.schedule(ctx, RETRY);
            }
            return None;
        }
        let job = self.job.as_ref()?;
        let manual = job.manual;
        let result = match job.inbox.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => Err(Failure::Network),
            Ok(Message::Downloading(version)) => {
                ctx.request_repaint();
                return Some(tf("Downloading RustCode {version}…", &[("version", &version)]));
            }
            Ok(Message::Finished(result)) => result,
        };
        self.job = None;
        match result {
            Ok(Some(ready)) => {
                let message = ready_notice(&ready.version);
                self.ready = Some(ready);
                Some(message)
            }
            Ok(None) => {
                self.schedule(ctx, INTERVAL);
                manual.then(|| t("RustCode is up to date.").into_owned())
            }
            Err(e) => {
                self.schedule(ctx, RETRY);
                match e {
                    Failure::Cancelled => None,
                    Failure::Network if !manual => None,
                    Failure::Network => Some(t("Could not check for updates. Try again later.").into_owned()),
                    Failure::Invalid => Some(t("Could not verify the update. Nothing was installed.").into_owned()),
                    Failure::Disk => {
                        Some(t("Could not save the update. Check your disk space and permissions.").into_owned())
                    }
                }
            }
        }
    }

    fn schedule(&mut self, ctx: &egui::Context, delay: Duration) {
        self.next = Some(Instant::now() + delay);
        ctx.request_repaint_after(delay);
    }

    /// 終了が確定してからだけ呼ぶ。編集中や終了確認のキャンセル時には何もしない。
    pub fn on_exit(&mut self, enabled: bool) {
        if enabled
            && !std::thread::panicking()
            && let Some(installation) = self.installation.take()
        {
            // 最後の描画と終了の間に受け取り済みの結果も拾う。通信の完了は待たない。
            let pending = self.ready.take().or_else(|| {
                self.job.as_ref()?.inbox.try_iter().find_map(|message| match message {
                    Message::Finished(Ok(Some(ready))) => Some(ready),
                    _ => None,
                })
            });
            if let Some(ready) = pending {
                installation.apply(ready);
            }
        }
        self.cancel();
    }
}
