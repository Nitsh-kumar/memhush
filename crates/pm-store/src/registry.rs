use crate::StoreError;
use pm_core::Project;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// In-memory registry for the M1 scope experiment. No persistence or grants.
#[derive(Default)]
pub struct ProjectRegistry {
    roots: HashMap<PathBuf, Project>,
}

fn canonical_directory(path: &Path) -> Result<PathBuf, StoreError> {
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
        if !confirmed {
            return Err(StoreError::Invalid);
        }
        let root = canonical_directory(path)?;
        let name = root.to_str().ok_or(StoreError::Invalid)?.to_owned();
        Ok(self
            .roots
            .entry(root)
            .or_insert_with(|| Project::new(name))
            .clone())
    }

    /// # Errors
    /// Rejects invalid or unregistered directories.
    pub fn resolve(&self, path: &Path) -> Result<&Project, StoreError> {
        canonical_directory(path)?
            .ancestors()
            .find_map(|root| self.roots.get(root))
            .ok_or(StoreError::NotFound)
    }
}
