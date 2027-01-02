use pm_core::{Principal, Project, WriteMethod};
use pm_store::{RevisionWrite, StoreError, Ticket, Vault};
use serde_json::{Value, json};

pub(super) fn parse_ticket(request: &crate::Request) -> Result<Ticket, StoreError> {
    Ok(Ticket {
        id: request
            .mutation_id
            .as_deref()
            .ok_or(StoreError::Invalid)?
            .parse()
            .map_err(|()| StoreError::Invalid)?,
        generation: request.generation.ok_or(StoreError::Invalid)?,
        expires_at: request.expires_at.clone().ok_or(StoreError::Invalid)?,
    })
}

pub(super) fn write_revision<G>(
    vault: &mut Vault,
    project: &Project,
    principal: Principal,
    request: &crate::Request,
    method: WriteMethod,
    authorize_commit: impl FnOnce() -> Result<G, StoreError>,
) -> Result<Value, StoreError> {
    let params = request.params.as_object().ok_or(StoreError::Invalid)?;
    let field = |field: &str| {
        params
            .get(field)
            .and_then(Value::as_str)
            .ok_or(StoreError::Invalid)
    };
    let revision = match method {
        WriteMethod::Save if params.len() == 1 => RevisionWrite::Save(field("text")?),
        WriteMethod::Correct if params.len() == 3 => RevisionWrite::Correct {
            fact_id: field("fact_id")?
                .parse()
                .map_err(|()| StoreError::Invalid)?,
            text: field("text")?,
            effective_at: field("effective_at")?,
        },
        _ => return Err(StoreError::Invalid),
    };
    let ticket = parse_ticket(request)?;
    let receipt =
        vault.write_revision_checked(project, principal, &ticket, revision, authorize_commit)?;
    let mut result = json!({"fact_id":receipt.fact_id.to_string(),"revision_id":receipt.revision_id.to_string()});
    if method == WriteMethod::Correct {
        result["recorded_at"] = json!(receipt.recorded_at);
        result["pinned"] = json!(false);
    }
    Ok(result)
}

pub(super) fn forget<G>(
    vault: &mut Vault,
    project: &Project,
    principal: Principal,
    request: &crate::Request,
    authorize_commit: impl FnOnce() -> Result<G, StoreError>,
) -> Result<Value, StoreError> {
    let params = request
        .params
        .as_object()
        .filter(|p| p.len() == 1)
        .ok_or(StoreError::Invalid)?;
    let fact = params
        .get("fact_id")
        .and_then(Value::as_str)
        .ok_or(StoreError::Invalid)?
        .parse()
        .map_err(|()| StoreError::Invalid)?;
    vault.forget_checked(
        project,
        principal,
        &parse_ticket(request)?,
        fact,
        authorize_commit,
    )?;
    Ok(json!({"forgotten":true}))
}

pub(super) fn purge<G>(
    vault: &mut Vault,
    project: &Project,
    principal: Principal,
    request: &crate::Request,
    authorize_commit: impl FnOnce() -> Result<G, StoreError>,
) -> Result<u64, StoreError> {
    if principal != Principal::Local {
        return Err(StoreError::Forbidden);
    }
    if request.params != json!({"confirmed":true}) {
        return Err(StoreError::Invalid);
    }
    vault.purge_checked(
        project,
        principal,
        &parse_ticket(request)?,
        true,
        authorize_commit,
    )
}

pub(super) fn begin<G>(
    vault: &mut Vault,
    project: &Project,
    principal: Principal,
    params: &Value,
    authorize_commit: impl FnOnce() -> Result<G, StoreError>,
) -> Result<Value, StoreError> {
    let method = params["method"]
        .as_str()
        .and_then(WriteMethod::from_wire)
        .ok_or(StoreError::Invalid)?;
    let ticket = vault.begin_write_checked(project, principal, method, authorize_commit)?;
    Ok(
        json!({"mutation_id":ticket.id.to_string(),"generation":ticket.generation,"expires_at":ticket.expires_at}),
    )
}
