//! Conservative PHP 8 relative static return navigation. A shortened
//! indexed type spelling is only a veto, not a proof of a called class.
//! Positive candidates require exact same-source declarations and calls.
use super::{CallType, Def, Found, Resolver, DEPTH};
use crate::{
    code::model::{Kind, ScopeKind, Symbol, NONE},
    scan::Lang,
};

#[derive(Clone, Copy)]
struct Class {
    id: usize,
    open: usize,
    parent: Option<usize>,
    final_: bool,
}

impl Resolver<'_> {
    fn php_static_method(s: &Symbol) -> bool {
        s.kind.is_callable() && s.ty.as_ref() == "static"
    }

    /// A name-only search may only veto unknown relative-static results,
    /// never identify a return type. Keep the lookup bounded.
    pub(super) fn php_static_named_candidate(&self, name: &str) -> bool {
        if self.source.file.symbols.len() <= 4096
            && self
                .source
                .file
                .symbols
                .iter()
                .any(|s| s.name.eq_ignore_ascii_case(name) && Self::php_static_method(s))
        {
            return true;
        }
        let mut count = 0usize;
        for (i, key) in self.index.files_with(name).enumerate() {
            let Some(e) = self.index.entries.get(key) else {
                return true;
            };
            if e.lang != Lang::Php {
                continue;
            }
            count = count.saturating_add(e.symbols.len());
            if i >= 64 || count > 8192 {
                return true;
            }
            if e.symbols
                .iter()
                .any(|s| s.name.as_ref() == name && Self::php_static_method(s))
            {
                return true;
            }
        }
        false
    }

    pub(super) fn php_static_marker(&self, d: &Def) -> bool {
        let Some(s) = d.symbol.as_ref() else {
            return false;
        };
        if Self::php_static_method(s) {
            return true;
        }
        if !s.kind.is_value() {
            return false;
        }
        if s.ty.is_empty() && d.key == self.source.key {
            // A dynamic first assignment may have lost its inferred type.
            // The ordinary raw member-call spelling can still veto the
            // name-only fallback without authorizing a target.
            let f = &self.source.file;
            let start = f.tokens.partition_point(|t| t.start < s.full.0);
            let end = f.tokens.partition_point(|t| t.end <= s.full.1);
            if end.saturating_sub(start) <= 128
                && (start + 1..end).any(|i| {
                    matches!(self.text(i - 1), "::" | "->" | "?->")
                        && self.modern_ident(i)
                        && self.text(i + 1) == "("
                        && self.php_static_named_candidate(self.text(i))
                })
            {
                return true;
            }
            // A conflicting ordinary assignment can erase the inferred
            // type. Within a small document, recognize a later literal
            // member-call assignment to this exact binding as a veto too.
            // Never infer a positive receiver from assignment history.
            if f.tokens.len() <= 4096
                && f.symbols.iter().any(Self::php_static_method)
                && (0..f.tokens.len()).any(|i| {
                    self.text(i).strip_prefix('$') == Some(s.name.as_ref())
                        && self.text(i + 1) == "="
                        && matches!(self.text(i + 3), "::" | "->" | "?->")
                        && self.modern_ident(i + 4)
                        && self.text(i + 5) == "("
                        && f.lookup(&s.name, f.scope_of[i], f.tokens[i].start, |t| {
                            t.kind.is_value()
                        })
                        .is_some_and(|id| f.symbols[id].at == s.at)
                        && self.php_static_named_candidate(self.text(i + 4))
                })
            {
                return true;
            }
        }
        if !s.ty.contains("::") {
            return false;
        }
        let mut parts = s.ty.split("::");
        let Some(owner) = parts.next() else {
            return false;
        };
        let mut owner = owner.to_owned();
        for part in parts.take(4) {
            if let Some(name) = part.strip_suffix("()") {
                let candidates = self.members(&[owner.as_str().into()], Some(name));
                if candidates
                    .iter()
                    .any(|d| d.symbol.as_ref().is_some_and(Self::php_static_method))
                    || candidates.is_empty() && self.php_static_named_candidate(name)
                {
                    return true;
                }
            }
            owner.push_str("::");
            owner.push_str(part);
        }
        false
    }

    fn php_plain_source(&self) -> bool {
        let f = &self.source.file;
        f.lang == Lang::Php
            && self.source.text.len() <= 256 * 1024
            && f.tokens.len() <= 32768
            && f.symbols.len() <= 4096
            && f.errors.is_empty()
            && !f.rename_incomplete
            && !f.rename_member_incomplete
            && !f
                .symbols
                .iter()
                .any(|s| matches!(s.kind, Kind::Import | Kind::Module))
            && !(0..f.tokens.len()).any(|i| self.text(i) == "#[")
    }

    /// Exact unqualified class identity, including PHP's case-insensitive
    /// nominal spelling. Indexed duplicates are a veto only.
    fn php_unique_class(&self, name: &str) -> Option<usize> {
        let f = &self.source.file;
        let mut here = f.symbols.iter().enumerate().filter(|(_, s)| {
            (s.kind.is_type() || s.kind == Kind::Import) && s.name.eq_ignore_ascii_case(name)
        });
        let (id, s) = here.next()?;
        if here.next().is_some()
            || s.kind != Kind::Class
            || s.name.as_ref() != name
            || s.scope != 0
            || s.rename_unsafe
            || s.import.is_some()
        {
            return None;
        }
        let mut seen = 0usize;
        for (i, (key, e)) in self.related().enumerate() {
            seen = seen.saturating_add(e.symbols.len() + e.hidden.len());
            if i >= 64 || seen > 8192 {
                return None;
            }
            if key != &self.source.key
                && e.symbols
                    .iter()
                    .chain(&e.hidden)
                    .any(|s| s.kind.is_type() && s.name.eq_ignore_ascii_case(name))
            {
                return None;
            }
        }
        Some(id)
    }

    fn php_same_target(&self, found: &Found, id: usize) -> bool {
        found.certain
            && matches!(found.defs.as_slice(), [d] if d.key == self.source.key
            && d.symbol.as_ref().is_some_and(|s| s.at == self.source.file.symbols[id].at
                && s.kind == self.source.file.symbols[id].kind))
    }

    /// Exact plain class header. A final child may inherit from one
    /// same-source ordinary base; deeper, qualified or mixed inheritance
    /// and aliases are not recognized in this first proof.
    fn php_class_shape(&self, id: usize) -> Option<Class> {
        let f = &self.source.file;
        let s = f.symbols.get(id)?;
        let i = f.tokens.binary_search_by_key(&s.full.0, |t| t.start).ok()?;
        let n = f.tokens.binary_search_by_key(&s.at.0, |t| t.start).ok()?;
        let final_ = self.text(i) == "final";
        let kw = i + usize::from(final_);
        if self.text(kw)!="class" || kw+1!=n || !self.modern_ident(n)
            || f.declaration(n)!=Some(id) || f.scope_of.get(i).copied()!=Some(0)
            // PHP's parser does not declare ordinary statement blocks as
            // class scopes. A conditional/nested class is not this proof.
            || (0..i).any(|j| matches!(self.text(j), "(" | "[" | "{")
                && f.mate[j]!=NONE && f.mate[j] as usize>=i)
        {
            return None;
        }
        let (open, parent) = if self.text(n + 1) == "extends"
            && self.modern_ident(n + 2)
            && self.text(n + 3) == "{"
            && s.bases.len() == 1
            && s.bases[0].as_ref() == self.text(n + 2)
        {
            (n + 3, Some(n + 2))
        } else if self.text(n + 1) == "{" && s.bases.is_empty() {
            (n + 1, None)
        } else {
            return None;
        };
        let close = self.modern_pair(open, "{", "}")?;
        if f.tokens[close].end!=s.full.1
            // Trait imports and use-site declarations are deliberately
            // not part of this ordinary class witness.
            || (open+1..close).any(|j| self.text(j).eq_ignore_ascii_case("use"))
        {
            return None;
        }
        Some(Class {
            id,
            open,
            parent,
            final_,
        })
    }

    fn php_direct_method(&self, class: Class, name: &str) -> Option<Option<usize>> {
        let f = &self.source.file;
        let nominal = &f.symbols[class.id];
        let mut found = None;
        for (i, s) in f.symbols.iter().enumerate() {
            if s.container == nominal.name
                && s.kind.is_callable()
                && s.name.eq_ignore_ascii_case(name)
                && nominal.full.0 <= s.at.0
                && s.at.1 <= nominal.full.1
            {
                let scope = f.scopes.get(s.scope as usize)?;
                if scope.kind != ScopeKind::Type
                    || scope.span.0 != f.tokens[class.open].start
                    || s.kind != Kind::Method
                    || s.name.as_ref() != name
                    || found.is_some()
                {
                    return None;
                }
                found = Some(i);
            }
        }
        Some(found)
    }

    /// Public/default direct ordinary method with intact header; the
    /// optional static function proof requires exact return syntax.
    fn php_public_method(&self, id: usize, factory: bool) -> bool {
        let f = &self.source.file;
        let s = &f.symbols[id];
        let Some(mut i) = f.tokens.binary_search_by_key(&s.full.0, |t| t.start).ok() else {
            return false;
        };
        let Some(n) = f.tokens.binary_search_by_key(&s.at.0, |t| t.start).ok() else {
            return false;
        };
        let mut public = false;
        let mut static_ = false;
        while i < n {
            match self.text(i) {
                "public" if !public => public = true,
                "static" if !static_ => static_ = true,
                "function" => break,
                _ => return false,
            }
            i += 1;
        }
        if self.text(i) != "function"
            || i + 1 != n
            || !self.modern_ident(n)
            || f.declaration(n) != Some(id)
            || s.private
            || s.rename_unsafe
        {
            return false;
        }
        if !factory {
            return true;
        }
        static_
            && Self::php_static_method(s)
            && self.modern_pair(n + 1, "(", ")") == Some(n + 2)
            && self.text(n + 3) == ":"
            && self.text(n + 4) == "static"
            && self.text(n + 5) == "{"
            && self
                .modern_pair(n + 5, "{", "}")
                .is_some_and(|z| f.tokens[z].end == s.full.1)
    }

    pub(super) fn php_static_call(
        &self,
        callee: usize,
        found: &Found,
        depth: usize,
    ) -> Option<CallType> {
        if depth > DEPTH
            || !self.php_plain_source()
            || callee < 2
            || self.text(callee - 1) != "::"
            || !self.modern_ident(callee - 2)
            || !self.modern_ident(callee)
            || self.modern_pair(callee + 1, "(", ")") != Some(callee + 2)
            || callee >= 3 && matches!(self.text(callee - 3), "::" | "->" | "?->" | "\\")
        {
            return None;
        }
        let name = self.text(callee - 2);
        let id = self.php_unique_class(name)?;
        if !self.php_same_target(&self.resolve_at(callee - 2, depth + 1), id) {
            return None;
        }
        let class = self.php_class_shape(id)?;
        let parent = if let Some(base) = class.parent {
            let base_id = self.php_unique_class(self.text(base))?;
            if !self.php_same_target(&self.resolve_at(base, depth + 1), base_id) {
                return None;
            }
            let base_class = self.php_class_shape(base_id)?;
            if base_class.final_ || base_class.parent.is_some() {
                return None;
            }
            Some(base_class)
        } else {
            None
        };
        let method = self.text(callee);
        let method_id = if let Some(own) = self.php_direct_method(class, method)? {
            own
        } else {
            // Only exact final children can inherit this candidate; the
            // result of a nonfinal own-class call remains read-only static
            // type information, not a runtime dispatch/rename guarantee.
            if !class.final_ {
                return None;
            }
            self.php_direct_method(parent?, method)??
        };
        if !self.php_same_target(found, method_id) || !self.php_public_method(method_id, true) {
            return None;
        }
        Some(CallType {
            key: self.source.key.clone(),
            nominal: self.source.file.symbols[id].at,
            name: name.into(),
        })
    }

    /// A positive assigned result needs an unconditional top-level
    /// statement, not merely adjacent tokens. Skip completed balanced
    /// declaration/expression groups, and decline any top-level control,
    /// labels or alternative block syntax before the assignment.
    fn php_simple_assignment(&self, n: usize, receiver: usize) -> bool {
        let f = &self.source.file;
        if !self.php_plain_source()
            || f.scope_of.get(n).copied() != Some(0)
            || f.scope_of.get(receiver).copied() != Some(0)
            || n.checked_sub(1)
                .is_some_and(|i| !matches!(self.text(i), ";" | "}" | "<?php"))
        {
            return false;
        }
        let mut i = 0;
        while i < n {
            let word = self.text(i);
            if matches!(word, "(" | "[" | "{" | "#[") {
                let Some(&mate) = f.mate.get(i) else {
                    return false;
                };
                if mate == NONE || mate as usize <= i || mate as usize >= n {
                    return false;
                }
                i = mate as usize + 1;
                continue;
            }
            if matches!(
                word.to_ascii_lowercase().as_str(),
                "if" | "elseif"
                    | "else"
                    | "endif"
                    | "for"
                    | "endfor"
                    | "foreach"
                    | "endforeach"
                    | "while"
                    | "endwhile"
                    | "do"
                    | "switch"
                    | "endswitch"
                    | "case"
                    | "default"
                    | "try"
                    | "catch"
                    | "finally"
                    | "goto"
                    | "return"
                    | "throw"
                    | "break"
                    | "continue"
                    | "include"
                    | "include_once"
                    | "require"
                    | "require_once"
                    | "extract"
                    | "parse_str"
                    | "eval"
                    | "class_alias"
                    | ":"
            ) {
                return false;
            }
            i += 1;
        }
        true
    }

    /// PHP variables are mutable. Only the immediate, unqualified use
    /// following the exact initializer is a positive call-site witness.
    /// Copied, reassigned, foreign and later uses are intentionally omitted.
    pub(super) fn php_static_initializer(
        &self,
        d: &Def,
        receiver: usize,
        depth: usize,
    ) -> Option<CallType> {
        let f = &self.source.file;
        let s = d.symbol.as_ref()?;
        if d.key != self.source.key || s.kind != Kind::Variable {
            return None;
        }
        let n = f
            .tokens
            .binary_search_by_key(&s.at.0.saturating_sub(1), |t| t.start)
            .ok()?;
        if self.text(n).strip_prefix('$') != Some(s.name.as_ref())
            || f.tokens[n].start != s.full.0
            || self.text(n + 1) != "="
            || self.text(n + 3) != "::"
            || self.text(n + 7) != ";"
            || receiver != n + 8
            || self.text(receiver) != self.text(n)
            || f.tokens.get(n + 6)?.end != s.full.1
            || !matches!(self.text(receiver + 1), "->" | "?->")
            || !self.php_simple_assignment(n, receiver)
        {
            return None;
        }
        let decl = f.declaration(n)?;
        if f.symbols[decl].at != s.at {
            return None;
        }
        let mut written = s.ty.split("::");
        if written.next() != Some(self.text(n + 2))
            || written.next().and_then(|x| x.strip_suffix("()")) != Some(self.text(n + 4))
            || written.next().is_some()
        {
            return None;
        }
        let callee = n + 4;
        let found = self.resolve_at(callee, depth + 1);
        self.php_static_call(callee, &found, depth + 1)
    }

    /// Ordinary parentheses must not erase a recognized call origin.
    /// Complex groups containing a known static call are a veto only.
    pub(super) fn php_static_group(
        &self,
        open: usize,
        close: usize,
        depth: usize,
    ) -> Option<super::Receiver> {
        use super::Receiver;
        if depth >= DEPTH
            || close.saturating_sub(open) > 128
            || self.modern_pair(open, "(", ")") != Some(close)
            || open.checked_sub(1).is_some_and(|i| {
                !matches!(
                    self.text(i),
                    "=" | "(" | "[" | "{" | "}" | "," | ";" | "return" | "=>" | "<?php"
                )
            })
        {
            return None;
        }
        let first = open + 1;
        let exact = close == first + 5
            && self.text(first + 1) == "::"
            && self.modern_pair(first + 3, "(", ")") == Some(first + 4)
            || close == first + 1
                && self
                    .source
                    .file
                    .tokens
                    .get(first)
                    .is_some_and(|t| t.kind == super::Tk::Ident)
            || self.text(first) == "(" && self.modern_pair(first, "(", ")") == Some(close - 1);
        if exact {
            match self.receiver(close - 1, depth + 1) {
                Receiver::CallDerived(ty) => return Some(Receiver::CallDerived(ty)),
                Receiver::Types(types)
                    if close == first + 5
                        && types.len() == 1
                        && self.modern_ident(first)
                        && self.modern_ident(first + 2) =>
                {
                    // An exact ordinary non-static-return factory in this
                    // source needs no relative-static veto merely because an
                    // unrelated class has a same-named static-return method.
                    // Preserve the prior grouping path, without inventing
                    // any new navigation or rename authority.
                    let called = self.resolve_at(first, depth + 1);
                    let callee = self.resolve_at(first + 2, depth + 1);
                    if called.certain
                        && callee.certain
                        && matches!(called.defs.as_slice(),[d] if d.key==self.source.key
                            && d.symbol.as_ref().is_some_and(|s| s.kind==Kind::Class
                                && s.name.as_ref()==self.text(first)))
                        && matches!(callee.defs.as_slice(),[d] if d.key==self.source.key
                            && d.symbol.as_ref().is_some_and(|s| s.kind==Kind::Method
                                && s.container.as_ref()==self.text(first)
                                && !Self::php_static_method(s)
                                && s.ty.as_ref()==types[0].as_ref()))
                        && self.php_unique_class(self.text(first)).is_some()
                        && self.php_unique_class(&types[0]).is_some()
                    {
                        return None;
                    }
                }
                _ => {}
            }
        }
        if (first + 1..close).any(|i| {
            matches!(self.text(i - 1), "::" | "->" | "?->")
                && self.modern_ident(i)
                && self.text(i + 1) == "("
                && self.php_static_named_candidate(self.text(i))
        }) {
            Some(Receiver::CallDerived(None))
        } else {
            None
        }
    }

    pub(super) fn php_static_members(&self, ty: &CallType, name: Option<&str>) -> Vec<Def> {
        if ty.key != self.source.key {
            return Vec::new();
        }
        let f = &self.source.file;
        let Some(id) = f.first_at(ty.nominal.0) else {
            return Vec::new();
        };
        if f.symbols[id].at != ty.nominal || f.symbols[id].name != ty.name {
            return Vec::new();
        }
        let Some(class) = self.php_class_shape(id) else {
            return Vec::new();
        };
        let nominal = &f.symbols[id];
        let mut counts = std::collections::HashMap::<String, usize>::new();
        for s in &f.symbols {
            if s.kind.is_callable()
                && s.container == ty.name
                && nominal.full.0 <= s.at.0
                && s.at.1 <= nominal.full.1
            {
                *counts.entry(s.name.to_ascii_lowercase()).or_default() += 1;
            }
        }
        f.symbols
            .iter()
            .enumerate()
            .filter(|(i, s)| {
                s.kind == Kind::Method
                    && s.container == ty.name
                    && nominal.full.0 <= s.at.0
                    && s.at.1 <= nominal.full.1
                    && f.scopes.get(s.scope as usize).is_some_and(|scope| {
                        scope.kind == ScopeKind::Type && scope.span.0 == f.tokens[class.open].start
                    })
                    && name.is_none_or(|n| s.name.as_ref() == n)
                    && counts.get(&s.name.to_ascii_lowercase()) == Some(&1)
                    && self.php_public_method(*i, false)
            })
            .map(|(i, _)| self.own(i))
            .collect()
    }
}
