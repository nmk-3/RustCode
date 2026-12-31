//! Conservative, diagnostic-only checks for explicitly supported constructs.
//!
//! Run on synchronized open buffers. The optional workspace pass uses only
//! completed index evidence and narrowly bounded, verified project snapshots;
//! it never changes the index.
//! Findings remain separate from parser errors and rename decisions.
mod c_calls;
mod c_formals;
mod calls;
mod closed_members;
mod go_const;
mod go_literal_operators;
mod go_return_arity;
mod immutable_assignments;
mod js_literal_numeric;
mod kotlin_checks;
mod kotlin_when;
mod lua_semantic;
mod managed_arithmetic;
mod managed_calls;
mod managed_constructors;
mod managed_return_arity;
pub(super) mod project;
mod python_calls;
mod rust_enums;
mod rust_methods;
mod rust_results;
mod rust_return_shapes;
mod rust_structs;
mod rust_types;
mod script;
mod typed;
mod workspace_calls;

use super::{
    index::{Index, Source},
    model::{File, Span},
};
use std::collections::HashMap;

const MAX_TEXT_BYTES: usize = 256 * 1024;
const MAX_TOKENS: usize = 32 * 1024;
pub(super) const MAX_DIAGNOSTICS: usize = 20;

fn eligible(file: &File, src: &str) -> bool {
    src.len() <= MAX_TEXT_BYTES
        && file.tokens.len() <= MAX_TOKENS
        && file.errors.is_empty()
        && !file.rename_incomplete
        && !file.rename_member_incomplete
}

/// Whole-buffer guard for the read-only Rust primitive-return hint pass.
/// Evaluate once before querying any candidate call tokens.
pub(super) fn rust_return_hints_eligible(file: &File, src: &str) -> bool {
    eligible(file, src) && typed::rust_type_guards(file, src)
}

/// Exact known primitive return type of a direct zero-argument same-file call.
/// Caller must have established rust_return_hints_eligible for this exact buffer.
pub(super) fn rust_exact_zero_arg_return_type(
    file: &File,
    src: &str,
    callee_token: usize,
) -> Option<&'static str> {
    typed::rust_exact_zero_arg_return_type(file, src, callee_token)
}

/// Share the exact local generic signature proof with read-only type
/// hints without exposing the diagnostic parser or broad category types.
pub(super) fn rust_exact_generic_result(
    file: &File,
    src: &str,
    start: usize,
    exact_literal: impl FnMut(usize) -> Option<&'static str>,
) -> Option<(String, usize)> {
    typed::rust_exact_generic_result(file, src, start, exact_literal)
}

/// Bounded exact TypeScript local call return annotations for inlay labels.
/// Keyed by the original let token; caller additionally proves actual TS URI.
pub(super) fn typescript_return_hints(file: &File, src: &str) -> HashMap<usize, &'static str> {
    if eligible(file, src) {
        typed::typescript_return_hints(file, src)
    } else {
        HashMap::new()
    }
}

/// Exact nominal constructor hints from the same guarded local proofs used
/// for record/enum diagnostics. The two bounded candidate maps borrow the
/// original source text; merge in lexical order without guessing a type.
pub(super) fn rust_nominal_hints<'a>(file: &File, src: &'a str) -> HashMap<usize, &'a str> {
    if !eligible(file, src) {
        return HashMap::new();
    }
    let structs = rust_structs::nominal_hints(file, src);
    let enums = rust_enums::nominal_hints(file, src);
    let mut entries: Vec<_> = structs
        .iter()
        .filter_map(|(&i, &ty)| (!enums.contains_key(&i)).then_some((i, ty)))
        .chain(
            enums
                .iter()
                .filter_map(|(&i, &ty)| (!structs.contains_key(&i)).then_some((i, ty))),
        )
        .collect();
    entries.sort_unstable_by_key(|(i, _)| *i);
    entries.truncate(128);
    entries.into_iter().collect()
}

fn finish(src: &str, errors: &mut Vec<(Span, String)>) {
    // UTF-16 range conversion requires valid byte boundaries. Never send an
    // invalid or empty span, even if a diagnostic implementation supplied it.
    errors.retain(|((start, end), _)| {
        let a = *start as usize;
        let b = *end as usize;
        a < b && b <= src.len() && src.is_char_boundary(a) && src.is_char_boundary(b)
    });
    errors.sort_by_key(|(at, _)| *at);
    errors.dedup();
    errors.truncate(MAX_DIAGNOSTICS);
}

type LocalCheck = fn(&File, &str, &mut Vec<(Span, String)>);

fn run_local_checks(
    file: &File,
    src: &str,
    errors: &mut Vec<(Span, String)>,
    checks: &[LocalCheck],
) {
    for check in checks {
        if errors.len() >= MAX_DIAGNOSTICS {
            break;
        }
        check(file, src, errors);
        errors.truncate(MAX_DIAGNOSTICS);
    }
}

pub(super) fn diagnostics(file: &File, src: &str) -> Vec<(Span, String)> {
    if !eligible(file, src) {
        return Vec::new();
    }
    let mut errors = Vec::new();
    // Compute the exact shared Rust guard once; original ordering and
    // aggregate diagnostic cap are preserved for all languages.
    let rust_guard = typed::rust_type_guards(file, src);
    typed::check_with_rust_guard(file, src, &mut errors, rust_guard);
    errors.truncate(MAX_DIAGNOSTICS);
    run_local_checks(
        file,
        src,
        &mut errors,
        &[
            script::check,
            python_calls::check,
            calls::check,
            go_const::check,
            go_literal_operators::check,
            go_return_arity::check,
            js_literal_numeric::check,
            immutable_assignments::check,
            c_calls::check,
            c_formals::check,
            kotlin_checks::check,
            kotlin_when::check,
            lua_semantic::check,
        ],
    );
    if errors.len() < MAX_DIAGNOSTICS {
        rust_types::check_with_rust_guard(file, src, &mut errors, rust_guard);
        errors.truncate(MAX_DIAGNOSTICS);
    }
    if errors.len() < MAX_DIAGNOSTICS {
        rust_return_shapes::check_with_rust_guard(file, src, &mut errors, rust_guard);
        errors.truncate(MAX_DIAGNOSTICS);
    }
    run_local_checks(
        file,
        src,
        &mut errors,
        &[
            rust_structs::check,
            rust_methods::check,
            rust_enums::check,
            managed_arithmetic::check,
            managed_calls::check,
            managed_constructors::check,
            managed_return_arity::check,
            closed_members::check,
        ],
    );
    finish(src, &mut errors);
    errors
}

/// Additional cross-file findings from the exact current caller and
/// bounded, verified project evidence. The caller holds a nonblocking
/// index guard; no cache mutation, index update, or rename decision.
pub(super) fn add_workspace_diagnostics(
    index: &Index,
    caller: &Source,
    open: &HashMap<String, Source>,
    errors: &mut Vec<(Span, String)>,
) {
    if errors.len() >= MAX_DIAGNOSTICS
        || !index.complete_for_semantic()
        || !eligible(&caller.file, &caller.text)
    {
        return;
    }
    workspace_calls::check(index, caller, open, errors);
    finish(&caller.text, errors);
}
