//! Types of variables that are declared by assignment. A variable has a type
//! only if everything that is ever assigned to it agrees.
use crate::code::model::{File, Kind};
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq)]
pub enum Ty {
    Unknown,
    /// `None` or `nil`: says nothing about the other values.
    Nothing,
    Name(Box<str>),
    /// What the function of this name returns, or the class of this name.
    Call(Box<str>),
    /// A member of a value of the first type, or what calling it returns.
    Member(Box<Ty>, Box<str>, bool),
    /// Whatever type another symbol has.
    Same(usize),
}

impl Ty {
    pub fn name(s: impl Into<Box<str>>) -> Self {
        Ty::Name(s.into())
    }
}

#[derive(Default)]
pub struct Types {
    seen: HashMap<usize, Vec<Ty>>,
}

const DEPTH: usize = 16;

impl Types {
    pub fn note(&mut self, symbol: usize, ty: Ty) {
        let list = self.seen.entry(symbol).or_default();
        if !list.contains(&ty) && list.len() < 8 {
            list.push(ty);
        }
    }

    /// Fill in the types of symbols that have no declared one.
    pub fn apply(&self, file: &mut File) {
        // Only what is declared here or imported from somewhere counts as a
        // callee: a method of an unrelated class does not stand in for a builtin.
        let mut known: HashMap<&str, bool> = HashMap::new();
        for s in &file.symbols {
            if s.kind.is_type() || s.kind.is_callable() || s.kind == Kind::Import {
                let method = s.kind.is_callable() && !s.container.is_empty();
                if !method {
                    *known.entry(&s.name).or_default() |= s.kind.is_type();
                }
            }
        }
        let call = |name: &str| match known.get(name) {
            Some(true) => Ty::name(name),
            Some(false) => Ty::name(format!("{name}()")),
            None => Ty::Unknown,
        };
        let mut done = HashMap::new();
        let mut found: Vec<(usize, Box<str>)> = Vec::new();
        for &id in self.seen.keys() {
            if !file.symbols[id].ty.is_empty() {
                continue;
            }
            if let Ty::Name(name) = self.resolve(file, id, 0, &call, &mut done) {
                found.push((id, name));
            }
        }
        for (id, name) in found {
            file.symbols[id].ty = name;
        }
    }

    fn resolve(
        &self,
        file: &File,
        id: usize,
        depth: usize,
        call: &dyn Fn(&str) -> Ty,
        done: &mut HashMap<usize, Ty>,
    ) -> Ty {
        if !file.symbols[id].ty.is_empty() {
            return Ty::Name(file.symbols[id].ty.clone());
        }
        if let Some(known) = done.get(&id) {
            return known.clone();
        }
        if depth > DEPTH {
            return Ty::Unknown;
        }
        // Cyclic assignments such as `a = b; b = a` add nothing.
        done.insert(id, Ty::Nothing);
        let mut result = match self.seen.contains_key(&id) {
            true => Ty::Nothing,
            false => Ty::Unknown,
        };
        for ty in self.seen.get(&id).into_iter().flatten() {
            let ty = match ty {
                Ty::Same(other) => self.resolve(file, *other, depth + 1, call, done),
                Ty::Call(name) => call(name),
                Ty::Member(of, name, called) => {
                    let of = match &**of {
                        Ty::Same(id) => self.resolve(file, *id, depth + 1, call, done),
                        Ty::Call(name) => call(name),
                        Ty::Member(..) => Ty::Unknown,
                        other => other.clone(),
                    };
                    match of {
                        Ty::Name(of) if of.len() < 100 => {
                            let mark = if *called { "()" } else { "" };
                            Ty::name(format!("{of}::{name}{mark}"))
                        }
                        _ => Ty::Unknown,
                    }
                }
                other => other.clone(),
            };
            result = match (result, ty) {
                (a, Ty::Nothing) => a,
                (Ty::Nothing, b) => b,
                (a, b) if a == b => a,
                _ => Ty::Unknown,
            };
        }
        done.insert(id, result.clone());
        result
    }
}
