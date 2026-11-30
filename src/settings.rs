//! Reading settings written as text, as on expectb's command line or in a
//! binding's arguments, so that each front-end reads them the same way:
//! sizes, timeouts, and, through `FromStr`, a procedure's recursion and
//! when memory may be allocated.

use crate::alloc::MemAlloc;
use crate::resolve::Recursion;
use std::str::FromStr;
use std::time::Duration;

/// Read a size in bytes: digits, which may end in K, for times 1024, or
/// M, for times 1024 * 1024, in either case.
///
/// # Arguments
///
/// * `text` - The size, as "512", "64K" or "1m"
///
/// # Returns
///
/// The bytes, or None if the text isn't a size or the size is too big.
pub fn parse_size(text: &str) -> Option<u64> {
    let (digits, scale) = match text.strip_suffix(['K', 'k']) {
        Some(digits) => (digits, 1024),
        None => match text.strip_suffix(['M', 'm']) {
            Some(digits) => (digits, 1024 * 1024),
            None => (text, 1),
        },
    };
    digits.parse::<u64>().ok()?.checked_mul(scale)
}

/// Turn a timeout in seconds into a Duration.
///
/// # Arguments
///
/// * `seconds` - The seconds, which may have a fraction
///
/// # Returns
///
/// The timeout, or None if the seconds aren't a finite number more than
/// zero.
pub fn timeout_from_secs(seconds: f64) -> Option<Duration> {
    Duration::try_from_secs_f64(seconds)
        .ok()
        .filter(|d| !d.is_zero())
}

impl FromStr for Recursion {
    type Err = String;

    /// Read what a procedure that recurses is: "error", "warn" or
    /// "allow".
    ///
    /// # Arguments
    ///
    /// * `text` - The setting
    ///
    /// # Returns
    ///
    /// The setting.
    ///
    /// # Errors
    ///
    /// Returns a message saying what it may be.
    fn from_str(text: &str) -> Result<Recursion, String> {
        match text {
            "error" => Ok(Recursion::Error),
            "warn" => Ok(Recursion::Warn),
            "allow" => Ok(Recursion::Allow),
            other => Err(format!(
                "recursion must be \"error\", \"warn\" or \"allow\", not \
                 \"{}\"",
                other
            )),
        }
    }
}

impl FromStr for MemAlloc {
    type Err = String;

    /// Read when memory may be allocated: "parsing-only" or "any".
    ///
    /// # Arguments
    ///
    /// * `text` - The setting
    ///
    /// # Returns
    ///
    /// The setting.
    ///
    /// # Errors
    ///
    /// Returns a message saying what it may be.
    fn from_str(text: &str) -> Result<MemAlloc, String> {
        match text {
            "parsing-only" => Ok(MemAlloc::ParsingOnly),
            "any" => Ok(MemAlloc::Any),
            other => Err(format!(
                "mem_alloc must be \"parsing-only\" or \"any\", not \"{}\"",
                other
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_size() {
        assert_eq!(parse_size("512"), Some(512));
        assert_eq!(parse_size("64K"), Some(64 * 1024));
        assert_eq!(parse_size("2m"), Some(2 * 1024 * 1024));
        assert_eq!(parse_size("K"), None);
        assert_eq!(parse_size("-1"), None);
        assert_eq!(parse_size("99999999999999999999"), None);
    }

    #[test]
    fn test_timeout_from_secs() {
        assert_eq!(timeout_from_secs(1.5), Some(Duration::from_millis(1500)));
        assert_eq!(timeout_from_secs(0.0), None);
        assert_eq!(timeout_from_secs(-1.0), None);
        assert_eq!(timeout_from_secs(f64::NAN), None);
    }

    #[test]
    fn test_from_str() {
        assert_eq!("warn".parse::<Recursion>(), Ok(Recursion::Warn));
        assert!("loop".parse::<Recursion>().is_err());
        assert_eq!("any".parse::<MemAlloc>(), Ok(MemAlloc::Any));
        assert!("some".parse::<MemAlloc>().is_err());
    }
}
