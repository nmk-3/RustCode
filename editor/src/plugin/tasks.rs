//! 非同期の処理(プロセス、HTTP、ファイルの走査、タイマー、ダイアログの回答)の管理。
//!
//! 処理は別スレッドで行い、結果は `Completion` として UI スレッドに返す。UI スレッドは待たない。
//! プラグインを止めると、そのプラグインの処理はすべて中止される。
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::Value;

use super::PluginHost;
use super::api::HostError;

/// 1 つのプラグインが同時に持てる処理の数。
const MAX_PER_PLUGIN: usize = 64;
/// UI が受け取る前に溜められる結果の数。超えると処理側が待つ。
const QUEUE: usize = 1024;
/// 実行中のプロセスへ送る入力を、書き込めるまで溜められる数。
const INPUT_QUEUE: usize = 256;
/// 開いている本文だけを読み直す。
pub const RELOAD_DOCUMENTS: u8 = 1;
/// 一覧や git の表示も読み直す。
pub const RELOAD_EVERYTHING: u8 = 2;

pub type TaskId = u64;

/// 別スレッドから UI の描き直しを頼む。
pub type Waker = Arc<dyn Fn() + Send + Sync>;

#[derive(Debug)]
pub struct Completion {
    pub instance: u64,
    pub task: TaskId,
    pub result: Result<Value, HostError>,
    /// これが最後の結果。
    pub done: bool,
}

type Hook = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct Control {
    cancelled: AtomicBool,
    /// 終わったときに読み直す範囲(0 はなし)。
    reload: AtomicU8,
    /// 中止のときに呼ぶ(子プロセスを止めるなど)。
    hook: Mutex<Option<Hook>>,
}

impl Control {
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        let hook = self.hook.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(hook) = hook {
            hook();
        }
    }
}

/// 処理を行うスレッドが持つ、結果の送り口。
pub struct TaskSink {
    instance: u64,
    task: TaskId,
    sender: SyncSender<Completion>,
    waker: Waker,
    control: Arc<Control>,
    finished: bool,
}

impl TaskSink {
    pub fn cancelled(&self) -> bool {
        self.control.cancelled.load(Ordering::SeqCst)
    }

    pub fn task(&self) -> TaskId {
        self.task
    }

    /// 中止されたときの後始末を登録する。すでに中止されていれば、すぐに呼ぶ。
    pub fn on_cancel(&self, hook: impl FnOnce() + Send + 'static) {
        *self.control.hook.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(hook));
        if self.cancelled() {
            self.control.cancel();
        }
    }

    fn send(&self, result: Result<Value, HostError>, done: bool) -> bool {
        if self.cancelled() {
            return false;
        }
        let completion = Completion { instance: self.instance, task: self.task, result, done };
        let sent = self.sender.send(completion).is_ok();
        (self.waker)();
        sent
    }

    /// 途中の結果を送る。false なら中止されたので、処理を終える。
    pub fn progress(&self, data: Value) -> bool {
        self.send(Ok(data), false)
    }

    pub fn finish(mut self, result: Result<Value, HostError>) {
        self.finished = true;
        self.send(result, true);
    }

    /// この処理はディスクのファイルを変えるので、終わったら読み直す。
    pub fn changes_disk(&self, scope: u8) {
        self.control.reload.fetch_max(scope, Ordering::SeqCst);
    }
}

impl Drop for TaskSink {
    /// 結果を送らずに終わった(内部エラーなど)場合も、処理の枠を空ける。
    /// UI スレッドで破棄されることがあるので、待たない。
    fn drop(&mut self) {
        if self.finished || self.cancelled() {
            return;
        }
        let result = Err(HostError::failed(crate::tr!("The operation was interrupted")));
        let completion = Completion { instance: self.instance, task: self.task, result, done: true };
        match self.sender.try_send(completion) {
            Ok(()) => (self.waker)(),
            // 満杯のときは、別のスレッドで空きを待つ(捨てると、処理の枠が空かない)。
            Err(TrySendError::Full(completion)) => {
                let (sender, waker) = (self.sender.clone(), self.waker.clone());
                let _ = std::thread::Builder::new().name("plugin-task-end".into()).spawn(move || {
                    if sender.send(completion).is_ok() {
                        waker();
                    }
                });
            }
            Err(TrySendError::Disconnected(_)) => {}
        }
    }
}

