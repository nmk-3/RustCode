//! プラグイン 1 個ぶんの Rhai エンジン(担当: host API)。
//!
//! `eval` は無効で、命令数・再帰・データ量・実行時間に上限がある。
//! ファイル・プロセス・ネットワークなどの関数は `io`、文字列や JSON の補助は `text`、
//! `import` の解決は `modules` にある。どれも依頼は `api::dispatch` に渡すだけで、権限もそこで確認する。
/// 関数を 1 つ登録する。本体では `?` で失敗にできる。
macro_rules! bind {
    ($engine:expr, $shared:expr, $name:literal, |$s:ident $(, $arg:ident : $ty:ty)*| -> $ret:ty { $($body:tt)* }) => {{
        let $s = $shared.clone();
        $engine.register_fn($name, move |$($arg: $ty),*| -> ScriptResult<$ret> { $($body)* });
    }};
}

mod bindings;
mod convert;
mod io;
mod modules;
mod text;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::time::{Duration, Instant};

use rhai::{AST, CallFnOptions, Dynamic, Engine, EvalAltResult, INT, Module, Scope};
use serde_json::{Value, json};

use self::convert::from_json;
use super::{Invocation, Runtime};
use crate::plugin::PluginEvent;
use crate::plugin::api::{
    CallCx, HostCall, HostError, Origin, Outcome, PluginInfo, SharedServices, SharedState, dispatch,
};
use crate::plugin::log::{LogSink, clip};
use crate::plugin::memory;
use crate::plugin::state::CallState;
use crate::plugin::tasks::TaskId;

const MAX_OPERATIONS: u64 = 20_000_000;
/// 1 回の呼び出しで増やせるプロセスのメモリ。超えたら中断する(確保に失敗するとアプリが終了するため)。
const MAX_MEMORY_GROWTH: usize = 512 * 1024 * 1024;
const MEMORY_CHECK_INTERVAL: Duration = Duration::from_millis(5);
const MAX_STRING: usize = 32 * 1024 * 1024;
const MAX_ARRAY: usize = 4_000_000;
const MAX_MAP: usize = 100_000;
const MAX_CALL_LEVELS: usize = if cfg!(debug_assertions) { 12 } else { 48 };

type ScriptResult<T> = Result<T, Box<EvalAltResult>>;

fn fail<T>(message: impl Into<String>) -> ScriptResult<T> {
    Err(message.into().into())
}

/// エンジンに登録した関数と、実行する側が共有するもの。
pub(crate) struct Shared {
    pub info: Rc<PluginInfo>,
    pub state: SharedState,
    pub services: SharedServices,
    pub log: LogSink,
    /// 呼び出し中だけ Some。
    call: RefCell<Option<CallState>>,
    origin: Cell<Origin>,
    /// パネルのボタンなどから渡された引数。
    arg: RefCell<Dynamic>,
    /// 非同期の処理の結果を受け取る関数の名前。
    callbacks: RefCell<HashMap<TaskId, String>>,
    /// スクリプトにある関数の名前(コールバックの確認に使う)。
    functions: RefCell<HashSet<String>>,
}

impl Shared {
    /// 呼び出し中の状態を読み書きする。
    fn with_call<T>(&self, f: impl FnOnce(&mut CallState) -> Result<T, &'static str>) -> ScriptResult<T> {
        match self.call.borrow_mut().as_mut() {
            Some(call) => f(call).or_else(fail),
            None => fail(crate::tr!("This function can only be used inside a command or an event")),
        }
    }

    /// アプリへの依頼。権限の確認は `dispatch` が行う。
    fn host(&self, request: HostCall) -> ScriptResult<Outcome> {
        let mut call = self.call.borrow_mut();
        let Some(call) = call.as_mut() else { return fail(crate::tr!("This function can only be used inside a command or an event")) };
        let mut cx = CallCx {
            info: &self.info,
            state: &mut self.state.borrow_mut(),
            call,
            services: &mut self.services.borrow_mut(),
            origin: self.origin.get(),
        };
        dispatch(&mut cx, request).or_else(|e| fail(e.message))
    }

    /// すぐに結果が返る依頼。
    fn request(&self, request: HostCall) -> ScriptResult<Value> {
        match self.host(request)? {
            Outcome::Ready(value) => Ok(value),
            Outcome::Pending(_) | Outcome::Stream(_) => fail(crate::tr!("This request needs a callback function to receive the result")),
        }
    }

    /// 止めた処理の、結果を受け取る関数の記録を捨てる。
    fn forget(&self, task: TaskId) {
        self.callbacks.borrow_mut().remove(&task);
    }

