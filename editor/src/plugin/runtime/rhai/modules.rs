//! `import "名前" as m;` で、プラグインのフォルダー内の `.rhai` ファイルを読み込む仕組み。
//!
//! 読めるのは、プラグインのフォルダーの中の `.rhai` だけ。`..`・絶対パス・ドライブ名・
//! リンクで外に出るものは拒む。同じモジュールは 1 回だけ実行し、結果を共有する。
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rhai::{Dynamic, Engine, EvalAltResult, GlobalRuntimeState, Module, Position, ModuleResolver, Scope, Shared};

use super::{Limits, memory};

use crate::plugin::manifest::{MAX_SCRIPT_BYTES, read_text};

/// 読み込めるモジュールの数(1 つのプラグインあたり)。
const MAX_MODULES: usize = 32;
/// モジュールがモジュールを読み込む段数。
const MAX_DEPTH: usize = 8;
// Importing an AST itself consumes native stack, even before it calls a script function.
const IMPORT_CALL_COST: usize = if cfg!(debug_assertions) { 2 } else { 4 };
const MAX_IMPORT_ATTEMPTS: usize = 64;
const MAX_TOTAL_MODULE_BYTES: usize = 8 * 1024 * 1024;
const MAX_NAME_CHARS: usize = 120;

pub(super) fn configure(engine: &mut Engine, plugin_dir: &Path, limits: Rc<Cell<Limits>>) {
    engine.set_module_resolver(PluginModules::new(plugin_dir, limits));
    // Rhai counts every executed import, including resolver cache hits. Our
    // resolver accounts for distinct retained/in-flight modules; the ordinary
    // operation, time, memory and uncached-load budgets still apply.
    engine.set_max_modules(super::MAX_OPERATIONS as usize);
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

#[derive(Debug)]
enum LoadError {
    Message(String),
    Eval(Box<EvalAltResult>),
}

impl From<String> for LoadError {
    fn from(message: String) -> Self { Self::Message(message) }
}

impl From<Box<EvalAltResult>> for LoadError {
    fn from(error: Box<EvalAltResult>) -> Self { Self::Eval(error) }
}

// An imported AST needs an independent scope but must share its caller's runtime
// budget. Restore the counters even if a native callback catches a Rust panic.
struct NestedBudget<'a> {
    parent: &'a mut GlobalRuntimeState,
    state: GlobalRuntimeState,
}

impl<'a> NestedBudget<'a> {
    fn new(engine: &Engine, parent: &'a mut GlobalRuntimeState, level: usize) -> Self {
        let mut state = engine.new_global_runtime_state();
        state.level = level;
        parent.num_modules_loaded += 1; // reserve the enclosing import during child evaluation
        std::mem::swap(&mut parent.num_modules_loaded, &mut state.num_modules_loaded);
        std::mem::swap(&mut parent.num_operations, &mut state.num_operations);
        Self { parent, state }
    }
}

impl Drop for NestedBudget<'_> {
    fn drop(&mut self) {
        std::mem::swap(&mut self.parent.num_operations, &mut self.state.num_operations);
        std::mem::swap(&mut self.parent.num_modules_loaded, &mut self.state.num_modules_loaded);
        self.parent.num_modules_loaded -= 1; // Rhai counts completed imports itself
    }
}

fn terminated(reason: &'static str) -> LoadError {
    LoadError::Eval(Box::new(EvalAltResult::ErrorTerminated(Dynamic::from(reason), Position::NONE)))
}

struct PluginModules {
    dir: PathBuf,
    cache: RefCell<HashMap<PathBuf, Shared<Module>>>,
    // Remember a bounded set of successful request names so cached helper
    // calls do not need to traverse the filesystem again.
    names: RefCell<HashMap<PathBuf, Shared<Module>>>,
    /// 読み込み中のモジュール(循環の検出に使う)。
    loading: RefCell<Vec<(PathBuf, usize)>>,
    cached_bytes: Cell<usize>,
    limits: Rc<Cell<Limits>>,
}

