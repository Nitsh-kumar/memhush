use pm_core::{Id, Project};
use pm_store::{StoreError, Vault};
use serde_json::{Value, json};

pub(super) fn page(
    vault: &Vault,
    project: &Project,
    request: &crate::Request,
) -> Result<Value, StoreError> {
    let params = &request.params;
    let fact: Id = params["fact_id"]
        .as_str()
        .ok_or(StoreError::Invalid)?
        .parse()
        .map_err(|()| StoreError::Invalid)?;
    let cursor = params.get("after_sequence");
    if params
        .as_object()
        .is_none_or(|map| map.len() != 1 + usize::from(cursor.is_some()))
    {
        return Err(StoreError::Invalid);
    }
    let mut after = cursor.map_or(Ok(0), |value| value.as_u64().ok_or(StoreError::Invalid))?;

    // Reserve the envelope, escaped transport ID, largest cursor and newline.
    let empty = json!({"v":1,"id":request.id,"ok":true,"result":{
        "fact_id":fact.to_string(),"revisions":[],"next_sequence":u64::MAX}});
    let mut used = empty.to_string().len() + 1;
    let mut rows = Vec::new();
    let next = loop {
        let Some(entry) = vault.next_revision(project, fact, after)? else {
            break None;
        };
        let row = json!({"revision_id":entry.id.to_string(),
            "prior_revision_id":entry.prior_revision_id.map(|id|id.to_string()),
            "sequence":entry.sequence,"source":entry.source,"text":entry.text,
            "effective_at":entry.effective_at,"recorded_at":entry.recorded_at});
        used += row.to_string().len() + usize::from(!rows.is_empty());
        if used > crate::FRAME_LIMIT {
            if rows.is_empty() {
                return Err(StoreError::Invalid);
            }
            break Some(after);
        }
        after = entry.sequence;
        rows.push(row);
    };
    Ok(json!({"fact_id":fact.to_string(),"revisions":rows,"next_sequence":next}))
}