    /// 非同期の依頼。結果は `callback` という関数に届く。task 番号を返す。
    fn later(&self, request: HostCall, callback: &str) -> ScriptResult<INT> {
        // 依頼を出す前に確かめる(処理だけが始まって、結果の行き先がない状態にしない)。
        if !self.functions.borrow().contains(callback) {
            return fail(crate::tr!("The callback function {callback}(result) is not in the script (pass the function name as a string)", callback = callback));
        }
        match self.host(request)? {
            Outcome::Pending(task) | Outcome::Stream(task) => {
                self.callbacks.borrow_mut().insert(task, callback.to_owned());
                Ok(task as INT)
            }
            Outcome::Ready(_) => fail(crate::tr!("This request is not asynchronous")),
        }
    }
}

pub(crate) struct Script {
    engine: Engine,
    ast: AST,
    /// 関数の外に書かれていて、関数から読めない変数の名前 → 説明(エラーに添える)。
    hidden_globals: HashMap<String, &'static str>,
    pub shared: Rc<Shared>,
    limits: Rc<Cell<Limits>>,
}

/// 実行中の呼び出しの上限。
#[derive(Clone, Copy)]
struct Limits {
    deadline: Instant,
    memory: usize,
    next_memory_check: Instant,
    // Module resolution shares these budgets across all imported ASTs in this invocation.
    module_attempts: usize,
    module_bytes: usize,
}

impl Limits {
    fn new(time: Duration) -> Result<Self, String> {
        let now = Instant::now();
        let memory = memory::committed().and_then(|base| base.checked_add(MAX_MEMORY_GROWTH))
            .ok_or_else(|| crate::tr!("Cannot measure process memory").into_owned())?;
        Ok(Self { deadline: now + time, memory, next_memory_check: now, module_attempts: 0, module_bytes: 0 })
    }
}

/// エラーを日本語の 1 行にする。
fn describe(mut error: Box<EvalAltResult>) -> String {
    let position = error.take_position();
    let mut message = match &*error {
        EvalAltResult::ErrorTerminated(reason, _) if reason.to_string() == "memory" => {
            crate::tr!("Stopped because it used too much memory").into_owned()
        }
        EvalAltResult::ErrorTerminated(reason, _) if reason.to_string() == "memory-unavailable" => {
            crate::tr!("Cannot measure process memory").into_owned()
        }
        EvalAltResult::ErrorTerminated(..) => crate::tr!("Stopped because it exceeded the time limit").into_owned(),
        EvalAltResult::ErrorTooManyOperations(..) => crate::tr!("Stopped because it exceeded the instruction limit").into_owned(),
        EvalAltResult::ErrorStackOverflow(..) => crate::tr!("Recursion is too deep").into_owned(),
        _ => clip(&error.to_string(), 500, 10),
    };
    if let Some(line) = position.line() {
        message += &format!(" {}", crate::tr!("(line {line}, column {column})", line = line, column = position.position().unwrap_or(1)));
    }
    message
}

/// 関数の外の `let` と、定数式でない `const`。Rhai の関数からは見えないので、
/// 「Variable not found」だけでは理由が分からない。
fn hidden_globals(source: &str, ast: &AST) -> HashMap<String, &'static str> {
    let visible: HashSet<String> = ast.iter_literal_variables(true, false).map(|(name, ..)| name.to_owned()).collect();
    let mut hidden = HashMap::new();
    for line in source.lines() {
        // 関数の外の宣言は、行頭から書くのがふつう。
        let (is_const, rest) = match (line.strip_prefix("const "), line.strip_prefix("let ")) {
            (Some(rest), _) => (true, rest),
            (_, Some(rest)) => (false, rest),
            _ => continue,
        };
        let name: String = rest.trim_start().chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
        if name.is_empty() || visible.contains(&name) {
            continue;
        }
        let reason = if is_const {
            crate::i18n::mark("The value of this const is not a constant expression (numbers, strings, arrays, maps and calculations on them), so functions cannot read it. Calculate it inside the function, or save it with store_value in on_startup")
        } else {
            crate::i18n::mark("A let variable outside functions cannot be read from functions. Make it a const, or save it with store_value")
        };
        hidden.entry(name).or_insert(reason);
    }
    hidden
}

