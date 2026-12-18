//! Random bytes from the operating system.

use std::io;

/// Fills `buf` with random bytes from the OS.
///
/// Unix: reads `/dev/urandom`, exactly what Node's `crypto.randomBytes` ends up reading, so the
/// behaviour of the callers is unchanged. Windows: the system generator through `getrandom`
/// (`ProcessPrng`); `/dev/urandom` does not exist there.
///
/// # Errors
///
/// The source cannot be read.
pub fn fill(buf: &mut [u8]) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Read as _;
        std::fs::File::open("/dev/urandom")?.read_exact(buf)
    }
    #[cfg(windows)]
    {
        getrandom::fill(buf).map_err(|error| io::Error::other(error.to_string()))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "test assertions")]
    use super::*;

    #[test]
    fn fills_the_whole_buffer_with_varying_bytes() {
        let mut first = [0_u8; 32];
        let mut second = [0_u8; 32];
        fill(&mut first).unwrap();
        fill(&mut second).unwrap();
        assert_ne!(first, [0_u8; 32]);
        assert_ne!(first, second);
        fill(&mut []).unwrap();
    }
}
