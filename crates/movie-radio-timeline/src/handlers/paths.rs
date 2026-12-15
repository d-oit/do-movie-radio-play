//! Shared path-collision checks for handlers that write deliverables.

use anyhow::{bail, Result};
use std::fs;
use std::path::{Path, PathBuf};

/// One path and the role it plays in a run. Two claims collide when they name
/// the same location after resolving relative aliases and symlinks, or when
/// both already exist and are the same file.
pub(crate) struct Claim<'a> {
    pub role: &'a str,
    pub path: &'a Path,
}

pub(crate) fn ensure_no_collisions(claims: &[Claim<'_>]) -> Result<()> {
    for (i, left) in claims.iter().enumerate() {
        for right in &claims[i + 1..] {
            if same_path(left.path, right.path) {
                bail!(
                    "{} path '{}' collides with {} path '{}'",
                    left.role,
                    left.path.display(),
                    right.role,
                    right.path.display()
                );
            }
        }
    }
    Ok(())
}

pub(crate) fn ensure_source_output_distinct(source: &Path, output: &Path) -> Result<()> {
    ensure_no_collisions(&[
        Claim {
            role: "input",
            path: source,
        },
        Claim {
            role: "output",
            path: output,
        },
    ])
}

fn same_path(left: &Path, right: &Path) -> bool {
    if normalize_path(left) == normalize_path(right) {
        return true;
    }
    matches!(
        (file_identity(left), file_identity(right)),
        (Some(a), Some(b)) if a == b
    )
}

/// Resolves symlinks in the existing prefix and removes `.`/`..` segments in
/// any non-existing suffix, so aliases compare equal before a run creates files.
pub(crate) fn normalize_path(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    };
    let mut existing = absolute.as_path();
    let mut remainder = Vec::new();
    while !existing.exists() {
        let Some(parent) = existing.parent() else {
            break;
        };
        if let Some(name) = existing.file_name() {
            remainder.push(name.to_os_string());
        }
        existing = parent;
    }
    let mut resolved = fs::canonicalize(existing).unwrap_or_else(|_| existing.to_path_buf());
    for part in remainder.into_iter().rev() {
        match part.to_str() {
            Some(".") | None => {}
            Some("..") => {
                resolved.pop();
            }
            Some(_) => resolved.push(part),
        }
    }
    resolved
}

#[cfg(unix)]
fn file_identity(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(path).ok().map(|meta| (meta.dev(), meta.ino()))
}

#[cfg(not(unix))]
fn file_identity(_path: &Path) -> Option<(u64, u64)> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_and_alias_paths_collide() {
        let dir = tempfile::tempdir().expect("tempdir");
        let input = dir.path().join("film.wav");
        fs::write(&input, b"RIFF").expect("write input");
        let output = dir.path().join(".").join("film.wav");
        assert!(ensure_source_output_distinct(&input, &output).is_err());
    }

    #[test]
    fn distinct_files_do_not_collide() {
        let dir = tempfile::tempdir().expect("tempdir");
        let input = dir.path().join("film.wav");
        let output = dir.path().join("out.wav");
        fs::write(&input, b"RIFF").expect("write input");
        assert!(ensure_source_output_distinct(&input, &output).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn symlink_alias_collides() {
        let dir = tempfile::tempdir().expect("tempdir");
        let input = dir.path().join("film.wav");
        let link = dir.path().join("link.wav");
        fs::write(&input, b"RIFF").expect("write input");
        std::os::unix::fs::symlink(&input, &link).expect("symlink");
        assert!(ensure_source_output_distinct(&input, &link).is_err());
    }
}
