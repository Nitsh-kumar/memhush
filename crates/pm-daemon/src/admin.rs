use pm_store::{DatabaseKey, KeyProvider, StoreError, Vault};
use serde_json::{Value, json};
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

pub struct State {
    dir: PathBuf,
    vault: Option<Vault>,
}

impl State {
    pub fn new(dir: &Path) -> Self {
        Self {
            dir: dir.to_owned(),
            vault: None,
        }
    }

    pub fn dispatch(&mut self, method: &str, params: &Value) -> Result<Value, StoreError> {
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
                self.vault.take().ok_or(StoreError::Locked)?.lock()?;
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
