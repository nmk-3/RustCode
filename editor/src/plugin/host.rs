//! プラグインの呼び出しと、非同期の結果や依頼の受け渡し。
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::api::{CallCx, HostCall, HostError, Origin, Outcome, dispatch};
use super::contrib::{UiEvent, UiEventKind};
use super::log::{push_log, push_plugin_log};
use super::runtime::{Invocation, Message};
use super::state::CallState;
use super::tasks::Completion;
use super::{EditorContext, Plugin, PluginEffect, PluginEvent, PluginHost};

/// 実行時間の上限。UI スレッドで動くので短くする。
const COMMAND_TIME_LIMIT: Duration = Duration::from_secs(2);
const EVENT_TIME_LIMIT: Duration = Duration::from_millis(500);
const CHANGE_TIME_LIMIT: Duration = Duration::from_millis(300);
/// on_change がこの回数続けて失敗したら、呼ぶのをやめる。
const MAX_CHANGE_FAILURES: u32 = 3;
/// on_change がこれより長くかかったら、失敗と同じに数える。
const SLOW_CHANGE: Duration = Duration::from_millis(150);
/// 非同期の結果を受け取る関数がこの回数続けて失敗したら、そのプラグインの非同期の処理を止める。
const MAX_ASYNC_FAILURES: u32 = 3;
/// 非同期の結果を受け取る関数の実行時間の上限。結果は毎フレーム届くので、コマンドより短くする
/// (タイマーのたびに 2 秒止まると、画面がほとんど動かなくなる)。
const ASYNC_TIME_LIMIT: Duration = Duration::from_millis(500);
/// 非同期の結果を受け取る関数がこれより長くかかったら、失敗と同じに数える(エラーにならなくても止める)。
const SLOW_ASYNC: Duration = Duration::from_millis(250);
/// 依頼を探すときに、1 つのプラグインから続けて読むログの数。
const MAX_POLLED_LOGS: usize = 100;

/// 非同期に届いて、順に処理するもの。
pub(crate) enum Delivery {
    Completion(Completion),
    Request { instance: u64, request: u64, method: String, params: Value },
}

impl Plugin {
    fn handles(&self, event: PluginEvent) -> bool {
        if event == PluginEvent::Change && self.change_failures >= MAX_CHANGE_FAILURES {
            return false;
        }
        self.runtime.as_ref().is_some_and(|r| r.handles(event))
    }
}

impl PluginHost {
    #[cfg(test)]
    pub fn run_command(&mut self, id: &str, ctx: &EditorContext) -> Vec<PluginEffect> {
        self.run_command_with(id, Value::Null, ctx)
    }

    /// `arg` はスクリプトの `command_arg()` で読める。
    pub fn run_command_with(&mut self, id: &str, arg: Value, ctx: &EditorContext) -> Vec<PluginEffect> {
        self.check_active_permissions();
        let found = self.plugins.iter_mut().find_map(|p| {
            let command = p.commands.iter().find(|c| c.id == id)?;
            let (name, function) = (command.name.clone(), command.function.clone());
            Some((p, name, function))
        });
        let Some((plugin, name, function)) = found else {
            return vec![PluginEffect::Notify(crate::tr!("Plugin command not found: {id}", id = id))];
        };
        if plugin.awaiting_approval() {
            return vec![PluginEffect::RequestPermission(plugin.id.clone())];
        }
        let Some(runtime) = &mut plugin.runtime else {
            let reason = plugin.error.clone().or_else(|| plugin.runtime_error.clone())
                .unwrap_or_else(|| crate::tr!("There is no code to run").into_owned());
            return vec![PluginEffect::Notify(format!("[{}] {reason}", plugin.id))];
        };
        let mut call = CallState::new(ctx);
        call.restrict_for(&plugin.info.permissions);
        let invocation = Invocation::Command { id: &name, function: &function, arg };
        let effects = match runtime.invoke(invocation, &mut call, COMMAND_TIME_LIMIT) {
            Ok(()) => {
                plugin.runtime_error = None;
                call.finish()
            }
            Err(e) => {
                let message = format!("[{}] {e}", plugin.id);
                push_plugin_log(&self.services.borrow().log, &plugin.id, &e);
                plugin.runtime_error = Some(e);
                vec![PluginEffect::Notify(message)]
            }
        };
        self.drain_log();
        effects
    }

