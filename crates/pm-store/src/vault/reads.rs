use super::{Id, Project, StoreError, Vault, tickets::utc};
use rusqlite::{Connection, OptionalExtension, Row, params};
use time::{OffsetDateTime, UtcOffset};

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
            history_entry,
        ).optional().map_err(|_| StoreError::Locked)?.ok_or(StoreError::NotFound)
    }

    /// Resolve the latest committed revision whose effective and recorded times
    /// are at or before their respective cutoffs.
    ///
    /// # Errors
    /// Returns `NotFound` for missing or inaccessible facts, including stale
    /// scopes. Invalid cutoffs and unreadable stores also fail.
    pub fn revision_at(
        &self,
        project: &Project,
        fact: Id,
        effective_cutoff: OffsetDateTime,
        recorded_cutoff: OffsetDateTime,
    ) -> Result<Option<HistoryEntry>, StoreError> {
        revision_at(&self.db, project, fact, effective_cutoff, recorded_cutoff)
    }
}

pub(super) fn revision_at(
    db: &Connection,
    project: &Project,
    fact: Id,
    effective_cutoff: OffsetDateTime,
    recorded_cutoff: OffsetDateTime,
) -> Result<Option<HistoryEntry>, StoreError> {
    let cutoff = |at: OffsetDateTime| {
        utc(at
            .checked_to_offset(UtcOffset::UTC)
            .ok_or(StoreError::Invalid)?)
    };
    let generation = i64::try_from(project.generation).map_err(|_| StoreError::Invalid)?;
    // The left join preserves the fact when no revision passes both cutoffs.
    db.query_one(
        "SELECT r.id, r.prior_revision_id, r.text, r.source, r.recorded_at, r.effective_at, r.sequence
         FROM projects p JOIN facts f ON f.project_id = p.id
         LEFT JOIN revisions r ON r.project_id = f.project_id AND r.fact_id = f.id
                              AND r.effective_at <= ?5 AND r.recorded_at <= ?6
         WHERE p.id = ?1 AND p.generation = ?2 AND p.root COLLATE BINARY = ?3 AND f.id = ?4
         ORDER BY r.sequence DESC LIMIT 1",
        params![
            project.id.as_bytes(),
            generation,
            project.canonical_root,
            fact.as_bytes(),
            cutoff(effective_cutoff)?,
            cutoff(recorded_cutoff)?,
        ],
        history_entry,
    )
    .optional()
    .map_err(|_| StoreError::Locked)?
    .ok_or(StoreError::NotFound)
}

fn history_entry(row: &Row<'_>) -> rusqlite::Result<Option<HistoryEntry>> {
    let Some(id) = row.get::<_, Option<[u8; 16]>>(0)? else {
        return Ok(None);
    };
    Ok(Some(HistoryEntry {
        id: Id::from_bytes(id),
        prior_revision_id: row.get::<_, Option<[u8; 16]>>(1)?.map(Id::from_bytes),
        text: row.get(2)?,
        source: row.get(3)?,
        recorded_at: row.get(4)?,
        effective_at: row.get(5)?,
        sequence: u64::try_from(row.get::<_, i64>(6)?)
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DatabaseKey, KeyProvider};
    use std::cell::OnceCell;
    use std::os::unix::fs::PermissionsExt;
    use time::macros::datetime;

    #[derive(Default)]
    struct Keys(OnceCell<DatabaseKey>);

    impl KeyProvider for Keys {
        fn store_new(&self, key: &DatabaseKey) -> Result<(), StoreError> {
            self.0.set(key.clone()).map_err(|_| StoreError::Locked)
        }

        fn load(&self) -> Result<DatabaseKey, StoreError> {
            self.0.get().cloned().ok_or(StoreError::Locked)
        }
    }

    #[test]
    fn revision_at_respects_both_cutoffs_and_scope_after_reopen() {
        let fixture = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")
            .unwrap();
        let directory = fixture.path().canonicalize().unwrap();
        let keys = Keys::default();
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        Vault::initialize(&directory, &keys, true).unwrap();
        let mut vault = Vault::unlock(&directory, &keys).unwrap();
        let project = vault.register(first.path(), true).unwrap();
        let other = vault.register(second.path(), true).unwrap();
        let fact = Id::new();
        let revisions = [Id::new(), Id::new(), Id::new(), Id::new()];

        // Use explicit recorded times so the tie and cutoff boundaries are deterministic.
        vault
            .db
            .execute(
                "INSERT INTO facts(project_id,id) VALUES(?1,?2)",
                [project.id.as_bytes(), fact.as_bytes()],
            )
            .unwrap();
        for (index, ((text, effective_at, recorded_at), revision)) in [
            (
                "synthetic initial",
                "2027-01-10T00:00:00.000000Z",
                "2027-01-10T00:00:00.000000Z",
            ),
            (
                "synthetic scheduled",
                "2027-02-10T00:00:00.000000Z",
                "2027-01-11T00:00:00.000000Z",
            ),
            (
                "synthetic retroactive",
                "2027-01-05T00:00:00.000000Z",
                "2027-01-12T00:00:00.123456Z",
            ),
            (
                "synthetic tied",
                "2027-01-05T00:00:00.000000Z",
                "2027-01-12T00:00:00.123456Z",
            ),
        ]
        .into_iter()
        .zip(revisions)
        .enumerate()
        {
            let sequence = i64::try_from(index + 1).unwrap();
            let prior = index
                .checked_sub(1)
                .map(|index| revisions[index].as_bytes());
            vault.db.execute(
                "INSERT INTO revisions(project_id,fact_id,id,prior_revision_id,sequence,text,source,effective_at,recorded_at)
                 VALUES(?1,?2,?3,?4,?5,?6,'local',?7,?8)",
                params![project.id.as_bytes(), fact.as_bytes(), revision.as_bytes(), prior, sequence, text, effective_at, recorded_at],
            ).unwrap();
        }

        vault.lock().unwrap();
        let vault = Vault::unlock(&directory, &keys).unwrap();
        let at = |effective: OffsetDateTime, recorded: OffsetDateTime| {
            vault
                .revision_at(&project, fact, effective, recorded)
                .unwrap()
        };
        let january = datetime!(2027-01-15 00:00 UTC);
        let february = datetime!(2027-02-09 19:00 -5:00);
        let prior_knowledge = datetime!(2027-01-12 00:00:00.123455 UTC);
        let current_knowledge = datetime!(2027-01-12 05:30:00.123456 +5:30);

        assert_eq!(at(january, prior_knowledge).unwrap().id, revisions[0]);
        assert_eq!(at(february, prior_knowledge).unwrap().id, revisions[1]);
        let latest = at(january, current_knowledge).unwrap();
        assert_eq!(latest.id, revisions[3]);
        assert_eq!(latest.sequence, 4);
        assert_eq!(latest.prior_revision_id, Some(revisions[2]));
        assert!(latest.text.eq("synthetic tied"));
        assert_eq!(latest.source, "local");
        assert_eq!(latest.effective_at, "2027-01-05T00:00:00.000000Z");
        assert_eq!(latest.recorded_at, "2027-01-12T00:00:00.123456Z");
        assert!(at(datetime!(2027-01-01 00:00 UTC), current_knowledge).is_none());
        assert!(at(january, datetime!(2027-01-09 00:00 UTC)).is_none());

        let mut stale = project.clone();
        stale.generation += 1;
        for (scope, id) in [(&project, Id::new()), (&other, fact), (&stale, fact)] {
            assert!(matches!(
                vault.revision_at(scope, id, january, current_knowledge),
                Err(StoreError::NotFound)
            ));
        }
    }
}