fn build_engine(shared: &Rc<Shared>, limits: &Rc<Cell<Limits>>) -> Result<Engine, String> {
    let mut engine = Engine::new();
    modules::configure(&mut engine, &shared.info.dir, limits.clone());
    engine.disable_symbol("eval");
    // curry は大きさの上限に数えられない入れ子を作れて、破棄するときにスタックがあふれる。
    engine.disable_symbol("curry");
    engine.set_max_operations(MAX_OPERATIONS);
    engine.set_max_call_levels(MAX_CALL_LEVELS);
    // 既定値はデバッグ版とリリース版で違うので、そろえておく。
    engine.set_max_expr_depths(64, 48);
    engine.set_max_string_size(MAX_STRING);
    engine.set_max_array_size(MAX_ARRAY);
    engine.set_max_map_size(MAX_MAP);

    let cell = limits.clone();
    engine.on_progress(move |_| {
        let now = Instant::now();
        let mut limits = cell.get();
        if now >= limits.next_memory_check {
            limits.next_memory_check = now + MEMORY_CHECK_INTERVAL;
            let current = memory::committed();
            if current.is_none_or(|usage| usage > limits.memory) {
                // sort のようにコールバックのエラーを握りつぶす関数があるので、以後も失敗させ続ける。
                limits.memory = 0;
                limits.next_memory_check = now;
                cell.set(limits);
                return Some(Dynamic::from(if current.is_some() { "memory" } else { "memory-unavailable" }));
            }
            cell.set(limits);
        }
        (now > limits.deadline).then(|| Dynamic::from("timeout"))
    });

    bindings::register(&mut engine, shared)?;
    Ok(engine)
}

fn event_function(event: PluginEvent) -> &'static str {
    match event {
        PluginEvent::Startup => "on_startup",
        PluginEvent::Open => "on_open",
        PluginEvent::Save => "on_save",
        PluginEvent::Change => "on_change",
        PluginEvent::Close => "on_close",
        PluginEvent::ActiveEditor => "on_active_editor",
        PluginEvent::Config => "on_config",
        PluginEvent::Workspace => "on_workspace",
    }
}

impl Script {
    /// 権限を持たない単体の実行環境を作る(テストと見本の確認用)。
    #[cfg(test)]
    pub fn compile(plugin_id: &str, own_commands: Vec<String>, source: &str, log: &LogSink) -> Result<Self, String> {
        let info = PluginInfo {
            id: plugin_id.to_owned(),
            name: plugin_id.to_owned(),
            commands: own_commands,
            ..Default::default()
        };
        let services = SharedServices::default();
        services.borrow_mut().log = log.clone();
        Self::load(Rc::new(info), SharedState::default(), services, source)
    }

    pub fn load(
        info: Rc<PluginInfo>,
        state: SharedState,
        services: SharedServices,
        source: &str,
    ) -> Result<Self, String> {
        let log = services.borrow().log.clone();
        let shared = Rc::new(Shared {
            info,
            state,
            services,
            log,
            call: RefCell::new(None),
            origin: Cell::new(Origin::Command),
            arg: RefCell::new(Dynamic::UNIT),
            callbacks: RefCell::new(HashMap::new()),
            functions: RefCell::default(),
        });
        let limits = Rc::new(Cell::new(Limits::new(Duration::ZERO)?));
        let mut engine = build_engine(&shared, &limits)?;
        let ast = catch_unwind(AssertUnwindSafe(|| engine.compile(source)))
            .map_err(|_| crate::tr!("An internal error occurred while parsing the script").into_owned())?
            .map_err(|e| crate::tr!("Script syntax error: {error}", error = e))?;
        // トップレベルの文は実行しないので、定数式の `const` だけを、全関数から名前で読めるようにする。
        // (Rhai の関数は、関数の外の変数を見られない。全体の定数なら、書き換えられないので安全。)
        let mut constants = Module::new();
        for (name, _, value) in ast.iter_literal_variables(true, false) {
            constants.set_var(name, value);
        }
        engine.register_global_module(constants.into());
        // 結果を受け取る関数は、引数が 0 個か 1 個のものだけ(`run_handler`)。
        *shared.functions.borrow_mut() =
            ast.iter_functions().filter(|f| f.params.len() <= 1).map(|f| f.name.to_owned()).collect();
        let hidden_globals = hidden_globals(source, &ast);
        Ok(Self { engine, ast, hidden_globals, shared, limits })
    }

    /// エラーを日本語にする。関数から読めない外の変数を使ったときは、理由を添える。
    fn describe(&self, error: Box<EvalAltResult>) -> String {
        let hint = match &*error {
            EvalAltResult::ErrorVariableNotFound(name, _) => self.hidden_globals.get(name.as_str()).copied(),
            _ => None,
        };
        let message = describe(error);
        match hint {
            Some(hint) => format!("{message}: {}", crate::i18n::t_dyn(hint)),
            None => message,
        }
    }

