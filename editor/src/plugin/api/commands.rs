//! コマンドの実行。
use super::{CallCx, HostCall, HostError, Origin, Outcome};
use crate::plugin::guard::within;
use crate::plugin::permission::Permission;

const MAX_COMMAND_ID_LEN: usize = 200;
const MAX_ARG_BYTES: usize = 1024 * 1024;

pub(super) fn handle(cx: &mut CallCx, request: HostCall) -> Result<Outcome, HostError> {
    let HostCall::CommandRun { command, arg } = request else {
        return Err(HostError::unavailable("commands"));
    };
    // 自分のコマンドは短い ID でも呼べる。
    let full = cx.info.own_command(&command).unwrap_or(command);
    // 不明な ID は通知にそのまま表示されるので、長いものは受け付けない。
    if full.len() > MAX_COMMAND_ID_LEN {
        return Err(HostError::invalid(crate::tr!("The command ID passed to run_command is too long")));
    }
    if !arg.is_null() && arg.to_string().len() > MAX_ARG_BYTES {
        return Err(HostError::limit(crate::tr!("The arguments passed to run_command are too large")));
    }
    // 権限の少ないプラグインが、多いプラグインを使って操作できないようにする。
    if let Some(needed) = cx.services.command_owners.get(&full)
        && let Some(&missing) = needed.iter().find(|p| !cx.info.permissions.contains(p))
    {
        return Err(HostError::denied(missing));
    }
    if full == "file.save" {
        // プレビューの表示中は `file_path` がないが、保存されるのはプレビューの元のファイル。
        if let Some(path) = cx.call.file_path.as_ref().or(cx.call.save_path.as_ref()) {
            cx.guard().editable(path)?;
            // ディスクのファイルを書き換える操作。本文の編集(権限なし)と違い、書き込みの権限が要る。
            let inside = cx.call.workspace_root.as_deref().is_some_and(|root| within(root, &path.to_string_lossy()).is_ok());
            if !cx.call.saving && !cx.info.permissions.contains(&Permission::Fs) {
                cx.require(if inside { Permission::WorkspaceWrite } else { Permission::Fs })?;
            }
        } else if cx.call.switched() && !cx.call.saving && !cx.info.permissions.contains(&Permission::Fs) {
            // 同じ呼び出しで別のファイルを開いたあとに保存されるのは、元のファイルではなく、開いたファイル。
            // 元のファイルがないときは上の確認が素通りするので、ここで書き込みの権限を求める。
            // (開いたファイルが守る対象かどうかは、アプリが保存の直前にもう一度確かめる。)
            cx.require(Permission::WorkspaceWrite)?;
        }
        // 非同期の結果から保存すると、on_save がまた処理を始めて終わらなくなる。
        if cx.origin == Origin::Async {
            cx.call.save_quietly()?;
            return Ok(Outcome::none());
        }
    }
    cx.call.run_command(full, arg)?;
    Ok(Outcome::none())
}
