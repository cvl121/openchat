//! Update check against GitHub Releases. This only finds out that there is a
//! newer version and gives the page the release's address: no download, no
//! install (the app's updater does those, once the user asks).

use crate::error::{Error, Result};
use crate::http::{Fetch, Request};
use crate::shared::names::GITHUB_REPO;
use crate::version::compare_versions;
use serde::Serialize;
use std::cmp::Ordering;
use std::time::Duration;

pub fn releases_api() -> String {
    format!("https://api.github.com/repos/{GITHUB_REPO}/releases/latest")
}

pub fn releases_page() -> String {
    format!("https://github.com/{GITHUB_REPO}/releases/latest")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Update {
    pub version: String,
    pub url: String,
}

/// Whether a GitHub release object is an update worth reporting: `None` when
/// up to date, skipped, a draft or a prerelease.
pub fn evaluate_release(release: &serde_json::Value, current_version: &str, skipped_version: &str) -> Option<Update> {
    let tag = release.get("tag_name")?.as_str()?;
    let version = tag.strip_prefix(['v', 'V']).unwrap_or(tag);
    let flagged = |name: &str| release.get(name).is_some_and(|v| v.as_bool().unwrap_or(!v.is_null()));
    if version.is_empty() || flagged("draft") || flagged("prerelease") {
        return None;
    }
    if compare_versions(version, current_version) != Ordering::Greater {
        return None;
    }
    if !skipped_version.is_empty() && compare_versions(version, skipped_version) == Ordering::Equal {
        return None;
    }
    let url = release.get("html_url").and_then(|u| u.as_str()).filter(|u| !u.is_empty());
    Some(Update { version: version.to_owned(), url: url.map_or_else(releases_page, str::to_owned) })
}

/// Fetch the latest release and evaluate it. `None` when up to date.
pub async fn check_for_update(fetch: &dyn Fetch, current_version: &str, skipped_version: &str) -> Result<Option<Update>> {
    let request = Request::get(releases_api()).header("Accept", "application/vnd.github+json");
    let failed = |status: String| Error::new(crate::t!("errors.updateCheckFailed", status = status));
    let release: serde_json::Value = tokio::time::timeout(Duration::from_secs(15), async {
        let response = fetch.fetch(request).await?;
        if !response.ok() {
            return Err(failed(response.status.to_string()));
        }
        Ok(response.into_json().await?)
    })
    .await
    .map_err(|_| Error::new("The operation was aborted due to timeout"))??;
    Ok(evaluate_release(&release, current_version, skipped_version))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::{Response, fetch_fn};
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    #[test]
    fn a_newer_release_is_reported_with_version_and_url() {
        let update = evaluate_release(&json!({ "tag_name": "v1.1.0", "html_url": "https://example.com/release" }), "1.0.0", "");
        assert_eq!(update, Some(Update { version: "1.1.0".into(), url: "https://example.com/release".into() }));
        // No address of its own: the releases page
        assert_eq!(evaluate_release(&json!({ "tag_name": "v1.1.0" }), "1.0.0", "").unwrap().url, releases_page());
    }

    #[test]
    fn the_same_or_an_older_release_is_not_an_update() {
        assert_eq!(evaluate_release(&json!({ "tag_name": "v1.0.0" }), "1.0.0", ""), None);
        assert_eq!(evaluate_release(&json!({ "tag_name": "v0.9.0" }), "1.0.0", ""), None);
    }

    #[test]
    fn a_skipped_version_stays_silent_but_newer_ones_do_not() {
        assert_eq!(evaluate_release(&json!({ "tag_name": "v1.1.0" }), "1.0.0", "1.1.0"), None);
        assert_eq!(evaluate_release(&json!({ "tag_name": "v1.2.0" }), "1.0.0", "1.1.0").unwrap().version, "1.2.0");
    }

    #[test]
    fn drafts_prereleases_and_missing_tags_are_ignored() {
        assert_eq!(evaluate_release(&json!({ "tag_name": "v9.0.0", "draft": true }), "1.0.0", ""), None);
        assert_eq!(evaluate_release(&json!({ "tag_name": "v9.0.0", "prerelease": true }), "1.0.0", ""), None);
        assert_eq!(evaluate_release(&json!({}), "1.0.0", ""), None);
        assert_eq!(evaluate_release(&json!(null), "1.0.0", ""), None);
        assert!(evaluate_release(&json!({ "tag_name": "v9.0.0", "draft": false, "prerelease": false }), "1.0.0", "").is_some());
    }

    #[tokio::test]
    async fn fetches_the_releases_api_and_evaluates_the_payload() {
        let requested = Arc::new(Mutex::new(None));
        let seen = requested.clone();
        let fetch = fetch_fn(move |request: Request| {
            *seen.lock().unwrap() = Some((request.url.clone(), request.header_value("accept").map(str::to_owned)));
            async { Ok(Response::json(200, &json!({ "tag_name": "v2.0.0", "html_url": "https://example.com/v2" }))) }
        });
        let update = check_for_update(fetch.as_ref(), "1.0.0", "").await.unwrap();
        assert_eq!(update, Some(Update { version: "2.0.0".into(), url: "https://example.com/v2".into() }));
        let (url, accept) = requested.lock().unwrap().clone().unwrap();
        assert_eq!(url, releases_api());
        assert_eq!(accept.as_deref(), Some("application/vnd.github+json"));
    }

    #[tokio::test]
    async fn none_when_up_to_date_and_an_error_on_http_errors() {
        let ok = fetch_fn(|_| async { Ok(Response::json(200, &json!({ "tag_name": "v1.0.0" }))) });
        assert_eq!(check_for_update(ok.as_ref(), "1.0.0", "").await.unwrap(), None);

        let rate_limited = fetch_fn(|_| async { Ok(Response::text(403, "")) });
        let err = check_for_update(rate_limited.as_ref(), "1.0.0", "").await.unwrap_err();
        assert!(err.message().contains("HTTP 403"), "{err}");
    }
}
