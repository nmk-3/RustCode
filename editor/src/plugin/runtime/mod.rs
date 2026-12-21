//! 実行方式の共通の形。
//!
//! Rhai は呼び出しがその場で終わり、結果は `CallState` に入る。外部プロセスは、呼び出しを
//! 送るだけで戻り、依頼はあとから `poll` で受け取る。どちらの依頼も `api::dispatch` が処理する。
pub(super) mod process;
pub(super) mod rhai;

use std::time::Duration;

use serde_json::Value;

use super::PluginEvent;
use super::api::{HostError, Outcome};
use super::contrib::UiEvent;
use super::state::CallState;
use super::tasks::TaskId;

/// プラグインを呼び出す理由。
pub(crate) enum Invocation<'a> {
    Command {
        /// 短いコマンド ID。
        id: &'a str,
        function: &'a str,
        arg: Value,
    },
    Event {
        event: PluginEvent,
        payload: &'a Value,
    },
    /// `command` のない部品の操作。
    Ui(&'a UiEvent),
    /// 非同期の処理の結果(ダイアログの回答も含む)。
    Completion {
        task: TaskId,
        result: &'a Result<Value, HostError>,
        done: bool,
    },
}

/// 外部プロセスから届くもの。
pub(crate) enum Message {
    /// ホストへの依頼。`request` は `reply` で返すための番号。
    Request { request: u64, method: String, params: Value },
    Log(String),
    /// 終了した(異常終了の説明)。
    Exited(String),
}

pub(crate) trait Runtime {
    /// このイベントを受け取るか。
    fn handles(&self, event: PluginEvent) -> bool;

    /// 依頼があとから非同期に届く(別プロセス)。
    fn is_remote(&self) -> bool {
        false
    }

    /// 呼び出す。待たない実行方式では、送るだけで `Ok` を返す。
    fn invoke(&mut self, invocation: Invocation, call: &mut CallState, limit: Duration) -> Result<(), String>;

    /// 届いている依頼を 1 つ取り出す。待たない。
    fn poll(&mut self) -> Option<Message> {
        None
    }

    /// 依頼への返事。`Pending` は結果が出るまで返事を保留し、`Stream` は task 番号を先に返す。
    /// 続きは `Invocation::Completion` で届く。
    fn reply(&mut self, _request: u64, _result: Result<Outcome, HostError>) {}

    /// 中止された処理の、返事の記録を捨てる。
    fn forget(&mut self, _task: TaskId) {}

    /// 止める。子プロセスを残さない。
    fn shutdown(&mut self) {}
}
