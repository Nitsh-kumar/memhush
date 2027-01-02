use super::{Project, StoreError, Vault};
use pm_core::{Host, Permission, WriteMethod};
use rusqlite::{Connection, OptionalExtension, params};

pub(super) const GRANTS: &str = "CREATE TABLE grants (
    project_id BLOB NOT NULL REFERENCES projects(id),
    host TEXT NOT NULL CHECK(host IN ('claude_code','codex','hermes','openclaw')),
    permission TEXT NOT NULL CHECK(permission IN ('save','recall','forget','automatic_sharing')),
    PRIMARY KEY(project_id,host,permission)
) STRICT";

pub(super) fn host_key(host: Host) -> Result<&'static str, StoreError> {
    match host {
        Host::ClaudeCode => Ok("claude_code"),
        Host::Codex => Ok("codex"),
        Host::Hermes => Ok("hermes"),
        Host::OpenClaw => Ok("openclaw"),
        Host::LocalCli => Err(StoreError::Invalid),
    }
}

fn permission_key(permission: Permission) -> &'static str {
    match permission {
        Permission::Save => "save",
        Permission::Recall => "recall",
        Permission::Forget => "forget",
        Permission::AutomaticSharing => "automatic_sharing",
    }
}

pub(super) fn allows(
    db: &Connection,
    project: &Project,
    host: Host,
    permission: Permission,
) -> Result<bool, StoreError> {
    let host = host_key(host)?;
    let permission = permission_key(permission);
    let generation = i64::try_from(project.generation).map_err(|_| StoreError::Invalid)?;
    db.query_one(
        "SELECT EXISTS(SELECT 1 FROM grants WHERE project_id=?1 AND host=?4 AND permission=?5)
         FROM projects WHERE id=?1 AND generation=?2 AND root COLLATE BINARY=?3",
        params![
            project.id.as_bytes(),
            generation,
            project.canonical_root,
            host,
            permission
        ],
        |row| row.get(0),
    )
    .optional()
    .map_err(|_| StoreError::Locked)?
    .ok_or(StoreError::StaleGeneration)
}

impl Vault {
    /// Read the current grant for this project and host.
    /// # Errors
    /// Rejects stale project bindings and failed storage reads.
    pub fn grant_allows(
        &self,
        project: &Project,
        host: Host,
        permission: Permission,
    ) -> Result<bool, StoreError> {
        allows(&self.db, project, host, permission)
    }

    /// Persist an explicit local decision for one permission.
    /// # Errors
    /// Rejects unconfirmed decisions, stale project bindings and failed commits.
    pub fn set_grant(
        &mut self,
        project: &Project,
        host: Host,
        permission: Permission,
        enabled: bool,
        confirmed: bool,
    ) -> Result<(), StoreError> {
        if !confirmed {
            return Err(StoreError::Forbidden);
        }
        let host = host_key(host)?;
        let operation = permission_key(permission);
        let generation = i64::try_from(project.generation).map_err(|_| StoreError::Invalid)?;
        let tx = self.db.transaction().map_err(|_| StoreError::Locked)?;
        let current = tx.query_one(
            "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1 AND generation=?2 AND root COLLATE BINARY=?3)",
            params![project.id.as_bytes(), generation, project.canonical_root],
            |row| row.get::<_, bool>(0),
        ).map_err(|_| StoreError::Locked)?;
        if !current {
            return Err(StoreError::StaleGeneration);
        }
        let statement = if enabled {
            "INSERT INTO grants(project_id,host,permission) VALUES(?1,?2,?3)
             ON CONFLICT(project_id,host,permission) DO NOTHING"
        } else {
            "DELETE FROM grants WHERE project_id=?1 AND host=?2 AND permission=?3"
        };
        tx.execute(statement, params![project.id.as_bytes(), host, operation])
            .map_err(|_| StoreError::Locked)?;
        let revoked = match (enabled, permission) {
            (false, Permission::Save) => Some(WriteMethod::Save),
            (false, Permission::Forget) => Some(WriteMethod::Forget),
            _ => None,
        };
        if let Some(method) = revoked {
            super::tickets::invalidate_adapter_writes(&tx, project.id, host, method)?;
        }
        tx.commit().map_err(|_| StoreError::Locked)
    }
}
