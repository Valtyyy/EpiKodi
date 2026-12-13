//! The `Range` header, as far as mpv uses it: a single byte range
//! (`a-b`, `a-`, `-n`), sent at each seek.

/// Inclusive bounds, both within the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ByteRange {
    pub start: u64,
    pub end: u64,
}

impl ByteRange {
    pub fn len(self) -> u64 {
        self.end - self.start + 1
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RangeRequest {
    /// Served as if there were no `Range`: another unit, or several ranges
    /// (a `multipart/byteranges` answer mpv never asks for). RFC 9110 §14.2
    /// lets a server ignore the header.
    Whole,
    /// `206` with these bytes.
    Part(ByteRange),
    /// `416`: a byte range that is malformed or starts past the end
    /// (ADR-0004 §2: an invalid range is refused, not ignored).
    Unsatisfiable,
}

pub(super) fn parse(header: &[u8], size: u64) -> RangeRequest {
    let Ok(header) = std::str::from_utf8(header) else {
        return RangeRequest::Unsatisfiable;
    };
    let header = header.trim();
    // The unit is case-insensitive (RFC 9110 §14.1).
    let spec = match header.split_once('=') {
        Some((unit, spec)) if unit.trim().eq_ignore_ascii_case("bytes") => spec.trim(),
        Some(_) => return RangeRequest::Whole,
        None => return RangeRequest::Unsatisfiable,
    };
    if spec.contains(',') {
        return RangeRequest::Whole;
    }
    let Some((first, last)) = spec.split_once('-') else {
        return RangeRequest::Unsatisfiable;
    };
    let (first, last) = (first.trim(), last.trim());
    let range = if first.is_empty() {
        // Suffix: the last `n` bytes, the whole file if it is shorter.
        match number(last) {
            Some(n) if n > 0 && size > 0 => Some(ByteRange {
                start: size - n.min(size),
                end: size - 1,
            }),
            _ => None,
        }
    } else {
        match (number(first), last) {
            (Some(start), "") if start < size => Some(ByteRange {
                start,
                end: size - 1,
            }),
            (Some(start), last) => match number(last) {
                // A last byte past the end means "to the end".
                Some(end) if start <= end && start < size => Some(ByteRange {
                    start,
                    end: end.min(size - 1),
                }),
                _ => None,
            },
            (None, _) => None,
        }
    };
    range.map_or(RangeRequest::Unsatisfiable, RangeRequest::Part)
}

/// Digits only: `u64::from_str` would also take a `+`. Past `u64::MAX` the
/// value saturates: still valid syntax (RFC 9110 §14.1.2), and every bound
/// that large is past the end, so a last byte or suffix that big means "to
/// the end", a first byte that big is unsatisfiable.
fn number(text: &str) -> Option<u64> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(text.parse().unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(start: u64, end: u64) -> RangeRequest {
        RangeRequest::Part(ByteRange { start, end })
    }

    #[test]
    fn bounded_open_ended_and_suffix_ranges() {
        assert_eq!(parse(b"bytes=0-99", 1000), part(0, 99));
        assert_eq!(parse(b"bytes=500-", 1000), part(500, 999));
        assert_eq!(parse(b"bytes=-100", 1000), part(900, 999));
        assert_eq!(parse(b"bytes=999-999", 1000), part(999, 999));
        assert_eq!(parse(b"  Bytes = 10 - 19 ", 1000), part(10, 19));
    }

    #[test]
    fn ranges_past_the_end_are_clamped() {
        assert_eq!(parse(b"bytes=900-5000", 1000), part(900, 999));
        assert_eq!(parse(b"bytes=-5000", 1000), part(0, 999));
        assert_eq!(parse(b"bytes=0-99999999999999999999", 1000), part(0, 999));
        assert_eq!(parse(b"bytes=-99999999999999999999", 1000), part(0, 999));
        assert_eq!(parse(b"bytes=0-0", 1000), part(0, 0));
    }

    #[test]
    fn malformed_or_out_of_file_ranges_are_unsatisfiable() {
        for header in [
            "bytes=1000-",
            "bytes=1000-1001",
            "bytes=5-4",
            "bytes=-0",
            "bytes=-",
            "bytes=abc",
            "bytes=1-x",
            "bytes=+1-2",
            "bytes=99999999999999999999-",
            "bytes",
        ] {
            assert_eq!(
                parse(header.as_bytes(), 1000),
                RangeRequest::Unsatisfiable,
                "{header:?}"
            );
        }
        assert_eq!(parse(b"bytes=0-", 0), RangeRequest::Unsatisfiable);
        assert_eq!(parse(b"bytes=-1", 0), RangeRequest::Unsatisfiable);
        assert_eq!(parse(b"bytes=\xff", 10), RangeRequest::Unsatisfiable);
    }

    #[test]
    fn other_units_and_multiple_ranges_get_the_whole_file() {
        assert_eq!(parse(b"items=0-1", 1000), RangeRequest::Whole);
        assert_eq!(parse(b"bytes=0-1,5-6", 1000), RangeRequest::Whole);
    }
}
