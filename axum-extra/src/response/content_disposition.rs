use std::fmt::{self, Write};

/// A wrapper type that escapes backslashes and double quotes when formatted,
/// for safe inclusion in Content-Disposition header quoted-strings.
///
/// This prevents Content-Disposition header parameter injection
/// (similar to CVE-2023-29401).
pub(crate) struct EscapedQuotedString<'a>(pub &'a str);

impl fmt::Display for EscapedQuotedString<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for c in self.0.chars() {
            if c == '\\' || c == '"' {
                f.write_char('\\')?;
            }
            f.write_char(c)?;
        }
        Ok(())
    }
}

/// Build an `attachment` Content-Disposition value for `filename`.
///
/// ASCII names keep the plain quoted form. Non-ASCII names get an ASCII
/// fallback plus the RFC 5987 `filename*` form, since header values
/// themselves are not UTF-8.
#[cfg(any(feature = "attachment", feature = "file-stream", test))]
pub(crate) fn attachment_filename(filename: &str) -> String {
    if filename.is_ascii() {
        return format!("attachment; filename=\"{}\"", EscapedQuotedString(filename));
    }
    let fallback: String = filename
        .chars()
        .map(|c| if c.is_ascii() { c } else { '_' })
        .collect();
    let mut encoded = String::new();
    for byte in filename.bytes() {
        // RFC 5987 attr-char.
        if byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'!' | b'#' | b'$' | b'&' | b'+' | b'-' | b'.' | b'^' | b'_' | b'`' | b'|' | b'~'
            )
        {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    format!(
        "attachment; filename=\"{}\"; filename*=UTF-8''{encoded}",
        EscapedQuotedString(&fallback)
    )
}

#[cfg(any(feature = "multipart", test))]
pub(crate) fn contains_newlines(value: &str) -> bool {
    value.contains(['\r', '\n'])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_special_characters() {
        assert_eq!(EscapedQuotedString("report.pdf").to_string(), "report.pdf");
    }

    #[test]
    fn escapes_double_quotes() {
        assert_eq!(
            EscapedQuotedString("evil\"; filename*=UTF-8''pwned.txt; x=\"").to_string(),
            "evil\\\"; filename*=UTF-8''pwned.txt; x=\\\"",
        );
    }

    #[test]
    fn escapes_backslashes() {
        assert_eq!(
            EscapedQuotedString("file\\name.txt").to_string(),
            "file\\\\name.txt",
        );
    }

    #[test]
    fn attachment_filename_ascii() {
        assert_eq!(
            attachment_filename("report.pdf"),
            "attachment; filename=\"report.pdf\""
        );
    }

    #[test]
    fn attachment_filename_non_ascii() {
        assert_eq!(
            attachment_filename("Prüfung.mp4"),
            "attachment; filename=\"Pr_fung.mp4\"; filename*=UTF-8''Pr%C3%BCfung.mp4"
        );
    }

    #[test]
    fn detects_newlines() {
        assert!(contains_newlines("line\r\nbreak"));
        assert!(contains_newlines("line\nbreak"));
        assert!(!contains_newlines("report.pdf"));
    }
}
