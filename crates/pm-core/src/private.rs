use std::fs;
use std::io::{self, ErrorKind};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

#[must_use]
pub fn private(meta: &fs::Metadata, mode: u32) -> bool {
    meta.uid() == rustix::process::geteuid().as_raw() && meta.mode() & 0o7777 == mode
}

/// Validate a physical, owner-only data directory before using its contents.
/// # Errors
/// Rejects unsafe permissions, links and untrusted ancestors.
pub fn validate_directory(dir: &Path) -> io::Result<()> {
    if !dir.is_absolute() {
        return Err(ErrorKind::PermissionDenied.into());
    }
    // Validate from the filesystem root down before trusting the leaf.
    // Sticky scratch directories permit creation but protect owned entries.
    let ancestors: Vec<_> = dir.ancestors().skip(1).collect();
    for parent in ancestors.into_iter().rev() {
        let meta = parent.symlink_metadata()?;
        if !meta.is_dir()
            || (meta.uid() != 0 && meta.uid() != rustix::process::geteuid().as_raw())
            || (meta.mode() & 0o022 != 0 && meta.mode() & 0o1000 == 0)
        {
            return Err(ErrorKind::PermissionDenied.into());
        }
    }
    let info = dir.symlink_metadata()?;
    if !info.is_dir() || !private(&info, 0o700) || dir.canonicalize()? != dir {
        return Err(ErrorKind::PermissionDenied.into());
    }
    for parent in dir.ancestors() {
        // Git worktrees use a .git file instead of a directory.
        match parent.join(".git").symlink_metadata() {
            Err(e) if e.kind() == ErrorKind::NotFound => (),
            _ => return Err(ErrorKind::PermissionDenied.into()),
        }
    }
    Ok(())
}
