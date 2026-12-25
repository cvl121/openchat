//! The `tavern://` protocol: how the page shows a file of the uploads folder (an attachment,
//! a generated image). The page has no access to the file system and its
//! Content-Security-Policy lets images come from this scheme only, so an `<img>` is given an
//! address of this scheme and the request arrives in [`handle`].
//!
//! `tavern` is only a name: the scheme's, and that of the page's bridge (`window.tavern`).
//!
//! Nothing but `uploads/` is served. The settings (with the API keys), the conversations, and
//! whatever else a data folder holds are not the page's to fetch, whatever path it asks for.
//!
//! The page builds the address with `window.tavern.files.uploadURL(file)`:
//! `tavern://localhost/uploads%2F<file>` (`http://tavern.localhost/…` on Windows, where the
//! webview knows custom schemes only in that form). Only the path of a request is read. The
//! host is not looked at, so an address with another host and the same path names the same
//! file.

use crate::state::AppState;
use openchat_core::image_types::image_mime;
use percent_encoding::percent_decode_str;
use std::path::{Path, PathBuf};
use tauri::http::{Request, Response, StatusCode};
use tauri::{Manager, UriSchemeContext, UriSchemeResponder};

/// The file a request's path names, if it is inside `uploads/`: `None` for the folder itself,
/// for a path that leads out of it (`..`, encoded or not), and for one that is not UTF-8 once
/// decoded. The file need not exist.
pub fn upload_path(data: &openchat_core::DataFolder, uri_path: &str) -> Option<PathBuf> {
    let decoded = percent_decode_str(uri_path).decode_utf8().ok()?;
    let relative = decoded.trim_start_matches('/');
    let file = data.resolve(relative).ok()?;
    let uploads = data.uploads_dir();
    (file != uploads && file.starts_with(&uploads)).then_some(file)
}

/// The type a file is served as: an image's by its extension, and bytes for everything else.
/// A file of the uploads folder is never served as a page or a script, whatever it holds.
fn content_type(file: &Path) -> &'static str {
    let extension = file.extension().and_then(|e| e.to_str()).unwrap_or_default().to_lowercase();
    image_mime(&extension).unwrap_or("application/octet-stream")
}

/// The answer for anything that is not a readable file of the uploads folder.
fn not_found() -> Response<Vec<u8>> {
    Response::builder().status(StatusCode::NOT_FOUND).body(b"Not found".to_vec()).expect("a plain response")
}

/// Answer one `tavern://` request (registered for the scheme in `lib.rs`): the file's bytes
/// with its type, or 404. The webview is told not to guess another type (`nosniff`) and not to
/// keep a copy (`no-store`): the file is local, and every request reads it as it is now.
pub fn handle<R: tauri::Runtime>(context: UriSchemeContext<'_, R>, request: Request<Vec<u8>>, responder: UriSchemeResponder) {
    let data = context.app_handle().state::<AppState>().data.clone();
    let uri_path = request.uri().path().to_owned();
    // Off the thread the webview calls on: an image can be several megabytes
    tauri::async_runtime::spawn_blocking(move || {
        let response = upload_path(&data, &uri_path)
            .filter(|file| std::fs::symlink_metadata(file).is_ok_and(|meta| meta.is_file()))
            .and_then(|file| Some((content_type(&file), std::fs::read(&file).ok()?)))
            .map_or_else(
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

    #[cfg(unix)]
    #[test]
    fn symlinks_inside_uploads_are_not_regular_files() {
        let dir = tempfile::tempdir().unwrap();
        let data = DataFolder::new(dir.path());
        std::fs::create_dir_all(data.uploads_dir()).unwrap();
        let secret = dir.path().join("secret.png");
        std::fs::write(&secret, b"secret").unwrap();
        let link = data.uploads_dir().join("linked.png");
        std::os::unix::fs::symlink(&secret, &link).unwrap();
        let resolved = upload_path(&data, "/uploads/linked.png").unwrap();
        assert!(!std::fs::symlink_metadata(&resolved).is_ok_and(|meta| meta.is_file()));
    }
}
