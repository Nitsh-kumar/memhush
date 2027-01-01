use super::{Id, Project, StoreError, Vault};
use rusqlite::{OptionalExtension, params};

pub struct HistoryEntry {
    pub id: Id,
    pub prior_revision_id: Option<Id>,
    pub text: String,
    pub source: String,
    pub recorded_at: String,
    pub effective_at: String,
    pub sequence: u64,
}

impl Vault {
    /// # Errors
    /// Rejects unknown or stale scopes and unreadable stores.
    pub fn fact_count(&self, project: &Project) -> Result<u64, StoreError> {
        self.db
            .query_one(
                "SELECT (SELECT count(*) FROM facts WHERE project_id = p.id)
             FROM projects p WHERE p.id = ?1 AND p.generation = ?2 AND p.root COLLATE BINARY = ?3",
                params![
                    project.id.as_bytes(),
                    i64::try_from(project.generation).map_err(|_| StoreError::Invalid)?,
                    project.canonical_root
                ],
                |row| {
                    u64::try_from(row.get::<_, i64>(0)?).map_err(|_| rusqlite::Error::InvalidQuery)
                },
            )
            .optional()
            .map_err(|_| StoreError::Locked)?
            .ok_or(StoreError::NotFound)
    }

    /// # Errors
    /// Unknown facts and foreign facts both return `NotFound`.
    pub fn next_revision(
        &self,
        project: &Project,
        fact: Id,
        after: u64,
    ) -> Result<Option<HistoryEntry>, StoreError> {
        // A left join distinguishes an exhausted cursor from an inaccessible fact.
        self.db.query_one(
            "SELECT r.id, r.prior_revision_id, r.text, r.source, r.recorded_at, r.effective_at, r.sequence
             FROM projects p JOIN facts f ON f.project_id = p.id
             LEFT JOIN revisions r ON r.project_id = f.project_id AND r.fact_id = f.id AND r.sequence > ?5
             WHERE p.id = ?1 AND p.generation = ?2 AND p.root COLLATE BINARY = ?3 AND f.id = ?4
             ORDER BY r.sequence LIMIT 1",
            params![project.id.as_bytes(), i64::try_from(project.generation).map_err(|_| StoreError::Invalid)?, project.canonical_root, fact.as_bytes(),
                i64::try_from(after).map_err(|_| StoreError::Invalid)?],
            |row| {
                let Some(id) = row.get::<_,Option<[u8;16]>>(0)? else { return Ok(None); };
                Ok(Some(HistoryEntry {
                    id: Id::from_bytes(id),
                    prior_revision_id: row.get::<_,Option<[u8;16]>>(1)?.map(Id::from_bytes),
                    text: row.get(2)?,
                    source: row.get(3)?,
                    recorded_at: row.get(4)?,
                    effective_at: row.get(5)?,
                    sequence: u64::try_from(row.get::<_, i64>(6)?).map_err(|_| rusqlite::Error::InvalidQuery)?,
                }))
            },
        ).optional().map_err(|_| StoreError::Locked)?.ok_or(StoreError::NotFound)
    }
}
