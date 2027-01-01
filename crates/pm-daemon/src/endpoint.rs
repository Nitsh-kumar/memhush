use std::fs;
use std::io::{self, ErrorKind};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;

fn private(meta: &fs::Metadata, mode: u32) -> bool {
    meta.uid() == rustix::process::geteuid().as_raw() && meta.mode() & 0o7777 == mode
}

pub fn bind(path: &Path) -> io::Result<(fs::File, UnixListener)> {
    let dir = path.parent().ok_or(ErrorKind::InvalidInput)?;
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
    let lock = fs::File::open(dir)?;
    lock.try_lock()?;
    match path.symlink_metadata() {
        Ok(meta) if meta.file_type().is_socket() && private(&meta, 0o600) => {
            // An unrelated listener may not use our directory lock.
            match UnixStream::connect(path) {
                Err(e) if e.kind() == ErrorKind::ConnectionRefused => fs::remove_file(path)?,
                _ => return Err(ErrorKind::AddrInUse.into()),
            }
        }
        Err(e) if e.kind() == ErrorKind::NotFound => (),
        _ => return Err(ErrorKind::PermissionDenied.into()),
    }
    // Run before creating any threads. Keep future daemon files private too.
    rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o177));
    let listener = UnixListener::bind(path)?;
    rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o077));
    Ok((lock, listener))
}
