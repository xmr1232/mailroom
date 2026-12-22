//! File moves and destination naming.
//!
//! Nothing here overwrites a file. A new name is picked for a clash, and a
//! move falls back to copy, verify and delete when a rename is not possible.

use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

/// Pick a free destination inside `dest_dir`. Never overwrites: a second
/// `report.pdf` becomes `report (1).pdf`.
pub fn resolve_destination(dest_dir: &Path, file_name: &str) -> io::Result<PathBuf> {
    fs::create_dir_all(dest_dir)?;
    let first = dest_dir.join(file_name);
    if !first.exists() {
        return Ok(first);
    }
    let path = Path::new(file_name);
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| file_name.to_string());
    let ext = path.extension().map(|e| e.to_string_lossy().to_string());
    for n in 1..10_000u32 {
        let candidate_name = match &ext {
            Some(ext) => format!("{stem} ({n}).{ext}"),
            None => format!("{stem} ({n})"),
        };
        let candidate = dest_dir.join(candidate_name);
        if !candidate.exists() {
            return Ok(candidate);
        }
    }
    Ok(dest_dir.join(format!("{file_name}.new")))
}

pub fn unique_dest(dest: &Path) -> PathBuf {
    if !dest.exists() {
        return dest.to_path_buf();
    }
    let parent = dest.parent().map(Path::to_path_buf).unwrap_or_default();
    let name = dest
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".to_string());
    for n in 1..10_000u32 {
        let candidate = parent.join(format!("{name}.{n}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    parent.join(format!("{name}.new"))
}

/// Move one file. Uses rename when possible, otherwise copies, verifies the
/// size, keeps the modification time, and removes the source.
pub fn move_file(src: &Path, dst: &Path, modified: Option<SystemTime>) -> io::Result<()> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    if fs::rename(src, dst).is_ok() {
        return Ok(());
    }

    // Rename can fail across volumes. Fall back to copy + verify + delete.
    let mut part_name = dst.as_os_str().to_os_string();
    part_name.push(".part");
    let part = PathBuf::from(part_name);

    let result = (|| -> io::Result<()> {
        let copied = fs::copy(src, &part)?;
        let original_len = fs::metadata(src)?.len();
        let copied_len = fs::metadata(&part)?.len();
        if copied != original_len || copied_len != original_len {
            return Err(io::Error::other(format!(
                "copied {copied_len} bytes but the original has {original_len} bytes"
            )));
        }
        if let Some(time) = modified {
            let _ = OpenOptions::new()
                .write(true)
                .open(&part)
                .and_then(|file| file.set_modified(time));
        }
        fs::rename(&part, dst)?;
        if let Err(e) = fs::remove_file(src) {
            let _ = fs::remove_file(dst);
            return Err(e);
        }
        Ok(())
    })();

    if result.is_err() {
        let _ = fs::remove_file(&part);
    }
    result
}

/// Mirror an absolute path into a relative layout:
/// `C:\Users\me\a.tmp` becomes `C/Users/me/a.tmp`.
pub fn mirror_path(original: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in original.components() {
        match component {
            Component::Prefix(prefix) => out.push(sanitize(&prefix.as_os_str().to_string_lossy())),
            Component::RootDir | Component::CurDir => {}
            Component::ParentDir => out.push("_up"),
            Component::Normal(part) => out.push(part),
        }
    }
    if out.as_os_str().is_empty() {
        out.push("file");
    }
    out
}

fn sanitize(prefix: &str) -> String {
    let cleaned: String = prefix
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "ROOT".to_string()
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_destination_never_overwrites() {
        let dir = std::env::temp_dir().join(format!("mailroom-moves-unit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("report.pdf"), b"first").unwrap();
        fs::write(dir.join("report (1).pdf"), b"second").unwrap();

        let next = resolve_destination(&dir, "report.pdf").unwrap();
        assert_eq!(next.file_name().unwrap(), "report (2).pdf");
        fs::write(&next, b"third").unwrap();
        let fourth = resolve_destination(&dir, "report.pdf").unwrap();
        assert_eq!(fourth.file_name().unwrap(), "report (3).pdf");

        let no_ext = resolve_destination(&dir, "Makefile").unwrap();
        assert_eq!(no_ext.file_name().unwrap(), "Makefile");
        fs::write(&no_ext, b"x").unwrap();
        let no_ext_again = resolve_destination(&dir, "Makefile").unwrap();
        assert_eq!(no_ext_again.file_name().unwrap(), "Makefile (1)");

        let _ = fs::remove_dir_all(&dir);
    }
}
