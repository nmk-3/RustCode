//! プラグインが plugin.toml の `[[settings]]` で宣言した設定の値。
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde_json::{Map, Value};

use super::contrib::{SettingKind, SettingSpec};

const MAX_TEXT_BYTES: usize = 64 * 1024;

/// ID ごとの持ち主(フォルダー名)を入れる項目。プラグインの ID は空にできないので、ぶつからない。
const OWNERS: &str = "";

#[derive(Default)]
pub struct PluginSettings {
    /// None なら保存しない(テストなど)。
    file: Option<PathBuf>,
    values: BTreeMap<String, Map<String, Value>>,
    /// ファイルを読めなかった。持ち主の記録だけのために上書きしない。
    broken: bool,
}

impl PluginSettings {
    pub fn load(file: PathBuf) -> Self {
        let (values, broken) = match std::fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_or_else(|_| (BTreeMap::new(), true), |v| (v, false)),
            Err(e) => (BTreeMap::new(), e.kind() != std::io::ErrorKind::NotFound),
        };
        Self { file: Some(file), values, broken }
    }

    /// `id` の値はフォルダー `folder` のもの、と記録する。別のフォルダーのものだった場合は、
    /// 値を捨てて true(同じ ID を名乗るだけの別のプラグインに、API キーなどを読ませない)。
    /// 持ち主の記録がない値(前の版で保存したもの)は、そのまま引き継ぐ。
    pub fn claim(&mut self, id: &str, folder: &str) -> bool {
        let folder = folder.to_lowercase();
        let owners = self.values.entry(OWNERS.to_owned()).or_default();
        let previous = owners.insert(id.to_owned(), Value::from(folder.clone()));
        let previous = previous.as_ref().and_then(Value::as_str);
        if previous == Some(folder.as_str()) {
            return false;
        }
        let replaced = previous.is_some();
        if replaced {
            self.values.remove(id);
        }
        self.save_owners();
        replaced
    }

    /// なくなったフォルダー(`present` は小文字の名前)の値を捨て、その ID を返す。
    pub fn retain_folders(&mut self, present: &BTreeSet<String>) -> Vec<String> {
        let Some(owners) = self.values.get_mut(OWNERS) else { return Vec::new() };
        let gone: Vec<String> = owners
            .iter()
            .filter(|(_, folder)| !folder.as_str().is_some_and(|f| present.contains(f)))
            .map(|(id, _)| id.clone())
            .collect();
        for id in &gone {
            owners.remove(id);
        }
        for id in &gone {
            self.values.remove(id);
        }
        if !gone.is_empty() {
            self.save_owners();
        }
        gone
    }

    fn save_owners(&self) {
        if !self.broken {
            // 保存できなくても、この起動中の扱いは変わらない。失敗は、設定を変えたときに知らせる。
            let _ = self.write();
        }
    }

    fn write(&self) -> std::io::Result<()> {
        let Some(file) = &self.file else { return Ok(()) };
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // 途中で失敗しても、全プラグインの設定が入ったファイルを壊さない。
        crate::document::write_file(file, &serde_json::to_vec_pretty(&self.values)?)
    }

    /// 保存した値。なければ(型が合わなければ)宣言の既定値。
    pub fn get(&self, plugin: &str, spec: &SettingSpec) -> Value {
        self.values
            .get(plugin)
            .and_then(|values| values.get(&spec.key))
            .filter(|value| accepts(spec, value).is_ok())
            .cloned()
            .unwrap_or_else(|| spec.default_value())
    }

    pub fn set(&mut self, plugin: &str, spec: &SettingSpec, value: Value) -> Result<(), String> {
        accepts(spec, &value)?;
        let previous = self.values.clone();
        self.values.entry(plugin.to_owned()).or_default().insert(spec.key.clone(), value);
        self.write().map_err(|e| {
            // 保存できなかった値は、使わない。
            self.values = previous;
            crate::tr!("Cannot save the plugin settings: {error}", error = e)
        })
    }
}

/// 値が宣言の型と範囲に合うか。
pub fn accepts(spec: &SettingSpec, value: &Value) -> Result<(), String> {
    let ok = match spec.kind {
        SettingKind::Boolean => value.is_boolean(),
        SettingKind::Number => value.as_f64().is_some_and(|n| {
            spec.min.is_none_or(|min| n >= min) && spec.max.is_none_or(|max| n <= max)
        }),
        SettingKind::String | SettingKind::Text => value.as_str().is_some_and(|s| s.len() <= MAX_TEXT_BYTES),
        SettingKind::Select => value.as_str().is_some_and(|s| spec.options.iter().any(|o| o == s)),
    };
    if ok { Ok(()) } else { Err(crate::tr!("The value of the setting \"{key}\" is invalid: {value}", key = spec.key, value = value)) }
}
