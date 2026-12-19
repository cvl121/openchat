//! The Rust twin of src/shared/i18n.js: the same dictionaries (build.rs reads
//! them out of src/shared/locales/), the same lookup. Used for menu labels and
//! for the messages of errors the user is shown.
//!
//! The current locale is one value for the whole process, as it is on the
//! page: the page resolves it and tells this side (`set_locale`).

use crate::shared::locales;
use std::sync::RwLock;

static CURRENT: RwLock<&'static str> = RwLock::new("en");

fn known(code: &str) -> Option<&'static str> {
    locales().get_key_value(code).map(|(key, _)| key.as_str())
}

/// Map the settings value (`system` or a locale code) plus a BCP-47 system
/// tag onto a supported locale.
pub fn resolve_locale(setting: Option<&str>, system_tag: &str) -> &'static str {
    if let Some(code) = setting.filter(|s| *s != "system").and_then(known) {
        return code;
    }
    let tag = system_tag.to_lowercase();
    if tag.starts_with("es") {
        "es"
    } else if tag.starts_with("zh") {
        "zh-CN"
    } else if tag.starts_with("ja") {
        "ja"
    } else {
        "en"
    }
}

pub fn set_locale(code: &str) {
    *CURRENT.write().unwrap() = known(code).unwrap_or("en");
}

pub fn current_locale() -> &'static str {
    *CURRENT.read().unwrap()
}

/// The string for `key` in the current locale (English where the locale lacks
/// it; the key itself where nobody has it, so a missed one is visible).
pub fn t(key: &str) -> String {
    translate(current_locale(), key, &[])
}

/// The same, with `{name}` placeholders filled in.
pub fn t_with(key: &str, params: &[(&str, &str)]) -> String {
    translate(current_locale(), key, params)
}

/// The lookup itself, in a named locale: what tests use, since the current
/// locale belongs to the whole process.
pub fn translate(locale: &str, key: &str, params: &[(&str, &str)]) -> String {
    let all = locales();
    let found = all.get(locale).and_then(|dict| dict.get(key)).or_else(|| all.get("en").and_then(|dict| dict.get(key)));
    let Some(template) = found else { return key.to_owned() };
    if params.is_empty() {
        return template.clone();
    }
    fill(template, params)
}

/// One pass: a value is put in as it is, never scanned for placeholders itself.
fn fill(template: &str, params: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let name_len = after.bytes().take_while(|b| b.is_ascii_alphanumeric() || *b == b'_').count();
        let closed = name_len > 0 && after.as_bytes().get(name_len) == Some(&b'}');
        let value = closed.then(|| params.iter().find(|(name, _)| *name == &after[..name_len])).flatten();
        match value {
            Some((_, value)) => {
                out.push_str(value);
                rest = &after[name_len + 1..];
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// `t!("key")`, or `t!("key", name = value, …)` with any `Display` values.
#[macro_export]
macro_rules! t {
    ($key:expr) => {
        $crate::i18n::t($key)
    };
    ($key:expr, $($name:ident = $value:expr),+ $(,)?) => {
        $crate::i18n::t_with($key, &[$((stringify!($name), &$value.to_string())),+])
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looks_up_falls_back_and_fills() {
        assert_eq!(translate("en", "common.save", &[]), "Save");
        assert_eq!(translate("es", "common.save", &[]), "Guardar");
        assert_eq!(translate("xx", "common.save", &[]), "Save");
        assert_eq!(translate("en", "no.such.key", &[]), "no.such.key");
        assert_eq!(
            translate("en", "errors.updateCheckFailed", &[("status", "403")]),
            crate::shared::locales()["en"]["errors.updateCheckFailed"].replace("{status}", "403")
        );
    }

    #[test]
    fn fill_is_one_pass_and_leaves_unknown_placeholders() {
        assert_eq!(fill("a {x} b {y} c", &[("x", "{y}"), ("y", "2")]), "a {y} b 2 c");
        assert_eq!(fill("{unknown} {x}", &[("x", "$1")]), "{unknown} $1");
        assert_eq!(fill("{ x } {} {x", &[("x", "1")]), "{ x } {} {x");
        assert_eq!(fill("日本{x}語", &[("x", "の")]), "日本の語");
    }

    #[test]
    fn resolves_the_locale_like_the_page() {
        assert_eq!(resolve_locale(Some("ja"), "en-US"), "ja");
        assert_eq!(resolve_locale(Some("system"), "es-MX"), "es");
        assert_eq!(resolve_locale(None, "zh-Hant-TW"), "zh-CN");
        assert_eq!(resolve_locale(Some("klingon"), "JA-jp"), "ja");
        assert_eq!(resolve_locale(Some("system"), "fr-FR"), "en");
    }

    #[test]
    fn macro_takes_display_values() {
        let expected = t_with("errors.updateCheckFailed", &[("status", "500")]);
        assert_eq!(crate::t!("errors.updateCheckFailed", status = 500), expected);
        assert_eq!(crate::t!("common.cancel"), t("common.cancel"));
    }
}