    #[cfg(test)]
    pub fn emit(&mut self, event: PluginEvent, ctx: &EditorContext) -> Vec<PluginEffect> {
        self.emit_with(event, &Value::Null, ctx, false)
    }

    /// `from_plugin` は、プラグインの操作が原因で起きたイベント。
    pub fn emit_with(
        &mut self,
        event: PluginEvent,
        payload: &Value,
        ctx: &EditorContext,
        from_plugin: bool,
    ) -> Vec<PluginEffect> {
        self.check_active_permissions();
        let target = |p: &Plugin| {
            // 別プロセスは非同期に保存を頼むので、呼び出しの段数では繰り返しを止められない。
            let loops = from_plugin
                && event == PluginEvent::Save
                && p.runtime.as_ref().is_some_and(|r| r.is_remote());
            p.handles(event) && !loops
        };
        if !self.plugins.iter().any(&target) {
            return Vec::new();
        }
        let limit = if event == PluginEvent::Change { CHANGE_TIME_LIMIT } else { EVENT_TIME_LIMIT };
        // 状態は全プラグインで引き継ぎ、後のプラグインが前の編集を打ち消さないようにする。
        let mut call = CallState::new(ctx);
        call.saving = event == PluginEvent::Save;
        let mut notices = Vec::new();
        for plugin in self.plugins.iter_mut().filter(|p| target(p)) {
            let Some(runtime) = &mut plugin.runtime else { continue };
            call.restrict_for(&plugin.info.permissions);
            // 前のプラグインがファイルを切り替えたあとの失敗は、このプラグインのせいにしない。
            let switched = call.switched();
            let started = Instant::now();
            let result = runtime.invoke(Invocation::Event { event, payload }, &mut call, limit);
            // 入力のたびに UI を止める遅い処理は、エラーでなくても失敗と同じに数える。
            let slow = event == PluginEvent::Change && started.elapsed() > SLOW_CHANGE;
            let failed = (result.is_err() && !switched) || slow;
            if let Err(e) = result {
                push_plugin_log(&self.services.borrow().log, &plugin.id, &e);
                if !switched {
                    plugin.runtime_error = Some(e);
                }
            }
            if event == PluginEvent::Change {
                if !failed {
                    plugin.change_failures = 0;
                    continue;
                }
                plugin.change_failures += 1;
                if plugin.change_failures >= MAX_CHANGE_FAILURES {
                    let message = crate::tr!("[{id}] Stopped because on_change kept failing or running slowly. Reload to resume", id = plugin.id);
                    push_log(&self.services.borrow().log, &message);
                    notices.push(PluginEffect::Notify(message));
                }
            }
        }
        self.drain_log();
        let mut effects = if event == PluginEvent::Change { call.finish_change() } else { call.finish() };
        effects.extend(notices);
        effects
    }

    /// このイベントを受け取るプラグインがあるか。
    pub fn wants(&self, event: PluginEvent) -> bool {
        self.plugins.iter().any(|p| p.handles(event))
    }

    /// `PluginEvent::Change` を処理するプラグインがあるか。
    pub fn wants_change_events(&self) -> bool {
        self.wants(PluginEvent::Change)
    }

