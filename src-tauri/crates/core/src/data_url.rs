//! Data URLs: the form in which an attachment or a generated image travels between the page,
//! this side and a provider.

/// A base64 `data:` URL split into its MIME type and its base64 text, or `None` when it is not
/// one. The type must be a bare one (`data:image/png;base64,…`): a URL whose type carries a
/// parameter (`;charset=…`) or whose data is not base64 is refused. The base64 text is not
/// decoded or checked here.
pub fn parse_data_url(data_url: &str) -> Option<(&str, &str)> {
    let rest = data_url.strip_prefix("data:")?;
    let marker = rest.find(";base64,")?;
    let (mime, data) = (&rest[..marker], &rest[marker + ";base64,".len()..]);
    // A type has at least one character and neither `;` nor `,`; the data is not empty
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
