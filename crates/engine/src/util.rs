use std::io::{self, BufRead};

/// Result of reading one bounded line from a byte stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LineRead {
    /// A complete line, without the trailing newline (and optional CR).
    Line(String),
    /// The line exceeded the configured limit; its bytes were discarded.
    TooLong,
    /// The line was not valid UTF-8.
    InvalidUtf8,
}

/// Read one line while keeping memory bounded.
///
/// Returns `Ok(None)` only at EOF before any bytes were read. A final line
/// without a trailing newline is still returned.
pub fn read_line_bounded<R: BufRead>(reader: &mut R, limit: usize) -> io::Result<Option<LineRead>> {
    let mut buf: Vec<u8> = Vec::new();
    let mut too_long = false;
    let mut saw_any = false;

    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            if !saw_any {
                return Ok(None);
            }
            break;
        }
        saw_any = true;
        let (take, complete) = match available.iter().position(|&b| b == b'\n') {
            Some(index) => (index + 1, true),
            None => (available.len(), false),
        };
        if !too_long {
            if buf.len().saturating_add(take) > limit {
                too_long = true;
                buf.clear();
            } else {
                buf.extend_from_slice(&available[..take]);
            }
        }
        reader.consume(take);
        if complete {
            break;
        }
    }

    if too_long {
        return Ok(Some(LineRead::TooLong));
    }
    if buf.last() == Some(&b'\n') {
        buf.pop();
    }
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
    match String::from_utf8(buf) {
        Ok(line) => Ok(Some(LineRead::Line(line))),
        Err(_) => Ok(Some(LineRead::InvalidUtf8)),
    }
}

/// Truncate a UTF-8 string to at most `max_bytes`, appending an ellipsis when
/// truncation happened. The returned string is always valid UTF-8 and never
/// exceeds `max_bytes` bytes (or is empty when `max_bytes` is too small).
pub fn truncate_text(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let marker = "…";
    if max_bytes < marker.len() {
        return String::new();
    }
    let budget = max_bytes - marker.len();
    let mut end = budget.min(text.len());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = String::with_capacity(end + marker.len());
    out.push_str(&text[..end]);
    out.push_str(marker);
    out
}

/// Truncate command/tool output to at most `max_bytes`, including a readable
/// truncation marker when it fits.
pub fn truncate_output(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    force_truncate_output(text, max_bytes)
}

/// Truncate output and always append the truncation marker (used when the
/// capture layer already discarded bytes).
pub fn force_truncate_output(text: &str, max_bytes: usize) -> String {
    let marker = "\n… [output truncated]";
    if max_bytes <= marker.len() {
        return truncate_text(text, max_bytes);
    }
    let budget = max_bytes - marker.len();
    let mut end = budget.min(text.len());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = String::with_capacity(end + marker.len());
    out.push_str(&text[..end]);
    out.push_str(marker);
    out
}

/// Return the first `max_bytes` bytes of `text` as valid UTF-8.
pub fn prefix_utf8(bytes: &[u8], max_bytes: usize) -> String {
    let slice = &bytes[..bytes.len().min(max_bytes)];
    let mut end = slice.len();
    while end > 0 && std::str::from_utf8(&slice[..end]).is_err() {
        end -= 1;
    }
    String::from_utf8_lossy(&slice[..end]).into_owned()
}

/// Truncate to a valid UTF-8 prefix, replacing invalid sequences lossily.
pub fn bounded_lossy(bytes: &[u8], max_bytes: usize) -> String {
    truncate_text(&String::from_utf8_lossy(bytes), max_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn reads_lines_and_handles_eof() {
        let data = b"one\r\ntwo\nlast";
        let mut cursor = Cursor::new(&data[..]);
        assert_eq!(
            read_line_bounded(&mut cursor, 100).unwrap(),
            Some(LineRead::Line("one".into()))
        );
        assert_eq!(
            read_line_bounded(&mut cursor, 100).unwrap(),
            Some(LineRead::Line("two".into()))
        );
        assert_eq!(
            read_line_bounded(&mut cursor, 100).unwrap(),
            Some(LineRead::Line("last".into()))
        );
        assert_eq!(read_line_bounded(&mut cursor, 100).unwrap(), None);
    }

    #[test]
    fn rejects_and_consumes_overlong_lines() {
        let data = b"123456\nok\n";
        let mut cursor = Cursor::new(&data[..]);
        assert_eq!(
            read_line_bounded(&mut cursor, 4).unwrap(),
            Some(LineRead::TooLong)
        );
        assert_eq!(
            read_line_bounded(&mut cursor, 4).unwrap(),
            Some(LineRead::Line("ok".into()))
        );
    }

    #[test]
    fn rejects_invalid_utf8() {
        let data = [0xff, b'\n'];
        let mut cursor = Cursor::new(&data[..]);
        assert_eq!(
            read_line_bounded(&mut cursor, 100).unwrap(),
            Some(LineRead::InvalidUtf8)
        );
    }

    #[test]
    fn truncation_is_bounded_and_valid_utf8() {
        let text = "héllo wörld";
        for limit in 0..text.len() + 2 {
            let out = truncate_text(text, limit);
            assert!(out.len() <= limit);
        }
        assert_eq!(truncate_text("short", 10), "short");
        assert!(truncate_output("0123456789abcdef", 10).len() <= 10);
        assert!(!truncate_output("0123456789abcdef", 10).contains("0123456789abcdef"));
        assert!(
            truncate_output("0123456789abcdef0123456789abcdef0123456789", 32).contains("truncated")
        );
        assert!(force_truncate_output("short", 32).contains("truncated"));
        assert_eq!(prefix_utf8(&[0xc3, 0xa9, b'x'], 1), "");
        assert_eq!(prefix_utf8(&[0xc3, 0xa9, b'x'], 2), "é");
    }
}
