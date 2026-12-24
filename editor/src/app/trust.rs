//! フォルダーの信頼の付与と取り消し。
use crate::i18n::{t, tf};
use std::path::Path;

use eframe::egui;

use super::App;
use crate::palette::{Item, Mode};

impl App {
    pub(super) fn review_folder_trust(&mut self, root: &Path) {
        match crate::trust::FolderReview::capture(root) {
            Ok(review) => self.dialog = Some(super::Dialog::Trust(review)),
            Err(e) => self.notify(e),
        }
    }

    /// 信頼して、言語サーバーと git に反映する。
    pub(super) fn grant_folder_review(&mut self, review: &crate::trust::FolderReview) {
        match self.trust.grant_reviewed(review, self.explorer.root()) {
            Ok(()) => self.git_after_save(),
            Err(e) => self.notify(e),
        }
    }

    /// 信頼しているフォルダーを一覧して、選んだものを取り消す。
    pub(crate) fn open_trust_list(&mut self) {
        let items: Vec<Item> = self
            .trust
            .folders()
            .into_iter()
            .map(|folder| {
                let path = Path::new(&folder);
                let label = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
                Item { label, detail: folder.clone(), value: folder }
            })
            .collect();
        if items.is_empty() {
            self.notify(t("No trusted folders"));
        } else {
            self.palette.open(Mode::Trusted, items);
        }
    }

    pub(crate) fn revoke_trust(&mut self, folder: &Path, ctx: &egui::Context) {
        if let Err(e) = self.trust.revoke(folder) {
            self.notify(e);
            return;
        }
        // 動いている言語サーバーは、いったん止める。
        self.restart_lsp();
        self.git_after_save();
        // 一覧には実際の場所があるので、リンクから開いている場合も、実際の場所で比べる。
        let still = self.explorer.root().is_some_and(|root| {
            let real = root.canonicalize().map_or_else(|_| root.to_path_buf(), |real| crate::lsp::normalize_path(&real));
            crate::plugin::inside(&real, folder) && self.trust.trusted(root)
        });
        let path = folder.display();
        self.notify(if still {
            tf("Revoked trust: {path} (the parent folder is still trusted)", &[("path", &path)])
        } else {
            tf("Revoked trust: {path}", &[("path", &path)])
        });
        ctx.request_repaint();
    }
}
