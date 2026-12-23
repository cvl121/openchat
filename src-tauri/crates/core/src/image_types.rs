//! The image formats the app stores and sends, and the MIME type of each.

/// Extension (lower case, no dot) → MIME type, for every image format the app stores and
/// sends. The order is the one a type is looked up in: png before the two spellings of jpeg.
pub const IMAGE_MIME: &[(&str, &str)] =
    &[("png", "image/png"), ("jpg", "image/jpeg"), ("jpeg", "image/jpeg"), ("webp", "image/webp"), ("gif", "image/gif")];

/// The MIME type of an image file with this extension (lower case, no dot), or `None` when the
/// extension is not one of [`IMAGE_MIME`]'s.
pub fn image_mime(extension: &str) -> Option<&'static str> {
    IMAGE_MIME.iter().find(|(known, _)| *known == extension).map(|(_, mime)| *mime)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looks_an_extension_up_in_lower_case_only() {
        assert_eq!(image_mime("png"), Some("image/png"));
        assert_eq!(image_mime("jpg"), Some("image/jpeg"));
        assert_eq!(image_mime("jpeg"), Some("image/jpeg"));
        assert_eq!(image_mime("PNG"), None);
        assert_eq!(image_mime(".png"), None);
        assert_eq!(image_mime("svg"), None);
        assert_eq!(image_mime(""), None);
    }

    #[test]
    fn the_table_names_each_extension_once() {
        let mut extensions: Vec<&str> = IMAGE_MIME.iter().map(|(extension, _)| *extension).collect();
        assert!(extensions.iter().all(|ext| *ext == ext.to_lowercase()));
        assert!(IMAGE_MIME.iter().all(|(_, mime)| mime.starts_with("image/")));
        extensions.sort_unstable();
        extensions.dedup();
        assert_eq!(extensions.len(), IMAGE_MIME.len());
    }
}
