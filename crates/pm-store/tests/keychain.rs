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
    let key = provider.create().unwrap();
    assert!(provider.create().is_err());
    drop(provider);
    let reopened = MacKeychain::new(SecKeychain::open(&path).unwrap(), &account);
    assert!(reopened.load().unwrap().eq(&key), "key changed");
}