pub struct Tasks {
    next: TaskId,
    sender: SyncSender<Completion>,
    receiver: Receiver<Completion>,
    pub waker: Waker,
    running: HashMap<TaskId, (u64, Arc<Control>)>,
    /// UI スレッドで決まった結果(ダイアログの回答など)。
    local: VecDeque<Completion>,
    /// `process.write` の送り先。
    inputs: HashMap<TaskId, SyncSender<Vec<u8>>>,
    /// まだアプリに伝えていない、読み直す範囲。
    reload: u8,
    /// 中止しても止められない処理の、生きているスレッドの数え札(読み込みごと)。
    permits: HashMap<u64, Arc<()>>,
}

impl Default for Tasks {
    fn default() -> Self {
        let (sender, receiver) = sync_channel(QUEUE);
        Self {
            next: 1,
            sender,
            receiver,
            waker: Arc::new(|| {}),
            running: HashMap::new(),
            local: VecDeque::new(),
            inputs: HashMap::new(),
            reload: 0,
            permits: HashMap::new(),
        }
    }
}

impl Tasks {
    /// Includes cancelled workers that have not yet returned. Official code
    /// replacement is deferred rather than racing unfinished plugin tasks.
    pub(super) fn has_background_work(&self) -> bool {
        self.permits.values().any(|permit| Arc::strong_count(permit) > 1)
    }

    fn register(&mut self, instance: u64) -> Result<(TaskId, Arc<Control>), HostError> {
        if self.running.values().filter(|t| t.0 == instance).count() >= MAX_PER_PLUGIN {
            return Err(HostError::limit(crate::tr!("Too many operations are running at once")));
        }
        let task = self.next;
        self.next += 1;
        let control = Arc::new(Control::default());
        self.running.insert(task, (instance, control.clone()));
        Ok((task, control))
    }

    /// 処理を登録する。結果は戻り値の送り口から送る。
    pub fn open(&mut self, instance: u64) -> Result<TaskSink, HostError> {
        let (task, control) = self.register(instance)?;
        let (sender, waker) = (self.sender.clone(), self.waker.clone());
        Ok(TaskSink { instance, task, sender, waker, control, finished: false })
    }

    /// 中止できない処理(HTTP など)のスレッドに持たせる札。中止すると同時実行の枠はすぐ空くので、
    /// 中止を繰り返して、スレッドを際限なく増やせないように、終わるまで数える。
    pub fn permit(&mut self, instance: u64) -> Result<Arc<()>, HostError> {
        let permit = self.permits.entry(instance).or_default();
        // 1 つは表の中のもの。
        if Arc::strong_count(permit) > MAX_PER_PLUGIN {
            return Err(HostError::limit(crate::tr!("Too many operations are running at once")));
        }
        Ok(permit.clone())
    }

    /// `work` を別スレッドで実行する。
    pub fn spawn(&mut self, instance: u64, work: impl FnOnce(TaskSink) + Send + 'static) -> Result<TaskId, HostError> {
        let sink = self.open(instance)?;
        let task = sink.task;
        // 作れなかった場合は `sink` が破棄されるが、登録を消すので結果は届かない。
        if let Err(e) = std::thread::Builder::new().name("plugin-task".into()).spawn(move || work(sink)) {
            self.running.remove(&task);
            return Err(HostError::io(crate::tr!("Cannot create a thread: {error}", error = e)));
        }
        Ok(task)
    }

    /// スレッドを使わない処理(ダイアログなど)。`resolve` で結果を決める。
    pub fn reserve(&mut self, instance: u64) -> Result<TaskId, HostError> {
        Ok(self.register(instance)?.0)
    }

    pub fn resolve(&mut self, task: TaskId, result: Result<Value, HostError>) {
        if let Some(&(instance, _)) = self.running.get(&task) {
            self.local.push_back(Completion { instance, task, result, done: true });
            (self.waker)();
        }
    }