    fn has_function_with(&self, name: &str, params: usize) -> bool {
        self.ast.iter_functions().any(|f| f.name == name && f.params.len() == params)
    }

    /// 引数なしの関数があるか。
    pub fn has_function(&self, name: &str) -> bool {
        self.has_function_with(name, 0)
    }

    /// 引数なしの関数を実行する(テスト用)。
    #[cfg(test)]
    pub fn call(&self, function: &str, call: &mut CallState, arg: Dynamic, limit: Duration) -> Result<(), String> {
        *self.shared.arg.borrow_mut() = arg;
        self.run(function, call, Vec::new(), Origin::Command, limit)
    }

    /// 成功したときだけ、操作の結果が `call` に反映される。
    fn run(
        &self,
        function: &str,
        call: &mut CallState,
        arguments: Vec<Dynamic>,
        origin: Origin,
        limit: Duration,
    ) -> Result<(), String> {
        let limits = match Limits::new(limit) {
            Ok(limits) => limits,
            Err(error) => {
                *self.shared.arg.borrow_mut() = Dynamic::UNIT;
                return Err(error);
            }
        };
        let mut state = call.clone();
        state.begin_call();
        *self.shared.call.borrow_mut() = Some(state);
        self.shared.origin.set(origin);
        self.limits.set(limits);
        let result = catch_unwind(AssertUnwindSafe(|| {
            // トップレベルの文は実行しない。
            let options = CallFnOptions::new().eval_ast(false);
            self.engine.call_fn_with_options::<Dynamic>(options, &mut Scope::new(), &self.ast, function, arguments)
        }));
        *self.shared.arg.borrow_mut() = Dynamic::UNIT;
        let after = self.shared.call.borrow_mut().take();
        match result {
            // 失敗した呼び出しの編集は捨てる(中途半端な状態を残さない)。
            Ok(Ok(_)) => {
                if let Some(after) = after {
                    *call = after;
                }
                Ok(())
            }
            Ok(Err(error)) => Err(self.describe(error)),
            Err(_) => Err(crate::tr!("An internal error occurred while running the script").into_owned()),
        }
    }

    /// 引数を 1 つ受け取る版があればそれを、なければ引数なしの版を呼ぶ。どちらもなければ何もしない。
    fn run_handler(
        &self,
        function: &str,
        call: &mut CallState,
        argument: &Value,
        origin: Origin,
        limit: Duration,
    ) -> Result<(), String> {
        let arguments = if self.has_function_with(function, 1) {
            vec![from_json(argument)]
        } else if self.has_function(function) {
            Vec::new()
        } else {
            return Ok(());
        };
        self.run(function, call, arguments, origin, limit).map_err(|e| format!("{function}(): {e}"))
    }
}

/// 非同期の結果を、コールバックに渡す形にする。
fn completion_value(task: TaskId, result: &Result<Value, HostError>, done: bool) -> Value {
    match result {
        Ok(value) => json!({ "task": task, "ok": true, "value": value, "done": done }),
        Err(error) => json!({ "task": task, "ok": false, "error": error.message, "done": done }),
    }
}

impl Runtime for Script {
    fn handles(&self, event: PluginEvent) -> bool {
        let name = event_function(event);
        self.has_function_with(name, 0) || self.has_function_with(name, 1)
    }

    fn invoke(&mut self, invocation: Invocation, call: &mut CallState, limit: Duration) -> Result<(), String> {
        match invocation {
            Invocation::Command { function, arg, .. } => {
                *self.shared.arg.borrow_mut() = from_json(&arg);
                self.run(function, call, Vec::new(), Origin::Command, limit)
                    .map_err(|e| format!("{function}(): {e}"))
            }
            Invocation::Event { event, payload } => {
                self.run_handler(event_function(event), call, payload, Origin::Event, limit)
            }
            Invocation::Ui(event) => {
                let value = serde_json::to_value(event).unwrap_or_default();
                self.run_handler("on_ui", call, &value, Origin::Command, limit)
            }
            Invocation::Completion { task, result, done } => {
                let callback = {
                    let mut callbacks = self.shared.callbacks.borrow_mut();
                    if done { callbacks.remove(&task) } else { callbacks.get(&task).cloned() }
                };
                let Some(callback) = callback else { return Ok(()) };
                let value = completion_value(task, result, done);
                self.run_handler(&callback, call, &value, Origin::Async, limit)
            }
        }
    }
}
