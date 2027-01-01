//! Project identity rules. Callers supply filesystem-canonicalized directories.
use crate::Project;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub struct ProjectRoots {
    roots: HashMap<PathBuf, Project>,
}

impl ProjectRoots {
    /// Return the existing or newly confirmed project for a canonical root.
    #[must_use]
    pub fn register(&mut self, root: PathBuf, confirmed: bool) -> Option<&Project> {
        if !confirmed || !root.is_absolute() {
            return None;
        }
        let name = root.to_str()?.to_owned();
        Some(self.roots.entry(root).or_insert_with(|| Project::new(name)))
    }

    /// Resolve the closest registered ancestor of a canonical directory.
    #[must_use]
    pub fn resolve(&self, directory: &Path) -> Option<&Project> {
        directory.ancestors().find_map(|root| self.roots.get(root))
    }
}
