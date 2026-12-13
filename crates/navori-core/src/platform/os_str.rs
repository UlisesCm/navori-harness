//! `OsStr` to bytes and back, without `std::os::unix::ffi`.

use std::ffi::{OsStr, OsString};

/// The bytes of an `OsStr`, for sorting and hashing.
///
/// Unix: the raw bytes, identical to `OsStrExt::as_bytes`, so byte order is unchanged. Windows:
/// the WTF-8 encoding (`as_encoded_bytes`), stable within one build but not an interchange format.
#[must_use]
pub fn to_bytes(value: &OsStr) -> &[u8] {
    value.as_encoded_bytes()
}

/// An `OsString` from bytes produced by [`to_bytes`] or read from a file.
///
/// Unix: the bytes exactly, valid UTF-8 or not (`OsStringExt::from_vec`). Windows: names are
/// UTF-16, so bytes that are not UTF-8 fall back to a lossy conversion (U+FFFD).
#[must_use]
pub fn from_bytes(bytes: Vec<u8>) -> OsString {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt as _;
        OsString::from_vec(bytes)
    }
    #[cfg(windows)]
    {
        match String::from_utf8(bytes) {
            Ok(text) => OsString::from(text),
            Err(err) => OsString::from(String::from_utf8_lossy(err.as_bytes()).into_owned()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_round_trips() {
        let name = OsString::from("açaí");
        assert_eq!(from_bytes(to_bytes(&name).to_vec()), name);
    }

    #[cfg(unix)]
    #[test]
    fn unix_keeps_invalid_utf8() {
        let bytes = vec![b'a', 0xFF, b'b'];
        assert_eq!(to_bytes(&from_bytes(bytes.clone())), bytes.as_slice());
    }

    #[cfg(windows)]
    #[test]
    fn windows_falls_back_to_lossy() {
        let name = from_bytes(vec![b'a', 0xFF, b'b']);
        assert_eq!(name.to_string_lossy(), "a\u{FFFD}b");
    }
}
