//! Windows のインストーラー版だけが自動更新を扱う。
#[cfg(windows)]
mod windows;

#[cfg(windows)]
pub(crate) use windows::Updater;

#[cfg(not(windows))]
use eframe::egui;

/// インストーラーの取得や起動は、この OS では行わない。
#[cfg(not(windows))]
#[derive(Default)]
pub(crate) struct Updater {
    _disabled: (),
}

#[cfg(not(windows))]
impl Updater {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn check_now(&mut self, _: &egui::Context, _: bool) -> String {
        crate::i18n::t("Automatic updates are not available on this platform.").into_owned()
    }

    pub fn poll(&mut self, _: &egui::Context, _: bool) -> Option<String> {
        None
    }

    pub fn on_exit(&mut self, _: bool) {}
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;

    #[test]
    fn update_is_not_offered_on_this_platform() {
        let mut updater = Updater::new();
        let ctx = egui::Context::default();
        let notice = crate::i18n::t("Automatic updates are not available on this platform.");
        assert_eq!(updater.check_now(&ctx, true), notice.as_ref());
        assert_eq!(updater.poll(&ctx, true), None);
        updater.on_exit(true);
    }
}
