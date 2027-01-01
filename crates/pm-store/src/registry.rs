use crate::StoreError;
use pm_core::{Project, ProjectRoots};
use std::path::{Path, PathBuf};

/// In-memory registry for the M1 scope experiment. No persistence or grants.
#[derive(Default)]
pub struct ProjectRegistry {
    roots: ProjectRoots,
}

pub(crate) fn canonical_directory(path: &Path) -> Result<PathBuf, StoreError> {
    if !path.is_absolute() {
        return Err(StoreError::Invalid);
    }
    let root = path.canonicalize().map_err(|_| StoreError::Invalid)?;
    if !root.is_dir() {
        return Err(StoreError::Invalid);
    }
    Ok(root)
}

impl ProjectRegistry {
    /// Register an explicitly confirmed directory once.
    ///
    /// # Errors
    /// Rejects unconfirmed roots and directories without a canonical UTF-8 path.
    pub fn register(&mut self, path: &Path, confirmed: bool) -> Result<Project, StoreError> {
        self.roots
            .register(canonical_directory(path)?, confirmed)
            .cloned()
            .ok_or(StoreError::Invalid)
    }

    /// # Errors
    /// Rejects invalid or unregistered directories.
    pub fn resolve(&self, path: &Path) -> Result<&Project, StoreError> {
        self.roots
            .resolve(&canonical_directory(path)?)
            .ok_or(StoreError::NotFound)
    }
}
