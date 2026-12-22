//! The two pages a sign-in's browser tab can end on: "signed in" and "not completed".
//!
//! A page tells the user to go back to the app and nothing else. It never holds the key, the
//! code or the reason for a failure: the key belongs to the app alone, and the app is where the
//! user reads what went wrong. Its text is translated (`auth.page…` in `src/shared/locales/`),
//! in the language the app is set to.

use openchat_core::i18n::current_locale;
use openchat_core::{APP_NAME, t};

/// `text` with the five characters that mean something to HTML written as numeric character
/// references, so that it is text wherever it is put: between tags or in a quoted attribute.
fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' | '<' | '>' | '"' | '\'' => out.push_str(&format!("&#{};", c as u32)),
            _ => out.push(c),
        }
    }
    out
}

/// The page the browser tab ends on. No script, no external resources.
fn result_page(title: &str, body: &str) -> String {
    format!(
        "<!doctype html><html lang=\"{lang}\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>{title}</title>\
         <style>body{{font:16px/1.5 system-ui,sans-serif;display:grid;place-items:center;min-height:100vh;margin:0;\
         background:#16161a;color:#e8e8ee}}main{{text-align:center;padding:24px}}h1{{font-size:20px;margin:0 0 8px}}\
         p{{margin:0;color:#a0a0b0}}</style></head>\
         <body><main><h1>{title}</h1><p>{body}</p></main></body></html>",
        lang = escape_html(current_locale()),
        title = escape_html(title),
        body = escape_html(body),
    )
}

/// The page for everything but a completed sign-in: the user declined, the exchange failed, or
/// the request is not one this server takes. It is the same page in every case and gives no
/// reason.
pub(super) fn failed_page() -> String {
    result_page(&t!("auth.pageFailedTitle"), &t!("auth.pageFailedBody", app = APP_NAME))
}

/// The page for a completed sign-in: the app has the key, the tab can be closed.
pub(super) fn done_page() -> String {
    result_page(&t!("auth.pageDoneTitle"), &t!("auth.pageDoneBody", app = APP_NAME))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_result_page_escapes_what_it_is_given_and_loads_nothing() {
        let page = result_page("a <b> & \"c\"", "it's");
        assert!(page.starts_with("<!doctype html><html lang=\""));
        assert!(page.contains("<title>a &#60;b&#62; &#38; &#34;c&#34;</title>"));
        assert!(page.contains("<h1>a &#60;b&#62; &#38; &#34;c&#34;</h1><p>it&#39;s</p>"));
        assert!(!page.contains("<script") && !page.contains("http"));
        assert!(page.contains("<style>body{font:16px/1.5 system-ui,sans-serif;"));
    }
}