    /// 自分の処理だけを中止できる。
    pub fn cancel(&mut self, instance: u64, task: TaskId) -> bool {
        if self.running.get(&task).is_some_and(|t| t.0 == instance)
            && let Some((_, control)) = self.running.remove(&task)
        {
            self.inputs.remove(&task);
            // 途中まで書き換えているかもしれない。
            self.reload = self.reload.max(control.reload.load(Ordering::SeqCst));
            control.cancel();
            return true;
        }
        false
    }

    /// `task` の入力の受け口を作る。処理を行う側が受け取る。
    pub fn open_input(&mut self, task: TaskId) -> Receiver<Vec<u8>> {
        let (sender, receiver) = sync_channel(INPUT_QUEUE);
        self.inputs.insert(task, sender);
        receiver
    }

    /// 自分の実行中の処理に入力を送る。`close` なら、そのあと入力を閉じる。待たない。
    pub fn write_input(&mut self, instance: u64, task: TaskId, data: Vec<u8>, close: bool) -> Result<(), HostError> {
        let gone = || HostError::failed(crate::tr!("There is no running process that can receive input"));
        if !self.running.get(&task).is_some_and(|t| t.0 == instance) {
            return Err(gone());
        }
        let sender = self.inputs.get(&task).ok_or_else(gone)?;
        if !data.is_empty() {
            match sender.try_send(data) {
                Ok(()) => {}
                Err(TrySendError::Full(_)) => {
                    return Err(HostError::limit(crate::tr!("The process is not reading its input, so nothing more can be sent")));
                }
                Err(TrySendError::Disconnected(_)) => return Err(gone()),
            }
        }
        if close {
            self.inputs.remove(&task);
        }
        Ok(())
    }

    pub fn cancel_instance(&mut self, instance: u64) {
        let inputs = &mut self.inputs;
        let reload = &mut self.reload;
        self.running.retain(|task, (owner, control)| {
            let keep = *owner != instance;
            if !keep {
                inputs.remove(task);
                // 途中まで書き換えているかもしれない。
                *reload = (*reload).max(control.reload.load(Ordering::SeqCst));
                control.cancel();
            }
            keep
        });
    }

    pub fn cancel_all(&mut self) {
        self.inputs.clear();
        self.running.drain().for_each(|(_, (_, control))| control.cancel());
    }

    #[cfg(test)]
    /// まだ終わっていない処理の数。
    pub fn running(&self) -> usize {
        self.running.len()
    }

    /// 次の結果。中止した処理のものは捨てる。
    pub fn next(&mut self) -> Option<Completion> {
        loop {
            let completion = self.local.pop_front().or_else(|| self.receiver.try_recv().ok())?;
            if !self.running.contains_key(&completion.task) {
                continue;
            }
            if completion.done
                && let Some((_, control)) = self.running.remove(&completion.task)
            {
                self.inputs.remove(&completion.task);
                self.reload = self.reload.max(control.reload.load(Ordering::SeqCst));
            }
            return Some(completion);
        }
    }
}

impl PluginHost {
    /// 非同期の処理がファイルを変えたかもしれないときの、読み直す範囲(0 はなし)。
    pub(crate) fn take_disk_changes(&mut self) -> u8 {
        std::mem::take(&mut self.services.borrow_mut().tasks.reload)
    }
}

impl Drop for Tasks {
    fn drop(&mut self) {
        self.cancel_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stopping_a_plugin_still_reports_disk_changes() {
        let mut tasks = Tasks::default();
        let sink = tasks.open(1).unwrap();
        sink.changes_disk(RELOAD_EVERYTHING);
        tasks.cancel_instance(1);
        assert_eq!(tasks.reload, RELOAD_EVERYTHING);
    }

    #[test]
    fn an_interrupted_task_is_reported_even_when_the_queue_is_full() {
        let mut tasks = Tasks::default();
        let busy = tasks.open(1).unwrap();
        for _ in 0..QUEUE {
            assert!(busy.progress(Value::Null));
        }
        drop(tasks.open(2).unwrap());
        let started = std::time::Instant::now();
        while tasks.running() > 1 {
            tasks.next();
            assert!(started.elapsed() < std::time::Duration::from_secs(10), "the slot was never freed");
        }
    }
}
