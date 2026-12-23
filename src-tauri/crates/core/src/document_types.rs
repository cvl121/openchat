//! What the document library takes in: plain-text formats, told by a file's extension. The
//! library (`openchat-memory`) and the data-folder import (`openchat-store`) both ask here, so
//! a file one of them accepts is a file the other accepts.

use crate::filenames::extension;

/// The extensions of the files the document library takes in (lower case, no dot). All are
/// plain text: a PDF or an office file needs a parser this app does not have.
pub const DOCUMENT_EXTENSIONS: &[&str] = &[
    "txt", "md", "markdown", "rst", "tex", "csv", "tsv", "log", "json", "xml", "yaml", "yml", "toml", "ini", "html", "htm", "css", "js",
    "mjs", "cjs", "jsx", "ts", "tsx", "py", "rb", "go", "rs", "java", "kt", "swift", "c", "h", "cpp", "hpp", "cs", "php", "sh", "sql",
    "lua", "r",
];

/// Whether a file of this name can be a library document (by extension, in any case). `name` is
/// a file's name, not a path.
pub fn is_document_file(name: &str) -> bool {
    DOCUMENT_EXTENSIONS.contains(&extension(name).as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn goes_by_extension_in_any_case() {
        assert!(is_document_file("notes.md"));
        assert!(is_document_file("NOTES.TXT"));
        assert!(is_document_file("archive.tar.json"));
        assert!(!is_document_file("report.pdf"));
        assert!(!is_document_file(".md"));
        assert!(!is_document_file("md"));
        assert!(!is_document_file(""));
        assert!(!is_document_file("notes."));
        for name in ["notes.txt", "README.MD", "data.CSV", "main.py", "a.b.json"] {
            assert!(is_document_file(name), "{name}");
        }
        for name in ["paper.pdf", "sheet.xlsx", "photo.png", "Makefile", "archive.md.zip"] {
            assert!(!is_document_file(name), "{name}");
        }
    }

    #[test]
    fn the_list_is_lower_case_and_names_each_extension_once() {
        assert!(DOCUMENT_EXTENSIONS.contains(&"md"));
        assert!(DOCUMENT_EXTENSIONS.iter().all(|ext| !ext.is_empty() && *ext == ext.to_lowercase() && !ext.contains('.')));
        let mut unique = DOCUMENT_EXTENSIONS.to_vec();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), DOCUMENT_EXTENSIONS.len());
    }
}
