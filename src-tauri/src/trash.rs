//! Deleting into the system's trash. The crates that delete files (`openchat-store`,
//! `openchat-memory`) know nothing of the operating system: they ask the data folder to remove
//! a file, and the data folder calls the function it was given at startup (`lib.rs` hands in
//! this one, `DataFolder::with_trash`).

use std::path::Path;

/// Move `path` to the system's trash, so that a conversation or a document deleted by a
/// misclick can be taken out again. Fails when the system has no trash to move it to; the data
/// folder then deletes the file for good.
pub fn move_to_trash(path: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    let moved = {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        // Not through Finder: that asks for permission to control it, and makes its sound
        let mut context = trash::TrashContext::default();
        context.set_delete_method(DeleteMethod::NsFileManager);
        context.delete(path)
    };
    #[cfg(not(target_os = "macos"))]
    let moved = trash::delete(path);
    moved.map_err(std::io::Error::other)
}