    /// 1 つのプラグインだけを呼ぶ。
    fn invoke_one(
        &mut self,
        index: usize,
        invocation: Invocation,
        ctx: &EditorContext,
    ) -> Vec<PluginEffect> {
        let plugin = &mut self.plugins[index];
        let Some(runtime) = &mut plugin.runtime else { return Vec::new() };
        let asynchronous = matches!(invocation, Invocation::Completion { .. });
        let mut call = CallState::new(ctx);
        call.restrict_for(&plugin.info.permissions);
        let limit = if asynchronous { ASYNC_TIME_LIMIT } else { COMMAND_TIME_LIMIT };
        let started = Instant::now();
        let result = runtime.invoke(invocation, &mut call, limit);
        // タイマーなどの結果を受け取る関数が、失敗や遅さを続けると、そのたびに UI が止まる。
        // 遅いだけではエラーにならないので、時間も見る(on_change と同じ考え方)。
        let failed = result.is_err();
        let slow = asynchronous && !failed && started.elapsed() > SLOW_ASYNC;
        let mut effects = match result {
            Ok(()) => {
                // 画面の操作などの成功で、非同期の失敗の数を戻さない。
                if asynchronous && !slow {
                    plugin.async_failures = 0;
                }
                call.finish()
            }
            Err(e) => {
                let message = format!("[{}] {e}", plugin.id);
                push_plugin_log(&self.services.borrow().log, &plugin.id, &e);
                plugin.runtime_error = Some(e);
                vec![PluginEffect::Notify(message)]
            }
        };
        if asynchronous && (failed || slow) {
            plugin.async_failures += 1;
            if plugin.async_failures >= MAX_ASYNC_FAILURES {
                plugin.async_failures = 0;
                let instance = plugin.info.instance;
                let message = if slow {
                    crate::tr!("[{id}] Stopped async work because the callback function is too slow", id = plugin.id)
                } else {
                    crate::tr!("[{id}] Stopped async work because the callback function kept failing", id = plugin.id)
                };
                push_log(&self.services.borrow().log, &message);
                let mut services = self.services.borrow_mut();
                services.tasks.cancel_instance(instance);
                services.dialogs.retain(|d| d.instance != instance);
                drop(services);
                effects.push(PluginEffect::Notify(message));
            }
        }
        self.drain_log();
        effects
    }

    /// 1 つのプラグインにイベントを送る(承認した直後の on_startup や、設定の変更)。
    pub(super) fn emit_to(
        &mut self,
        id: &str,
        event: PluginEvent,
        payload: &Value,
        ctx: &EditorContext,
    ) -> Vec<PluginEffect> {
        self.check_active_permissions();
        match self.plugins.iter().position(|p| p.id == id && p.handles(event)) {
            Some(index) => self.invoke_one(index, Invocation::Event { event, payload }, ctx),
            None => Vec::new(),
        }
    }

    /// 画面の操作。入力値を覚え、部品の `command` か `on_ui` を呼ぶ。
    pub fn ui_event(&mut self, event: UiEvent, ctx: &EditorContext) -> Vec<PluginEffect> {
        self.check_active_permissions();
        let Some(index) = self.plugins.iter().position(|p| p.id == event.plugin) else { return Vec::new() };
        if event.kind == UiEventKind::Change
            && let Some(view) = self.plugins[index].state.borrow_mut().views.get_mut(&event.view)
        {
            view.values.insert(event.widget.clone(), event.value.clone());
        }
        let Some(command) = event.command.clone() else {
            return self.invoke_one(index, Invocation::Ui(&event), ctx);
        };
        if self.plugins[index].info.own_command(&command).is_none() {
            return Vec::new();
        }
        // ボタンは arg をそのまま渡す。ほかの部品は、何が起きたかも渡す。
        let arg = if event.kind == UiEventKind::Click {
            event.arg.clone()
        } else {
            json!({
                "view": event.view, "widget": event.widget, "kind": event.kind,
                "value": event.value, "arg": event.arg,
            })
        };
        self.run_command_with(&command, arg, ctx)
    }

    /// 非同期に届いたものを 1 つ取り出す。待たない。
    pub(crate) fn next_delivery(&mut self) -> Option<Delivery> {
        // 結果が届き続けても外部プロセスの依頼と終了が後回しにならないように、交互に先に調べる。
        self.requests_first = !self.requests_first;
        if self.requests_first {
            self.next_request().or_else(|| self.next_completion())
        } else {
            self.next_completion().or_else(|| self.next_request())
        }
    }

