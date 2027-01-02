mod history;
mod mutations;
mod pins;
mod search;
use pm_core::{Id, Principal, Project, WriteMethod};
use pm_store::{DatabaseKey, KeyProvider, StoreError, Vault};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

struct LocalKeys;

#[cfg(target_os = "macos")]
fn provider() -> Result<pm_store::MacKeychain, StoreError> {
    use security_framework::os::macos::keychain::SecKeychain;
    let path = std::env::var_os("MEMHUSH_KEYCHAIN").ok_or(StoreError::Locked)?;
    if !Path::new(&path).is_absolute() {
        return Err(StoreError::Locked);
    }
    let chain = SecKeychain::open(path).map_err(|_| StoreError::Locked)?;
    Ok(pm_store::MacKeychain::new(chain, "primary"))
}

impl KeyProvider for LocalKeys {
    fn store_new(&self, key: &DatabaseKey) -> Result<(), StoreError> {
        #[cfg(target_os = "macos")]
        {
            provider()?.store_new(key)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = key;
            Err(StoreError::Locked)
        }
    }

    fn load(&self) -> Result<DatabaseKey, StoreError> {
        #[cfg(target_os = "macos")]
        {
            provider()?.load()
        }
        #[cfg(not(target_os = "macos"))]
        {
            Err(StoreError::Locked)
        }
    }
}

struct Session {
    directory: PathBuf,
    project: Project,
    principal: Principal,
}

pub struct State {
    dir: PathBuf,
    vault: Option<Vault>,
    sessions: HashMap<Id, Session>,
    #[cfg(test)]
    close_vault: fn(Vault) -> Result<(), StoreError>,
}

impl State {
    pub fn new(dir: &Path) -> Self {
        Self {
            dir: dir.to_owned(),
            vault: None,
            sessions: HashMap::new(),
            #[cfg(test)]
            close_vault: Vault::lock,
        }
    }

    pub fn disconnect(&mut self, id: Id) {
        self.sessions.remove(&id);
    }

    pub fn dispatch(
        &mut self,
        request: &crate::Request,
        bound: &mut Option<Id>,
        permit: &crate::admission::Permit<'_>,
    ) -> Result<Value, StoreError> {
        let method = request.method.as_str();
        let params = &request.params;
        let write_method = WriteMethod::from_wire(method);
        if write_method.is_none()
            && (request.mutation_id.is_some()
                || request.generation.is_some()
                || request.expires_at.is_some())
        {
            return Err(StoreError::Invalid);
        }
        if method == "memory.health" && request.session.is_none() {
            return self.bootstrap(method, params);
        }
        if bound.is_some()
            || request.session.is_some()
            || write_method.is_some()
            || matches!(
                method,
                "memory.status"
                    | "memory.history"
                    | "memory.pins"
                    | "memory.search"
                    | "memory.recall"
                    | "mutation.begin"
            )
        {
            let vault = self.vault.as_mut().ok_or(StoreError::Locked)?;
            let id = bound.ok_or(StoreError::Forbidden)?;
            let session = self.sessions.get(&id).ok_or(StoreError::Forbidden)?;
            if request.session.as_deref() != Some(id.to_string().as_str()) {
                return Err(StoreError::Forbidden);
            }
            let project = &session.project;
            let principal = session.principal;
            if !vault
                .resolve(&session.directory)
                .is_ok_and(|current| current == *project)
            {
                self.sessions.remove(&id);
                return Err(StoreError::Forbidden);
            }
            let authorize_commit = || {
                #[cfg(test)]
                observe_request("before_commit");
                permit.authorize_commit()
            };
            return match method {
                "mutation.begin" if params.as_object().is_some_and(|p| p.len() == 1) => {
                    mutations::begin(vault, project, principal, params, authorize_commit)
                }
                "memory.save" | "memory.correct" => mutations::write_revision(
                    vault,
                    project,
                    principal,
                    request,
                    write_method.ok_or(StoreError::Invalid)?,
                    authorize_commit,
                ),
                "memory.search" | "memory.recall" => {
                    search::results(vault, project, principal, request, authorize_commit)
                }
                "memory.purge" => {
                    let generation =
                        mutations::purge(vault, project, principal, request, authorize_commit)?;
                    let purged = project.id;
                    self.sessions.retain(|_, s| s.project.id != purged);
                    Ok(json!({"purged":true,"generation":generation}))
                }
                "memory.forget" => {
                    mutations::forget(vault, project, principal, request, authorize_commit)
                }
                "memory.pin" => pins::write(vault, project, principal, request, authorize_commit),
                "memory.pins" if principal == Principal::Local && params == &json!({}) => {
                    pins::list(vault, project, request)
                }
                "memory.history" if principal == Principal::Local => {
                    history::page(vault, project, request)
                }
                "memory.status" if principal == Principal::Local && params == &json!({}) => {
                    Ok(json!({
                        "fact_count":vault.fact_count(project)?,
                        "generation":project.generation,
                        "search_modes":["lexical"]
                    }))
                }
                "memory.history" | "memory.status" | "memory.pins"
                    if principal != Principal::Local =>
                {
                    Err(StoreError::Forbidden)
                }
                _ => Err(StoreError::Invalid),
            };
        }
        if method == "session.open" {
            return self.open_local_session(params, bound);
        }
        self.bootstrap(method, params)
    }

