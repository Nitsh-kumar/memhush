//! SCOPE-01 public registration and resolution cases.
use pm_store::{ProjectRegistry, StoreError};
use std::os::unix::fs::symlink;

#[test]
fn registration_requires_confirmation_and_is_idempotent_for_aliases() {
    let root = tempfile::tempdir().unwrap();
    let alias = root.path().join("alias");
    symlink(root.path(), &alias).unwrap();
    let mut registry = ProjectRegistry::default();
    assert!(registry.register(root.path(), false).is_err());
    assert!(registry.resolve(&alias).is_err());
    let project = registry.register(root.path(), true).unwrap();
    assert_eq!(project.generation, 1);
    assert_eq!(registry.register(&alias, true).unwrap(), project);
    assert_eq!(registry.resolve(&alias).unwrap(), &project);
}

#[test]
fn most_specific_root_wins_without_matching_sibling_prefixes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("team");
    let nested = root.join("dashboard");
    let child = nested.join("src");
    let sibling = dir.path().join("teamwork");
    std::fs::create_dir_all(&child).unwrap();
    std::fs::create_dir(&sibling).unwrap();
    let mut registry = ProjectRegistry::default();
    let parent = registry.register(&root, true).unwrap();
    assert_eq!(registry.resolve(&child).unwrap(), &parent);
    let project = registry.register(&nested, true).unwrap();
    assert_ne!(parent.id, project.id);
    assert_eq!(registry.resolve(&child).unwrap(), &project);
    assert!(registry.resolve(&sibling).is_err());
    assert!(registry.resolve(&root.join("missing")).is_err());
    symlink(&sibling, root.join("outside")).unwrap();
    assert!(registry.resolve(&root.join("outside")).is_err());
}

#[test]
fn same_named_registered_roots_get_independent_v4_uuids() {
    let dir = tempfile::tempdir().unwrap();
    let mut registry = ProjectRegistry::default();
    let mut ids = std::collections::HashSet::new();
    for team in ["alpha", "beta"] {
        let root = dir.path().join(team).join("dashboard");
        std::fs::create_dir_all(&root).unwrap();
        let project = registry.register(&root, true).unwrap();
        assert!(ids.insert(project.id));
        assert_eq!(project.id.as_bytes()[6] >> 4, 4);
        assert_eq!(project.id.as_bytes()[8] >> 6, 2);
        assert_eq!(registry.resolve(&root).unwrap(), &project);
    }
}

#[test]
fn relative_paths_cannot_select_the_daemons_working_directory() {
    let mut registry = ProjectRegistry::default();
    assert!(registry.register(std::path::Path::new("."), true).is_err());
    assert!(matches!(
        registry.resolve(std::path::Path::new(".")),
        Err(StoreError::Invalid)
    ));
}
