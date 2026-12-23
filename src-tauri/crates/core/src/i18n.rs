//! The user-facing strings of the Rust side: menu labels, native dialogs, and the messages of
//! the errors the user is shown. The dictionaries are the page's (`src/shared/locales/*.js`,
//! read out when the crate is built, see [`crate::shared`]), so a key means the same on both
//! sides, and a new key is added to every locale there.
//!
//! This module is the Rust twin of `src/shared/i18n.js`: the lookup, the fallbacks, the filling
//! of placeholders and [`resolve_locale`] follow the same rules there and here, and a change to
//! one belongs in the other.
//!
//! # The current locale is one value for the whole process
//!
//! The page resolves the locale and tells this side ([`set_locale`]); until it has, the locale
//! is English. Every thread reads the same value, so:
//!
//! - Only the app calls [`set_locale`]: at startup, and when the user changes the language.
//! - A test must not call it. Tests run side by side in one process, and one that changed the
//!   locale would change the strings every other test sees. A test that needs a named locale
//!   uses the private `translate`; a test of another crate compares with what [`t`] or
//!   [`t_with`] returns, whatever the locale is.

use crate::shared::locales;
use std::sync::RwLock;

/// The locale every lookup uses. A code out of the table, so it is always a known one.
static CURRENT: RwLock<&'static str> = RwLock::new("en");

/// `code` as the table's own key, if it is the code of a locale there is a dictionary for.
fn known(code: &str) -> Option<&'static str> {
    locales().get_key_value(code).map(|(key, _)| key.as_str())
}

/// The locale to use, given the language setting (`system`, a locale code, or nothing) and the
/// system's BCP-47 language tag. A setting that names a supported locale wins; otherwise the
/// tag's language decides, and what no dictionary covers is English.
///
/// This mirrors `resolveLocale` of `src/shared/i18n.js`, which the page uses: the two must give
/// the same answer for the same input, or the menu and the page disagree on the language. A new
/// locale is added to both.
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

/// Make `code` the locale of the whole process. A code there is no dictionary for becomes
/// English. For the app only, never for a test (see the module's documentation).
pub fn set_locale(code: &str) {
    *CURRENT.write().unwrap() = known(code).unwrap_or("en");
}

/// The code of the locale the process is in: one of the supported ones, `en` until
/// [`set_locale`] was called.
pub fn current_locale() -> &'static str {
    *CURRENT.read().unwrap()
}

/// The string for `key` in the current locale (English where the locale lacks
/// it; the key itself where nobody has it, so a missed one is visible).
pub fn t(key: &str) -> String {
    translate(current_locale(), key, &[])
}

/// The string for `key` like [`t`], with each `{name}` placeholder replaced by the value
/// `params` has for that name. The macro [`t!`](crate::t!) writes this call.
pub fn t_with(key: &str, params: &[(&str, &str)]) -> String {
    translate(current_locale(), key, params)
}

/// The lookup itself, in a named locale. Private: the app's strings are in the current locale.
/// This crate's tests call it, since they must not change that one.
fn translate(locale: &str, key: &str, params: &[(&str, &str)]) -> String {
    let all = locales();
    let found = all.get(locale).and_then(|dict| dict.get(key)).or_else(|| all.get("en").and_then(|dict| dict.get(key)));
    let Some(template) = found else { return key.to_owned() };
    if params.is_empty() {
        return template.clone();
    }
    fill(template, params)
}

/// `template` with its `{name}` placeholders filled in. One pass: a value is put in as it is,
/// never scanned for placeholders itself. A placeholder `params` has no value for stays as it
/// is written.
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

/// The user-facing string for a key, in the current locale: `t!("key")`, or
/// `t!("key", name = value, …)` to fill the string's `{name}` placeholders, with any `Display`
/// values. The key is one of `src/shared/locales/en.js`; `tests/i18n.test.js` checks that every
/// literal key passed here exists in every locale.
///
/// `use openchat_core::t;` imports this macro together with the function [`t`](crate::i18n::t),
/// which is the form without placeholders.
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
    fn a_supported_setting_wins_and_the_system_tag_decides_otherwise() {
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
