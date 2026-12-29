//! JavaScript, TypeScript, JSX, HTML, CSS and JSON.
mod css;
mod html;
mod js;
mod jslex;
mod json;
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