    fn open_local_session(
        &mut self,
        params: &Value,
        bound: &mut Option<Id>,
    ) -> Result<Value, StoreError> {
        let vault = self.vault.as_ref().ok_or(StoreError::Locked)?;
        if params["role"] != "local" {
            return Err(StoreError::Forbidden);
        }
        let root = params["root"].as_str().ok_or(StoreError::Invalid)?;
        let identify = params.get("include_project_id").is_some();
        if (identify && params["include_project_id"] != true)
            || params
                .as_object()
                .is_none_or(|p| p.len() != 2 + usize::from(identify))
        {
            return Err(StoreError::Invalid);
        }
        let project = vault.resolve(Path::new(root))?;
        let id = Id::new();
        let mut result = json!({"session":id.to_string(),"generation":project.generation});
        if identify {
            result["project_id"] = json!(project.id.to_string());
        }
        self.sessions.insert(
            id,
            Session {
                directory: PathBuf::from(root),
                project,
                principal: Principal::Local,
            },
        );
        *bound = Some(id);
        Ok(result)
    }

    fn bootstrap(&mut self, method: &str, params: &Value) -> Result<Value, StoreError> {
        match method {
            "memory.health" if params == &json!({}) => {
                Ok(json!({"v":1,"locked":self.vault.is_none()}))
            }
            "admin.init" if params == &json!({"accept_key_loss":true}) && self.vault.is_none() => {
                Vault::initialize(&self.dir, &LocalKeys, true)?;
                Ok(json!({"initialized":true,"locked":true}))
            }
            "admin.unlock" if params == &json!({}) && self.vault.is_none() => {
                let vault = Vault::unlock(&self.dir, &LocalKeys)?;
                let version = vault.schema_version();
                self.vault = Some(vault);
                Ok(json!({"locked":false, "schema_version":version}))
            }
            "admin.lock" if params == &json!({}) => {
                self.sessions.clear();
                let vault = self.vault.take().ok_or(StoreError::Locked)?;
                #[cfg(test)]
                (self.close_vault)(vault)?;
                #[cfg(not(test))]
                vault.lock()?;
                Ok(json!({"locked":true}))
            }
            "admin.register"
                if params.as_object().is_some_and(|p| {
                    p.len() == 2 + usize::from(p.contains_key("expected_root"))
                }) =>
            {
                let vault = self.vault.as_mut().ok_or(StoreError::Locked)?;
                let root = params["root"].as_str().ok_or(StoreError::Invalid)?;
                let confirmed = params["confirmed"].as_bool().ok_or(StoreError::Invalid)?;
                let expected = params
                    .get("expected_root")
                    .map(|v| v.as_str().ok_or(StoreError::Invalid))
                    .transpose()?;
                let project = vault.register_checked(Path::new(root), confirmed, expected)?;
                Ok(
                    json!({"project_id":project.id.to_string(), "generation":project.generation,
                         "canonical_root":project.canonical_root}),
                )
            }
            _ => Err(StoreError::Invalid),
        }
    }
}

#[cfg(test)]
mod scope_tests;
#[cfg(test)]
pub(crate) use scope_tests::observe_request;
