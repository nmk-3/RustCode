//! `import "名前" as m;` で、プラグインのフォルダー内の `.rhai` ファイルを読み込む仕組み。
//!
//! 読めるのは、プラグインのフォルダーの中の `.rhai` だけ。`..`・絶対パス・ドライブ名・
//! リンクで外に出るものは拒む。同じモジュールは 1 回だけ実行し、結果を共有する。
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rhai::{Engine, EvalAltResult, Module, Position, ModuleResolver, Scope, Shared};

use crate::plugin::manifest::{MAX_SCRIPT_BYTES, read_text};

/// 読み込めるモジュールの数(1 つのプラグインあたり)。
const MAX_MODULES: usize = 32;
/// モジュールがモジュールを読み込む段数。
const MAX_DEPTH: usize = 8;
const MAX_NAME_CHARS: usize = 120;

pub(super) fn configure(engine: &mut Engine, plugin_dir: &Path) {
    engine.set_module_resolver(PluginModules::new(plugin_dir));
    engine.set_max_modules(MAX_MODULES);
}

/// `import` の名前を、プラグインのフォルダー内の相対パス(`/` 区切り、拡張子なし)にする。
fn module_name(name: &str) -> Result<PathBuf, String> {
    let name = name.strip_suffix(".rhai").unwrap_or(name);
    if name.is_empty() || name.chars().count() > MAX_NAME_CHARS {
        return Err(crate::tr!("The module name is empty or too long").into_owned());
    }
    let mut path = PathBuf::new();
    let parts: Vec<&str> = name.split('/').collect();
    for (index, part) in parts.iter().enumerate() {
        let plain = !part.is_empty() && part.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-'));
        if !plain {
            return Err(crate::tr!(
                "The module name \"{name}\" cannot be used (use a name inside the plugin folder, like \"lib\" or \"util/text\")",
                name = name
            ));
        }
        path.push(if index + 1 == parts.len() { format!("{part}.rhai") } else { (*part).to_owned() });
    }
    Ok(path)
}

struct PluginModules {
    dir: PathBuf,
    cache: RefCell<HashMap<PathBuf, Shared<Module>>>,
    /// 読み込み中のモジュール(循環の検出に使う)。
    loading: RefCell<Vec<PathBuf>>,
}

impl PluginModules {
    fn new(dir: &Path) -> Self {
        Self { dir: dir.to_path_buf(), cache: RefCell::default(), loading: RefCell::default() }
    }

    fn load(&self, engine: &Engine, name: &str) -> Result<Shared<Module>, String> {
        let relative = module_name(name)?;
        let real_dir = self.dir.canonicalize().map_err(|_| crate::tr!("Cannot resolve the plugin folder").into_owned())?;
        let path = real_dir.join(&relative);
        // リンクやジャンクションでフォルダーの外を指すものは読まない。
        let real = path.canonicalize().map_err(|_| crate::tr!("The module \"{name}\" was not found", name = name))?;
        if !real.starts_with(&real_dir) || !real.is_file() {
            return Err(crate::tr!("The module \"{name}\" is outside the plugin folder", name = name));
        }
        if let Some(module) = self.cache.borrow().get(&real) {
            return Ok(module.clone());
        }
        if self.loading.borrow().contains(&real) {
            return Err(crate::tr!("The module \"{name}\" imports itself", name = name));
        }
        if self.loading.borrow().len() >= MAX_DEPTH {
            return Err(crate::tr!("Modules are imported too deeply").into_owned());
        }
        if self.cache.borrow().len() >= MAX_MODULES {
            return Err(crate::tr!("Up to {max} modules can be imported", max = MAX_MODULES));
        }
        let source = read_text(&real, MAX_SCRIPT_BYTES)?;
        let mut ast = engine.compile(&source).map_err(|e| crate::tr!("Syntax error: {error}", error = e))?;
        ast.set_source(name);
        // panic しても(呼び出し元で捕まえる)、「読み込み中」に残さない。
        struct Loading<'a>(&'a std::cell::RefCell<Vec<PathBuf>>);
        impl Drop for Loading<'_> {
            fn drop(&mut self) {
                self.0.borrow_mut().pop();
            }
        }
        self.loading.borrow_mut().push(real.clone());
        let loading = Loading(&self.loading);
        let module = Module::eval_ast_as_new(Scope::new(), &ast, engine);
        drop(loading);
        let module: Shared<Module> = module.map_err(|e| e.to_string())?.into();
        self.cache.borrow_mut().insert(real, module.clone());
        Ok(module)
    }
}

impl ModuleResolver for PluginModules {
    fn resolve(
        &self,
        engine: &Engine,
        _source: Option<&str>,
        path: &str,
        position: Position,
    ) -> Result<Shared<Module>, Box<EvalAltResult>> {
        self.load(engine, path)
            .map_err(|e| Box::new(EvalAltResult::ErrorInModule(path.to_owned(), Box::new(EvalAltResult::ErrorRuntime(e.into(), position)), position)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_names_stay_inside_the_folder() {
        assert_eq!(module_name("lib").unwrap(), PathBuf::from("lib.rhai"));
        assert_eq!(module_name("util/text.rhai").unwrap(), PathBuf::from("util").join("text.rhai"));
        for bad in ["", "..", "../x", "a/../b", "/abs", "C:/x", "C:\\x", "a\\b", "a//b", "x.", "a.b", ".hidden", "a b "] {
            assert!(module_name(bad).is_err(), "{bad:?}");
        }
    }
}
