//! tavern://…/uploads/<file> serves a file of the uploads folder
//! (attachments, generated images). Nothing else in the data folder is
//! served: settings, and whatever an older install left there, are not the
//! page's to fetch.
//!
//! The page builds the address with `window.tavern.files.uploadURL(file)`:
//! tavern://localhost/uploads%2F<file> (http://tavern.localhost/… on
//! Windows, where the webview knows custom schemes only that way). The
//! earlier form, tavern://data/uploads/<file>, is served too.

use crate::state::AppState;
use openchat_core::dataurl::image_mime;
use percent_encoding::percent_decode_str;
use std::path::{Path, PathBuf};
use tauri::http::{Request, Response, StatusCode};
use tauri::{Manager, UriSchemeContext, UriSchemeResponder};

/// The file a request's path names, if it is inside uploads/.
pub fn upload_path(data: &openchat_core::DataFolder, uri_path: &str) -> Option<PathBuf> {
    let decoded = percent_decode_str(uri_path).decode_utf8().ok()?;
    let relative = decoded.trim_start_matches('/');
    let file = data.resolve(relative).ok()?;
    let uploads = data.uploads_dir();
    (file != uploads && file.starts_with(&uploads)).then_some(file)
}

fn content_type(file: &Path) -> &'static str {
    let extension = file.extension().and_then(|e| e.to_str()).unwrap_or_default().to_lowercase();
    image_mime(&extension).unwrap_or("application/octet-stream")
}

fn not_found() -> Response<Vec<u8>> {
    Response::builder().status(StatusCode::NOT_FOUND).body(b"Not found".to_vec()).expect("a plain response")
}

pub fn handle<R: tauri::Runtime>(context: UriSchemeContext<'_, R>, request: Request<Vec<u8>>, responder: UriSchemeResponder) {
    let data = context.app_handle().state::<AppState>().data.clone();
    let uri_path = request.uri().path().to_owned();
    // Off the thread the webview calls on: an image can be several megabytes
    tauri::async_runtime::spawn_blocking(move || {
        let response = upload_path(&data, &uri_path).and_then(|file| Some((content_type(&file), std::fs::read(&file).ok()?))).map_or_else(
            not_found,
            |(mime, bytes)| {
                Response::builder()
                    .header("Content-Type", mime)
                    .header("X-Content-Type-Options", "nosniff")
                    .header("Cache-Control", "no-store")
                    .body(bytes)
                    .expect("a plain response")
            },
        );
        responder.respond(response);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use openchat_core::DataFolder;

    #[test]
    fn serves_uploads_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let data = DataFolder::new(dir.path());
        let uploads = data.uploads_dir();
        assert_eq!(upload_path(&data, "/uploads%2Fa%20b.png"), Some(uploads.join("a b.png")));
        assert_eq!(upload_path(&data, "/uploads/a.png"), Some(uploads.join("a.png")));
        assert_eq!(upload_path(&data, "/uploads/%E6%97%A5.png"), Some(uploads.join("日.png")));
        for refused in [
            "/user/settings.json",
            "/uploads",
            "/uploads/",
            "/uploads/../user/settings.json",
            "/uploads%2F..%2Fuser%2Fsettings.json",
            "/uploads/..%2F..%2Fetc%2Fpasswd",
            "/chats/Assistant/a.jsonl",
            "/",
            "",
            "/uploads/%FF",
        ] {
            assert_eq!(upload_path(&data, refused), None, "{refused}");
        }
    }

    #[test]
    fn images_get_their_type_and_the_rest_is_never_a_page() {
        assert_eq!(content_type(Path::new("a.PNG")), "image/png");
        assert_eq!(content_type(Path::new("a.jpeg")), "image/jpeg");
        assert_eq!(content_type(Path::new("a.html")), "application/octet-stream");
        assert_eq!(content_type(Path::new("noext")), "application/octet-stream");
    }
}
