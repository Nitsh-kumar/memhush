use crate::StoreError;
use zeroize::Zeroizing;

pub type DatabaseKey = Zeroizing<[u8; 32]>;

/// Create once during initialization. Unlock never generates or replaces a key.
pub trait KeyProvider {
    /// # Errors
    /// Fails if the key already exists or cannot be stored securely.
    fn create(&self) -> Result<DatabaseKey, StoreError>;
    /// # Errors
    /// Returns Locked for unavailable, missing or malformed keys.
    fn load(&self) -> Result<DatabaseKey, StoreError>;
}

#[cfg(target_os = "macos")]
mod mac {
    use super::{DatabaseKey, KeyProvider, StoreError, Zeroizing};
    use security_framework::os::macos::keychain::SecKeychain;

    const SERVICE: &str = "memhush.database.v1";

    pub struct MacKeychain {
        chain: SecKeychain,
        account: String,
    }

    impl MacKeychain {
        #[must_use]
        pub fn new(chain: SecKeychain, account: &str) -> Self {
            Self {
                chain,
                account: account.to_owned(),
            }
        }
    }

    impl KeyProvider for MacKeychain {
        fn create(&self) -> Result<DatabaseKey, StoreError> {
            let mut key = Zeroizing::new([0u8; 32]);
            getrandom::fill(key.as_mut()).map_err(|_| StoreError::Locked)?;
            self.chain
                .add_generic_password(SERVICE, &self.account, key.as_ref())
                .map_err(|_| StoreError::Locked)?;
            Ok(key)
        }

        fn load(&self) -> Result<DatabaseKey, StoreError> {
            let (secret, _) = self
                .chain
                .find_generic_password(SERVICE, &self.account)
                .map_err(|_| StoreError::Locked)?;
            let mut key = Zeroizing::new([0u8; 32]);
            if secret.len() != key.len() {
                return Err(StoreError::Locked);
            }
            key.copy_from_slice(secret.as_ref());
            Ok(key)
        }
    }
}

#[cfg(target_os = "macos")]
pub use mac::MacKeychain;
