use pm_core::{Grant, Host, Permission, Project};

#[test]
fn same_named_roots_have_distinct_project_ids() {
    let first = Project::new("/synthetic/alpha/dashboard");
    let second = Project::new("/synthetic/beta/dashboard");

    assert_ne!(first.id, second.id);
}

#[test]
fn new_grants_deny_every_permission_for_each_host() {
    let project = Project::new("/synthetic/dashboard");
    for host in [
        Host::ClaudeCode,
        Host::Codex,
        Host::Hermes,
        Host::OpenClaw,
        Host::LocalCli,
    ] {
        let grant = Grant::new(host, project.id);
        for permission in [
            Permission::Save,
            Permission::Recall,
            Permission::Forget,
            Permission::AutomaticSharing,
        ] {
            assert!(
                !grant.allows(permission),
                "{host:?} unexpectedly allowed {permission:?}"
            );
        }
    }
}
