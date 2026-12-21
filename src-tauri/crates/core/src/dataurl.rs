//! Data URLs, as attachments and generated images travel. (`image_mime` is in shared.rs.)

pub use crate::shared::image_mime;

/// A base64 `data:` URL split into its MIME type and its base64 text, or
/// `None` when it is not one.
pub fn parse_data_url(data_url: &str) -> Option<(&str, &str)> {
    let rest = data_url.strip_prefix("data:")?;
    let marker = rest.find(";base64,")?;
    let (mime, data) = (&rest[..marker], &rest[marker + ";base64,".len()..]);
    // [^;,]+ for the type, at least one character of data
    if mime.is_empty() || mime.contains([';', ',']) || data.is_empty() {
        return None;
    }
    Some((mime, data))
}

#[cfg(test)]
mod tests {
    use super::parse_data_url;

    #[test]
    fn splits_base64_data_urls_only() {
        assert_eq!(parse_data_url("data:image/png;base64,AAAA"), Some(("image/png", "AAAA")));
        assert_eq!(parse_data_url("data:image/png;base64,AA\nAA"), Some(("image/png", "AA\nAA")));
        assert_eq!(parse_data_url("data:text/plain,hello"), None);
        assert_eq!(parse_data_url("data:;base64,AAAA"), None);
        assert_eq!(parse_data_url("data:image/png;base64,"), None);
        assert_eq!(parse_data_url("data:text/plain;charset=utf-8;base64,AAAA"), None);
        assert_eq!(parse_data_url("https://example.com/a.png"), None);
        assert_eq!(parse_data_url(""), None);
    }
}
