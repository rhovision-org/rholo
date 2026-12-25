//! Law 132b — the pure stream-length window used by `comm::transport::stream_handler`.
//!
//! The receiving phase stores a [`StreamWindow`] whose private fields are only changed by
//! [`StreamWindow::advance`]. For an uncompressed stream the window never exceeds the declared
//! length; a compressed stream's wire length is deliberately unconstrained (its decompressed
//! length is checked at restore). The production `StreamState` calls these functions directly.

use std::fmt;

/// A refusal from advancing a stream window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreamWindowError {
    /// The byte counter would overflow `u64`.
    MaxSizeReached,
    /// An uncompressed stream carried more bytes than declared.
    LengthExceeded { declared: u32, received: u64 },
}

impl fmt::Display for StreamWindowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StreamWindowError::MaxSizeReached => f.write_str("stream byte count overflow"),
            StreamWindowError::LengthExceeded { declared, received } => {
                write!(f, "stream declared {declared} bytes but carried {received}")
            }
        }
    }
}

/// The checked (content length, compressed, received) state of a receiving stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamWindow {
    content_length: u32,
    compressed: bool,
    received: u64,
}

impl StreamWindow {
    /// Start a receiving window with zero bytes.
    pub fn start(content_length: u32, compressed: bool) -> Self {
        Self {
            content_length,
            compressed,
            received: 0,
        }
    }

    /// Advance by `added` bytes. The resulting value is within the bound for an uncompressed
    /// stream by construction.
    pub fn advance(&self, added: u64) -> Result<Self, StreamWindowError> {
        let total = self
            .received
            .checked_add(added)
            .ok_or(StreamWindowError::MaxSizeReached)?;
        if !self.compressed && total > u64::from(self.content_length) {
            return Err(StreamWindowError::LengthExceeded {
                declared: self.content_length,
                received: total,
            });
        }
        Ok(Self {
            content_length: self.content_length,
            compressed: self.compressed,
            received: total,
        })
    }

    pub fn content_length(&self) -> u32 {
        self.content_length
    }

    pub fn compressed(&self) -> bool {
        self.compressed
    }

    pub fn received(&self) -> u64 {
        self.received
    }

    /// Whether an uncompressed stream's bytes are within its declared length.
    pub fn is_within(&self) -> bool {
        self.compressed || self.received <= u64::from(self.content_length)
    }

    /// Whether this window is ready to complete.
    pub fn is_complete(&self) -> bool {
        self.compressed || self.received == u64::from(self.content_length)
    }
}

#[cfg(kani)]
#[path = "stream_kani_tests.rs"]
mod proofs;
