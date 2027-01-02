use super::{Id, Project, StoreError, Vault, tickets::utc};
use rusqlite::{Connection, params};
use time::OffsetDateTime;

pub struct SearchHit {
    pub fact_id: Id,
    pub revision_id: Id,
    pub text: String,
    pub source: String,
    pub effective_at: String,
    pub score: f64,
}

// FTS5 computes BM25 statistics over the entire virtual table. Give each
// project a contentless index whose rowids are immutable revision sequences.
// Only a typed UUID can contribute to an SQL identifier.
fn index(project: Id) -> String {
    format!("lexical_{}", project.to_string().replace('-', ""))
}

const CURRENT: &str = "SELECT r.sequence FROM revisions r
 WHERE r.project_id=?1 AND r.effective_at<=?2 AND r.recorded_at<=?2
 AND NOT EXISTS (SELECT 1 FROM revisions n
   WHERE n.project_id=r.project_id AND n.fact_id=r.fact_id
   AND n.sequence>r.sequence AND n.effective_at<=?2 AND n.recorded_at<=?2)";

// Materialize changes on demand, including transitions caused by the clock
// alone. No other project or superseded document contributes to IDF.
fn refresh(db: &Connection, project: Id, now: &str) -> rusqlite::Result<()> {
    let table = index(project);
    db.execute_batch(&format!(
        "CREATE VIRTUAL TABLE IF NOT EXISTS {table}
        USING fts5(text,content='',contentless_delete=1)"
    ))?;
    db.execute(
        &format!("DELETE FROM {table} WHERE rowid NOT IN ({CURRENT})"),
        params![project.as_bytes(), now],
    )?;
    db.execute(
        &format!(
            "INSERT INTO {table}(rowid,text)
        SELECT sequence,text FROM revisions WHERE project_id=?1
        AND sequence IN ({CURRENT}) AND sequence NOT IN (SELECT rowid FROM {table})"
        ),
        params![project.as_bytes(), now],
    )?;
    Ok(())
}

impl Vault {
    /// Rank literal query terms over this project's current revisions only.
    /// # Errors
    /// Rejects invalid queries, stale scopes and failed index updates.
    pub fn search_checked<G>(
        &mut self,
        project: &Project,
        query: &str,
        k: u8,
        authorize_commit: impl FnOnce() -> Result<G, StoreError>,
    ) -> Result<Vec<SearchHit>, StoreError> {
        if !pm_core::valid_text(query) || query.trim().is_empty() || !(1..=20).contains(&k) {
            return Err(StoreError::Invalid);
        }
        self.fact_count(project)?;
        let terms = query
            .split(|c: char| !c.is_alphanumeric())
            .filter(|s| !s.is_empty())
            .map(|s| format!("\"{s}\""))
            .collect::<std::collections::BTreeSet<_>>();
        if terms.is_empty() {
            return Ok(Vec::new());
        }
        let expression = terms.into_iter().collect::<Vec<_>>().join(" OR ");
        let tx = self.db.transaction().map_err(|_| StoreError::Locked)?;
        let now = utc(OffsetDateTime::now_utc())?;
        refresh(&tx, project.id, &now).map_err(|_| StoreError::Locked)?;
        let hits = rank(&tx, project.id, &now, &expression, k).map_err(|_| StoreError::Locked)?;
        let _authorization = authorize_commit()?;
        tx.commit().map_err(|_| StoreError::Locked)?;
        Ok(hits)
    }
}

fn rank(
    db: &Connection,
    project: Id,
    now: &str,
    expression: &str,
    k: u8,
) -> rusqlite::Result<Vec<SearchHit>> {
    let table = index(project);
    let mut stmt = db.prepare(&format!(
        "SELECT r.fact_id,r.id,r.text,r.source,r.effective_at,-bm25({table})
        FROM {table} JOIN revisions r ON r.project_id=?1 AND r.sequence={table}.rowid
        WHERE {table} MATCH ?3 AND r.sequence IN ({CURRENT})
        ORDER BY bm25({table}),r.sequence DESC LIMIT ?4"
    ))?;
    stmt.query_map(params![project.as_bytes(), now, expression, k], |row| {
        Ok(SearchHit {
            fact_id: Id::from_bytes(row.get(0)?),
            revision_id: Id::from_bytes(row.get(1)?),
            text: row.get(2)?,
            source: row.get(3)?,
            effective_at: row.get(4)?,
            score: row.get(5)?,
        })
    })?
    .collect()
}

pub(super) fn remove_fact(db: &Connection, project: Id, fact: Id) -> rusqlite::Result<()> {
    let table = index(project);
    let exists: bool = db.query_one(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1)",
        [&table],
        |row| row.get(0),
    )?;
    if exists {
        db.execute(
            &format!(
                "DELETE FROM {table} WHERE rowid IN
            (SELECT sequence FROM revisions WHERE project_id=?1 AND fact_id=?2)"
            ),
            params![project.as_bytes(), fact.as_bytes()],
        )?;
    }
    Ok(())
}

pub(super) fn drop_index(db: &Connection, project: Id) -> rusqlite::Result<()> {
    db.execute_batch(&format!("DROP TABLE IF EXISTS {}", index(project)))
}
