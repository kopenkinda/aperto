//! Errors. Core uses `anyhow`: a user-facing failure is an error whose `Display` (the outermost
//! message) is the exact copy the Electron app shows, so the UI prints `error.to_string()`.
//!
//! - Product copy: `bail!("Close the game before changing its files or settings.")`.
//! - Wrapping a low-level error in copy: `.context("The image could not be downloaded. …")`
//!   (`to_string()` then shows only the copy; `{:#}` shows the chain for logs).
//! - Stopped work: return `Err(Cancelled.into())`; the UI shows nothing for it.

pub use anyhow::{Context, Error, Result, anyhow, bail, ensure};

/// Work stopped through a [`crate::Cancel`]. Not an error to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Cancelled.")
    }
}

impl std::error::Error for Cancelled {}

/// True when the error, or any error it wraps, is a [`Cancelled`].
pub fn is_cancelled(error: &Error) -> bool {
    error.chain().any(|cause| cause.is::<Cancelled>())
}
