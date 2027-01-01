#[cfg(feature = "attachment")]
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use std::fmt::{self, Write};

// Encode everything except RFC 8187's attr-char characters.
#[cfg(feature = "attachment")]
const FILENAME_ENCODE_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'!')
    .remove(b'#')
    .remove(b'$')
    .remove(b'&')
    .remove(b'+')
    .remove(b'-')
    .remove(b'.')
    .remove(b'^')
    .remove(b'_')
    .remove(b'`')
    .remove(b'|')
    .remove(b'~');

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

/// Formats an `attachment` Content-Disposition value with the given filename.
///
/// Non-ASCII filenames get an ASCII `filename` fallback, with each non-ASCII character
/// replaced by `_`, and a UTF-8 encoded `filename*` parameter.
///
/// Control characters in the ASCII `filename` are not escaped, so callers must handle
/// values that are not valid in a header.
#[cfg(feature = "attachment")]
pub(crate) fn attachment_with_filename(filename: &str) -> String {
    if filename.is_ascii() {
        return format!("attachment; filename=\"{}\"", EscapedQuotedString(filename));
    }

    let fallback: String = filename
        .chars()
        .map(|c| if c.is_ascii() { c } else { '_' })
        .collect();
    format!(
        "attachment; filename=\"{}\"; filename*=UTF-8''{}",
        EscapedQuotedString(&fallback),
        utf8_percent_encode(filename, FILENAME_ENCODE_SET)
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
    fn detects_newlines() {
        assert!(contains_newlines("line\r\nbreak"));
        assert!(contains_newlines("line\nbreak"));
        assert!(!contains_newlines("report.pdf"));
    }
}