    fn next_completion(&mut self) -> Option<Delivery> {
        self.services.borrow_mut().tasks.next().map(Delivery::Completion)
    }

    /// 外部プロセスのログと終了を処理して、依頼があれば 1 つ返す。
    fn next_request(&mut self) -> Option<Delivery> {
        let mut found = None;
        let mut exited = Vec::new();
        let count = self.plugins.len();
        // 依頼の多いプラグインが、ほかを待たせ続けないように順に回る。
        let first = self.poll_cursor;
        for index in (0..count).map(|i| (first + i) % count) {
            let plugin = &mut self.plugins[index];
            let Some(runtime) = &mut plugin.runtime else { continue };
            for _ in 0..MAX_POLLED_LOGS {
                match runtime.poll() {
                    Some(Message::Log(line)) => {
                        push_plugin_log(&self.services.borrow().log, &plugin.id, &line);
                    }
                    Some(Message::Exited(reason)) => {
                        exited.push((index, reason));
                        break;
                    }
                    Some(Message::Request { request, method, params }) => {
                        let instance = plugin.info.instance;
                        found = Some(Delivery::Request { instance, request, method, params });
                        self.poll_cursor = index + 1;
                        break;
                    }
                    None => break,
                }
            }
            if found.is_some() {
                break;
            }
        }
        for (index, reason) in exited {
            self.stop(index);
            let plugin = &mut self.plugins[index];
            push_plugin_log(&self.services.borrow().log, &plugin.id, &reason);
            plugin.runtime_error = Some(reason);
        }
        self.drain_log();
        found
    }

    pub(crate) fn deliver(&mut self, delivery: Delivery, ctx: &EditorContext) -> Vec<PluginEffect> {
        match delivery {
            Delivery::Completion(Completion { instance, task, result, done }) => {
                let Some(index) = self.plugins.iter().position(|p| p.info.instance == instance) else {
                    return Vec::new();
                };
                self.invoke_one(index, Invocation::Completion { task, result: &result, done }, ctx)
            }
            Delivery::Request { instance, request, method, params } => {
                let Some(index) = self.plugins.iter().position(|p| p.info.instance == instance) else {
                    return Vec::new();
                };
                let mut call = CallState::new(ctx);
                call.restrict_for(&self.plugins[index].info.permissions);
                call.begin_call();
                // 本体の不具合で panic しても、アプリ全体を落とさず、この依頼の失敗にする(借りていた RefCell は戻る)。
                let mut cancel = None;
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    HostCall::parse(&method, params).and_then(|call_| {
                        if let HostCall::TaskCancel { task } = &call_ {
                            cancel = Some(*task);
                        }
                        self.request(index, &mut call, call_)
                    })
                }))
                .unwrap_or_else(|_| Err(HostError::failed(crate::tr!("An internal error occurred while handling the request"))));
                // 失敗した依頼の操作は捨てる。
                let effects = if result.is_ok() { call.finish() } else { Vec::new() };
                if let Some(runtime) = &mut self.plugins[index].runtime {
                    if let Some(task) = cancel.filter(|_| matches!(result, Ok(Outcome::Ready(Value::Bool(true))))) {
                        runtime.forget(task);
                    }
                    runtime.reply(request, result);
                }
                self.drain_log();
                effects
            }
        }
    }

    /// 外部プロセスからの依頼を実行する。
    pub(super) fn request(
        &mut self,
        index: usize,
        call: &mut CallState,
        request: HostCall,
    ) -> Result<Outcome, HostError> {
        let plugin = &mut self.plugins[index];
        let mut cx = CallCx {
            info: &plugin.info,
            state: &mut plugin.state.borrow_mut(),
            call,
            services: &mut self.services.borrow_mut(),
            origin: Origin::Async,
        };
        dispatch(&mut cx, request)
    }
}
