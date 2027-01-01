#![cfg(target_os = "macos")]
//! SEC-01. Never use the account's default Keychain.
use pm_store::{KeyProvider, MacKeychain, StoreError};
use security_framework::os::macos::keychain::{CreateOptions, SecKeychain};
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

struct Disposable(tempfile::TempDir);

impl Drop for Disposable {
    fn drop(&mut self) {
        let cleanup = Command::new("/usr/bin/security")
            .arg("delete-keychain")
            .arg(self.0.path().join("fixture.keychain"))
            .output();
        assert!(
            cleanup.is_ok_and(|result| result.status.success()) || std::thread::panicking(),
            "disposable Keychain cleanup failed"
        );
    }
}

#[test]
fn isolated_keychain_reopens_without_replacing_the_key() {
    let dir = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let path = dir.path().join("fixture.keychain");
    let password = zeroize::Zeroizing::new(pm_core::Id::new().to_string());
    let chain = CreateOptions::new()
        .password(&password)
        .prompt_user(false)
        .create(&path)
        .expect("could not create isolated Keychain");
    let _cleanup = Disposable(dir);
    let account = pm_core::Id::new().to_string();
    let provider = MacKeychain::new(chain, &account);
    assert!(matches!(provider.load(), Err(StoreError::Locked)));
    let mut key = pm_store::DatabaseKey::default();
    getrandom::fill(key.as_mut()).unwrap();
    provider.store_new(&key).unwrap();
    assert!(
        provider
            .store_new(&pm_store::DatabaseKey::default())
            .is_err()
    );
    drop(provider);
    let reopened = MacKeychain::new(SecKeychain::open(&path).unwrap(), &account);
    assert!(reopened.load().unwrap().eq(&key), "key changed");
}

#[test]
fn losing_the_only_key_blocks_unlock_and_reinitialization() {
    let dir = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let path = dir.path().canonicalize().unwrap();
    let fixture = path.join("fixture.keychain");
    let password = zeroize::Zeroizing::new(pm_core::Id::new().to_string());
    let chain = CreateOptions::new()
        .password(&password)
        .prompt_user(false)
        .create(&fixture)
        .expect("could not create disposable Keychain");
    let _cleanup = Disposable(dir);
    let account = pm_core::Id::new().to_string();
    let keys = MacKeychain::new(chain, &account);
    pm_store::Vault::initialize(&path, &keys, true).unwrap();
    let root = tempfile::tempdir().unwrap();
    let mut vault = pm_store::Vault::unlock(&path, &keys).unwrap();
    let project = vault.register(root.path(), true).unwrap();
    let ticket = vault.begin_local_save(&project).unwrap();
    let text = "synthetic key loss fixture";
    let saved = vault.save_local(&project, &ticket, text).unwrap();
    vault.lock().unwrap();
    drop(keys);
    let reopened = SecKeychain::open(&fixture).unwrap();
    let keys = MacKeychain::new(reopened.clone(), &account);
    let vault = pm_store::Vault::unlock(&path, &keys).unwrap();
    let stored = vault
        .next_revision(&project, saved.fact_id, 0)
        .unwrap()
        .unwrap();
    assert!(stored.text.eq(text));
    assert_eq!(stored.id, saved.revision_id);
    vault.lock().unwrap();
    let database = path.join("memory.db");
    let original = std::fs::read(&database).unwrap();
    assert!(
        !original
            .windows(text.len())
            .any(|bytes| bytes == text.as_bytes())
    );
    let (_, item) = reopened
        .find_generic_password("memhush.database.v1", &account)
        .unwrap();
    item.delete();
    assert!(matches!(keys.load(), Err(StoreError::Locked)));
    assert!(matches!(
        pm_store::Vault::unlock(&path, &keys),
        Err(StoreError::Locked)
    ));
    assert!(pm_store::Vault::initialize(&path, &keys, true).is_err());
    assert!(matches!(keys.load(), Err(StoreError::Locked)));
    assert!(
        std::fs::read(&database).unwrap() == original,
        "key loss changed the database"
    );
}
