//! Project identity rules. Callers supply filesystem-canonicalized directories.
use crate::Project;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub struct ProjectRoots {
    roots: HashMap<PathBuf, Project>,
}

impl ProjectRoots {
    /// Only confirmed absolute roots with an exact UTF-8 representation can be registered.
    #[must_use]
    pub fn confirmed_root(root: &Path, confirmed: bool) -> Option<&str> {
        if !confirmed || !root.is_absolute() {
            return None;
        }
        root.to_str()
    }

    /// Search deepest first, by path components rather than string prefixes.
    pub fn candidates(directory: &Path) -> impl Iterator<Item = &Path> {
        directory.ancestors()
    }

    /// Return the existing or newly confirmed project for a canonical root.
    #[must_use]
    pub fn register(&mut self, root: PathBuf, confirmed: bool) -> Option<&Project> {
        let name = Self::confirmed_root(&root, confirmed)?.to_owned();
        Some(self.roots.entry(root).or_insert_with(|| Project::new(name)))
    }

    /// Resolve the closest registered ancestor of a canonical directory.
    #[must_use]
    pub fn resolve(&self, directory: &Path) -> Option<&Project> {
        Self::candidates(directory).find_map(|root| self.roots.get(root))
    }
}
