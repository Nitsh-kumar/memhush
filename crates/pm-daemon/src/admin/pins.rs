use pm_core::{Principal, Project};
use pm_store::{PinChange, StoreError, Vault};
use serde_json::{Value, json};

pub(super) fn write<G>(
    vault: &mut Vault,
    project: &Project,
    principal: Principal,
    request: &crate::Request,
    authorize_commit: impl FnOnce() -> Result<G, StoreError>,
) -> Result<Value, StoreError> {
    if request
        .params
        .as_object()
        .is_none_or(|params| params.len() != 3)
    {
        return Err(StoreError::Invalid);
    }
    let id = |key: &str| {
        request.params[key]
            .as_str()
            .ok_or(StoreError::Invalid)?
            .parse()
            .map_err(|()| StoreError::Invalid)
    };
    let pin = PinChange {
        fact_id: id("fact_id")?,
        revision_id: id("revision_id")?,
        enabled: request.params["enabled"]
            .as_bool()
            .ok_or(StoreError::Invalid)?,
    };
    let ticket = super::mutations::parse_ticket(request)?;
    vault.set_pin_checked(project, principal, &ticket, &pin, authorize_commit)?;
    Ok(
        json!({"fact_id":pin.fact_id.to_string(),"revision_id":pin.revision_id.to_string(),"enabled":pin.enabled}),
    )
}

pub(super) fn list(
    vault: &Vault,
    project: &Project,
    request: &crate::Request,
) -> Result<Value, StoreError> {
    let empty = json!({"v":1,"id":request.id,"ok":true,"result":{"facts":[]}});
    let mut used = empty.to_string().len() + 1;
    let mut entries = Vec::new();
    // UUID fields alone take more than 64 bytes per entry.
    for pin in vault.pins(project, 1024)? {
        let entry = json!({
            "fact_id":pin.fact_id.to_string(),"revision_id":pin.revision_id.to_string(),
            "text":pin.text,"source":pin.source,"effective_at":pin.effective_at
        });
        used += entry.to_string().len() + usize::from(!entries.is_empty());
        if used > crate::FRAME_LIMIT {
            break;
        }
        entries.push(entry);
    }
    Ok(json!({"facts":entries}))
}
