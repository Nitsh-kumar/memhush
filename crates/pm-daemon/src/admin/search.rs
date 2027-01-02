use pm_core::{Permission, Principal, Project};
use pm_store::{StoreError, Vault};
use serde_json::{Value, json};

pub(super) fn results<G>(
    vault: &mut Vault,
    project: &Project,
    principal: Principal,
    request: &crate::Request,
    authorize_commit: impl FnOnce() -> Result<G, StoreError>,
) -> Result<Value, StoreError> {
    if let Principal::Adapter { host, .. } = principal
        && !vault.grant_allows(project, host, Permission::Recall)?
    {
        return Err(StoreError::Forbidden);
    }
    let params = &request.params;
    let query = params["query"].as_str().ok_or(StoreError::Invalid)?;
    let limit = params.get("k");
    if params
        .as_object()
        .is_none_or(|map| map.len() != 1 + usize::from(limit.is_some()))
    {
        return Err(StoreError::Invalid);
    }
    let k = limit.map_or(Ok(5), |n| {
        n.as_u64()
            .and_then(|v| u8::try_from(v).ok())
            .ok_or(StoreError::Invalid)
    })?;
    let empty = json!({"v":1,"id":request.id,"ok":true,"result":{"facts":[]}});
    let mut used = empty.to_string().len() + 1;
    let mut entries = Vec::new();
    for hit in vault.search_checked(project, query, k, authorize_commit)? {
        let entry = json!({"fact_id":hit.fact_id.to_string(),"revision_id":hit.revision_id.to_string(),
            "text":hit.text,"source":hit.source,"effective_at":hit.effective_at,"score":hit.score});
        used += entry.to_string().len() + usize::from(!entries.is_empty());
        if used > crate::FRAME_LIMIT {
            break;
        }
        entries.push(entry);
    }
    Ok(json!({"facts":entries}))
}
