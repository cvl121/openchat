//! What the document library takes in (plain-text formats; the list is in shared.rs).

pub use crate::shared::document_extensions;

/// Whether a file of this name can be a library document (by extension, any case).
pub fn is_document_file(name: &str) -> bool {
    match name.rfind('.') {
        Some(dot) if dot > 0 => {
            let extension = name[dot + 1..].to_lowercase();
            document_extensions().contains(&extension.as_str())
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::is_document_file;

    #[test]
    fn goes_by_extension_in_any_case() {
        assert!(is_document_file("notes.md"));
        assert!(is_document_file("NOTES.TXT"));
        assert!(is_document_file("archive.tar.json"));
        assert!(!is_document_file("report.pdf"));
        assert!(!is_document_file(".md"));
        assert!(!is_document_file("md"));
        assert!(!is_document_file(""));
        for name in ["notes.txt", "README.MD", "data.CSV", "main.py", "a.b.json"] {
            assert!(is_document_file(name), "{name}");
        }
        for name in ["paper.pdf", "sheet.xlsx", "photo.png", "Makefile", "archive.md.zip"] {
            assert!(!is_document_file(name), "{name}");
        }
    }
}