impl PluginModules {
    fn new(dir: &Path, limits: Rc<Cell<Limits>>) -> Self {
        Self {
            dir: dir.to_path_buf(), cache: RefCell::default(), names: RefCell::default(), loading: RefCell::default(),
            cached_bytes: Cell::new(0), limits,
        }
    }

    // Compilation can allocate or spend time without the Rhai progress callback.
    // Sample around uncached evaluation; ordinary cache hits don't measure memory.
    fn check_runtime(&self) -> Result<(), LoadError> {
        let now = Instant::now();
        let mut limits = self.limits.get();
        if now >= limits.deadline {
            return Err(terminated("timeout"));
        }
        let current = memory::committed();
        if current.is_none_or(|usage| usage > limits.memory) {
            limits.memory = 0;
            limits.next_memory_check = now;
            self.limits.set(limits);
            return Err(terminated(if current.is_some() { "memory" } else { "memory-unavailable" }));
        }
        Ok(())
    }

    fn remember_name(&self, relative: PathBuf, module: &Shared<Module>) {
        let mut names = self.names.borrow_mut();
        if names.len() < MAX_IMPORT_ATTEMPTS {
            names.insert(relative, module.clone());
        }
    }

    fn load(&self, engine: &Engine, global: &mut GlobalRuntimeState, name: &str) -> Result<Shared<Module>, LoadError> {
        let mut limits = self.limits.get();
        if Instant::now() >= limits.deadline {
            return Err(terminated("timeout"));
        }
        let relative = module_name(name);
        if let Ok(relative) = &relative
            && let Some(module) = self.names.borrow().get(relative) {
            return Ok(module.clone());
        }
        // Every unresolved request, including invalid and missing names, is
        // charged before any filesystem lookup. Well-known cached names are
        // already-loaded code; they consume only ordinary execution budgets.
        if limits.module_attempts >= MAX_IMPORT_ATTEMPTS {
            return Err(crate::tr!("Up to {max} modules can be imported", max = MAX_IMPORT_ATTEMPTS).into());
        }
        limits.module_attempts += 1;
        self.limits.set(limits);
        let relative = relative?;
        let real_dir = self.dir.canonicalize().map_err(|_| crate::tr!("Cannot resolve the plugin folder").into_owned())?;
        let path = real_dir.join(&relative);
        // リンクやジャンクションでフォルダーの外を指すものは読まない。
        let real = path.canonicalize().map_err(|_| crate::tr!("The module \"{name}\" was not found", name = name))?;
        if !real.starts_with(&real_dir) || !real.is_file() {
            return Err(crate::tr!("The module \"{name}\" is outside the plugin folder", name = name).into());
        }
        if let Some(module) = self.cache.borrow().get(&real) {
            let module = module.clone();
            self.remember_name(relative, &module);
            return Ok(module);
        }
        let active = self.loading.borrow();
        if active.iter().any(|(path, _)| path == &real) {
            return Err(crate::tr!("The module \"{name}\" imports itself", name = name).into());
        }
        let level = global.level.saturating_add(IMPORT_CALL_COST);
        if active.len() >= MAX_DEPTH || level >= engine.max_call_levels() {
            return Err(crate::tr!("Modules are imported too deeply").into_owned().into());
        }
        if self.cache.borrow().len() + active.len() >= MAX_MODULES {
            return Err(crate::tr!("Up to {max} modules can be imported", max = MAX_MODULES).into());
        }
        let retained = self.cached_bytes.get() + active.iter().map(|(_, size)| *size).sum::<usize>();
        drop(active);
        // Bound both retained source/AST inputs and total compilation input per call.
        let remaining = MAX_TOTAL_MODULE_BYTES.saturating_sub(retained)
            .min(MAX_TOTAL_MODULE_BYTES.saturating_sub(limits.module_bytes));
        self.check_runtime()?;
        let source = read_text(&real, MAX_SCRIPT_BYTES.min(remaining as u64))?;
        limits.module_bytes += source.len();
        self.limits.set(limits);
        let mut ast = engine.compile(&source).map_err(|e| crate::tr!("Syntax error: {error}", error = e))?;
        ast.set_source(name);
        self.check_runtime()?;
        // panic しても(呼び出し元で捕まえる)、「読み込み中」に残さない。
        struct Loading<'a>(&'a RefCell<Vec<(PathBuf, usize)>>);
        impl Drop for Loading<'_> {
            fn drop(&mut self) {
                self.0.borrow_mut().pop();
            }
        }
        self.loading.borrow_mut().push((real.clone(), source.len()));
        let loading = Loading(&self.loading);
        // Keep the original independent module scope, libraries and constants,
        // but transfer the enclosing invocation's counters and call depth. The
        // public eval_ast_as_new would silently reset all three at each import.
        let mut nested = NestedBudget::new(engine, global, level);
        let module = Module::eval_ast_as_new_raw(engine, &mut Scope::new(), &mut nested.state, &ast);
        drop(nested);
        drop(loading);
        let module: Shared<Module> = module?.into();
        self.check_runtime()?;
        self.cached_bytes.set(self.cached_bytes.get() + source.len());
        self.cache.borrow_mut().insert(real, module.clone());
        self.remember_name(relative, &module);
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
        self.resolve_raw(engine, &mut engine.new_global_runtime_state(), &mut Scope::new(), path, position)
    }

    fn resolve_raw(
        &self,
        engine: &Engine,
        global: &mut GlobalRuntimeState,
        _scope: &mut Scope,
        path: &str,
        position: Position,
    ) -> Result<Shared<Module>, Box<EvalAltResult>> {
        self.load(engine, global, path)
            .map_err(|error| match error {
                LoadError::Eval(error) if error.is_system_exception() => error,
                error => {
                    let inner = match error {
                        LoadError::Message(message) => Box::new(EvalAltResult::ErrorRuntime(message.into(), position)),
                        LoadError::Eval(error) => error,
                    };
                    Box::new(EvalAltResult::ErrorInModule(path.to_owned(), inner, position))
                }
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_budget_restores_on_unwind() {
        let engine = Engine::new();
        let mut parent = engine.new_global_runtime_state();
        parent.num_modules_loaded = 2;
        parent.num_operations = 3;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut nested = NestedBudget::new(&engine, &mut parent, 1);
            nested.state.num_modules_loaded += 1;
            nested.state.num_operations += 5;
            panic!("test unwind");
        }));
        assert!(result.is_err());
        assert_eq!(parent.num_modules_loaded, 3);
        assert_eq!(parent.num_operations(), 8);
    }

    #[test]
    fn module_evaluation_preserves_parent_budgets_and_isolated_scope() {
        let temp = crate::paths::TempDir::new("rhai-module-budget");
        temp.file("a.rhai", "let value = 6; export value;");
        temp.file("b.rhai", "let value = 7; export value;");
        let limits = Rc::new(Cell::new(Limits::new(std::time::Duration::from_secs(10)).unwrap()));
        let resolver = PluginModules::new(&temp.0, limits.clone());
        let mut engine = Engine::new();
        engine.set_max_call_levels(super::super::MAX_CALL_LEVELS);
        engine.set_max_operations(100);
        let mut global = engine.new_global_runtime_state();
        let a = resolver.load(&engine, &mut global, "a").unwrap();
        assert_eq!(a.get_var_value::<i64>("value"), Some(6));
        let operations = global.num_operations();
        assert!(operations > 0);
        assert_eq!(global.num_modules_loaded, 0); // the evaluator, not the resolver, counts this call
        assert_eq!(resolver.load(&engine, &mut global, "a").unwrap().get_var_value::<i64>("value"), Some(6));
        assert_eq!(global.num_operations(), operations); // cached, no re-evaluation

        // The remaining operation budget is insufficient even for this small module.
        engine.set_max_operations(operations);
        let error = resolver.resolve_raw(&engine, &mut global, &mut Scope::new(), "b", Position::NONE).unwrap_err();
        assert!(error.is_system_exception());
        assert!(global.num_operations() > operations);
        assert!(resolver.loading.borrow().is_empty());
        assert!(!resolver.cache.borrow().keys().any(|p| p.ends_with("b.rhai")));

        engine.set_max_operations(100);
        let mut global = engine.new_global_runtime_state();
        global.level = engine.max_call_levels().saturating_sub(IMPORT_CALL_COST);
        assert!(resolver.load(&engine, &mut global, "b").is_err());
        assert!(resolver.loading.borrow().is_empty());
        assert_eq!(limits.get().module_attempts, 3); // cached request did not trigger a new load
    }

    #[test]
    fn import_input_budget_and_count_include_inflight_modules() {
        let temp = crate::paths::TempDir::new("rhai-module-input-budget");
        temp.file("a.rhai", "let x = 1;");
        let limits = Rc::new(Cell::new(Limits::new(std::time::Duration::from_secs(10)).unwrap()));
        let resolver = PluginModules::new(&temp.0, limits.clone());
        let mut engine = Engine::new();
        engine.set_max_call_levels(super::super::MAX_CALL_LEVELS);
        let mut global = engine.new_global_runtime_state();
        let mut budget = limits.get();
        budget.module_bytes = MAX_TOTAL_MODULE_BYTES - 2;
        limits.set(budget);
        assert!(resolver.load(&engine, &mut global, "a").is_err());
        assert!(resolver.cache.borrow().is_empty());
        budget.module_bytes = 0;
        budget.module_attempts = MAX_IMPORT_ATTEMPTS;
        limits.set(budget);
        assert!(resolver.load(&engine, &mut global, "a").is_err());

        budget.module_attempts = 0;
        limits.set(budget);
        resolver.loading.borrow_mut().push((temp.0.join("inflight.rhai"), MAX_TOTAL_MODULE_BYTES - 2));
        assert!(resolver.load(&engine, &mut global, "a").is_err());
    }
    #[test]
    fn module_names_stay_inside_the_folder() {
        assert_eq!(module_name("lib").unwrap(), PathBuf::from("lib.rhai"));
        assert_eq!(module_name("util/text.rhai").unwrap(), PathBuf::from("util").join("text.rhai"));
        for bad in ["", "..", "../x", "a/../b", "/abs", "C:/x", "C:\\x", "a\\b", "a//b", "x.", "a.b", ".hidden", "a b "] {
            assert!(module_name(bad).is_err(), "{bad:?}");
        }
    }
    #[test]
    fn review_plugin_a5_2_distinct_and_failed_import_budgets_remain_bounded() {
        let temp = crate::paths::TempDir::new("rhai-distinct-module-budget");
        let limits = Rc::new(Cell::new(Limits::new(std::time::Duration::from_secs(10)).unwrap()));
        let resolver = PluginModules::new(&temp.0, limits.clone());
        let mut engine = Engine::new();
        engine.set_max_call_levels(super::super::MAX_CALL_LEVELS);
        let mut global = engine.new_global_runtime_state();
        for i in 0..MAX_MODULES {
            temp.file(&format!("m{i}.rhai"), "let x = 1;");
            resolver.load(&engine, &mut global, &format!("m{i}")).unwrap();
        }
        temp.file("excess.rhai", "let x = 1;");
        assert!(resolver.load(&engine, &mut global, "excess").is_err());
        assert_eq!(resolver.cache.borrow().len(), MAX_MODULES);
        let mut budget = limits.get();
        budget.module_attempts = MAX_IMPORT_ATTEMPTS;
        limits.set(budget);
        assert!(resolver.load(&engine, &mut global, "no-module").is_err());
        assert!(resolver.load(&engine, &mut global, "m0").is_ok());
        assert_eq!(limits.get().module_attempts, MAX_IMPORT_ATTEMPTS);
    }

}
