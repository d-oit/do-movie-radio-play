//! Source media identity, metadata-only by default and content-verified on demand.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Read;
use std::path::Path;
use std::time::UNIX_EPOCH;

/// Stable identity of the source media: a stage is stale once this changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputIdentity {
    pub path: String,
    pub size_bytes: u64,
    pub modified_unix_ms: u64,
    /// Streaming FNV-1a digest recorded by `--verify-input-content`.
    /// Matches the artifact/validation digest format and catches accidental
    /// same-metadata replacement, not deliberate collisions.
    /// Metadata-only identities leave this `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_digest: Option<String>,
}

impl InputIdentity {
    pub fn capture(path: &Path) -> Result<Self> {
        let meta = fs::metadata(path)
            .with_context(|| format!("cannot stat input media: {}", path.display()))?;
        let modified_unix_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_millis() as u64);
        Ok(Self {
            path: path.to_string_lossy().to_string(),
            size_bytes: meta.len(),
            modified_unix_ms,
            content_digest: None,
        })
    }

    /// Captures metadata and streams the file once to record its content digest.
    pub fn capture_verified(path: &Path) -> Result<Self> {
        let before = Self::capture(path)?;
        let (digest, bytes_read) = file_digest_counted(path)
            .with_context(|| format!("cannot read input content: {}", path.display()))?;
        if bytes_read != before.size_bytes {
            bail!(
                "input media changed while verifying content: {} ({} bytes read, expected {})",
                path.display(),
                bytes_read,
                before.size_bytes
            );
        }
        let after = Self::capture(path)
            .with_context(|| format!("cannot re-stat input media: {}", path.display()))?;
        if !before.matches_metadata(&after) {
            bail!(
                "input media metadata changed while verifying content: {}",
                path.display()
            );
        }
        Ok(Self {
            content_digest: Some(digest),
            ..before
        })
    }

    pub fn matches_metadata(&self, other: &Self) -> bool {
        self.path == other.path
            && self.size_bytes == other.size_bytes
            && self.modified_unix_ms == other.modified_unix_ms
    }

    pub fn fingerprint_label(&self) -> String {
        match &self.content_digest {
            Some(digest) => format!(
                "{}|{}|{}|content={digest}",
                self.path, self.size_bytes, self.modified_unix_ms
            ),
            None => format!(
                "{}|{}|{}",
                self.path, self.size_bytes, self.modified_unix_ms
            ),
        }
    }

    /// True when the file on disk is still the one this identity describes.
    pub fn still_matches(&self, path: &Path) -> bool {
        let now = if self.content_digest.is_some() {
            Self::capture_verified(path)
        } else {
            Self::capture(path)
        };
        now.is_ok_and(|now| &now == self)
    }
}

pub fn identify_input(path: &Path) -> Result<InputIdentity> {
    InputIdentity::capture(path)
}

pub fn identify_input_verified(path: &Path) -> Result<InputIdentity> {
    InputIdentity::capture_verified(path)
}

/// FNV-1a digest of a file, streamed so large audio artifacts stay cheap.
pub fn file_digest(path: &Path) -> Result<String> {
    file_digest_counted(path).map(|(digest, _)| digest)
}

fn file_digest_counted(path: &Path) -> Result<(String, u64)> {
    let mut file =
        fs::File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut total_read: u64 = 0;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .with_context(|| format!("cannot read {}", path.display()))?;
        if read == 0 {
            break;
        }
        total_read += read as u64;
        for byte in &buffer[..read] {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x100_0000_01b3);
        }
    }
    Ok((format!("{hash:016x}"), total_read))
}
