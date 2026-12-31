//! JavaScript, TypeScript, JSX, HTML, CSS and JSON.
mod css;
mod html;
mod js;
mod jslex;
mod json;
pub(super) use json::MISSING_COMMA_MESSAGE;
#[cfg(test)]
mod tests;

use super::model::File;
use crate::scan::Lang;

pub fn parse(lang: Lang, src: &str) -> File {
    match lang {
        Lang::Html => html::parse(src),
        Lang::Css => css::parse(src),
        Lang::Json => json::parse(src),
        _ => js::parse(lang, src),
    }
}
pub fn keywords(lang: Lang) -> &'static [&'static str] {
    match lang {
        Lang::JS | Lang::Jsx => js::KEYWORDS,
        _ => &[],
    }
}
pub fn builtins(lang: Lang) -> &'static [&'static str] {
    match lang {
        Lang::JS | Lang::Jsx => js::BUILTINS,
        Lang::Html => html::BUILTINS,
        Lang::Css => css::BUILTINS,
        _ => &[],
    }
}

/// Machine-made code. Its one-letter names would only be in the way of what
/// people look for, so nothing in it is declared.
fn minified(src: &str) -> bool {
    src.len() > 5000 && src.len() / (src.matches('\n').count() + 1) > 400
}

/// A contextual completion edit limited to one statically recognized word.
/// No resolver, workspace data, or schema is needed for these candidates.
pub(super) struct ContextCompletion<'a> {
    pub start: u32,
    pub end: u32,
    pub candidates: Vec<&'a str>,
    pub kind: u8,
    pub detail: Option<&'static str>,
}

pub(super) fn contextual_completion<'a>(
    file: &File,
    src: &'a str,
    offset: u32,
    lang: Lang,
) -> Option<ContextCompletion<'a>> {
    match lang {
        Lang::Html => html::idref_completion(file, src, offset)
            .or_else(|| html::completion(file, src, offset)),
        Lang::Json => {
            json::key_completion(file, src, offset).or_else(|| json::completion(file, src, offset))
        }
        Lang::Css => css::value_completion(file, src, offset),
        _ => None,
    }
}
