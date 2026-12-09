//! Secure credential lookup via OS keychain (`keyring`) and env vars using `secrecy::SecretString`.

use secrecy::{ExposeSecret, SecretString};

use crate::types::ProviderError;

const KEYCHAIN_SERVICE: &str = "openide";

/// Resolves provider credentials without exposing secrets in logs or config files.
pub trait CredentialBackend: Send + Sync {
    /// Reads a secret for `provider_id` from the backing store.
    fn get_secret(&self, provider_id: &str) -> Result<Option<SecretString>, ProviderError>;

    /// Persists a secret for `provider_id` into the backing store.
    fn set_secret(&self, provider_id: &str, secret: &SecretString) -> Result<(), ProviderError>;

    /// Deletes any stored secret for `provider_id`.
    fn delete_secret(&self, provider_id: &str) -> Result<(), ProviderError>;
}

/// Production OS keychain credential store powered by `keyring`.
#[derive(Debug, Default, Clone, Copy)]
pub struct KeyringStore;

impl CredentialBackend for KeyringStore {
    fn get_secret(&self, provider_id: &str) -> Result<Option<SecretString>, ProviderError> {
        let entry = keyring::Entry::new(KEYCHAIN_SERVICE, provider_id)
            .map_err(|err| ProviderError::Credential(err.to_string()))?;
        match entry.get_password() {
            Ok(pw) if !pw.is_empty() => Ok(Some(SecretString::from(pw))),
            Ok(_) | Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(ProviderError::Credential(err.to_string())),
        }
    }

    fn set_secret(&self, provider_id: &str, secret: &SecretString) -> Result<(), ProviderError> {
        let entry = keyring::Entry::new(KEYCHAIN_SERVICE, provider_id)
            .map_err(|err| ProviderError::Credential(err.to_string()))?;
        entry
            .set_password(secret.expose_secret())
            .map_err(|err| ProviderError::Credential(err.to_string()))
    }

    fn delete_secret(&self, provider_id: &str) -> Result<(), ProviderError> {
        let entry = keyring::Entry::new(KEYCHAIN_SERVICE, provider_id)
            .map_err(|err| ProviderError::Credential(err.to_string()))?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(ProviderError::Credential(err.to_string())),
        }
    }
}

/// Resolves an API key from `backend` (OS keychain) first, falling back to `env_var`.
pub fn resolve_api_key(
    backend: &dyn CredentialBackend,
    provider_id: &str,
    env_var: Option<&str>,
) -> Result<Option<SecretString>, ProviderError> {
    if let Some(secret) = backend.get_secret(provider_id)? {
        return Ok(Some(secret));
    }
    if let Some(var_name) = env_var
        && let Ok(val) = std::env::var(var_name)
    {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            return Ok(Some(SecretString::from(trimmed.to_string())));
        }
    }
    Ok(None)
}

/// Scrubs any occurrence of `secret` from error messages or log strings.
#[must_use]
pub fn redact_secret(text: &str, secret: Option<&SecretString>) -> String {
    let Some(secret) = secret else {
        return text.to_string();
    };
    let raw = secret.expose_secret();
    if raw.is_empty() {
        return text.to_string();
    }
    text.replace(raw, "[REDACTED]")
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use secrecy::{ExposeSecret, SecretString};

    use super::{CredentialBackend, ProviderError, redact_secret, resolve_api_key};

    #[derive(Default)]
    struct MockStore {
        entries: Mutex<HashMap<String, String>>,
    }

    impl CredentialBackend for MockStore {
        fn get_secret(&self, provider_id: &str) -> Result<Option<SecretString>, ProviderError> {
            let guard = self.entries.lock().unwrap();
            Ok(guard.get(provider_id).cloned().map(SecretString::from))
        }

        fn set_secret(
            &self,
            provider_id: &str,
            secret: &SecretString,
        ) -> Result<(), ProviderError> {
            let mut guard = self.entries.lock().unwrap();
            guard.insert(provider_id.to_string(), secret.expose_secret().to_string());
            Ok(())
        }

        fn delete_secret(&self, provider_id: &str) -> Result<(), ProviderError> {
            let mut guard = self.entries.lock().unwrap();
            guard.remove(provider_id);
            Ok(())
        }
    }

    #[test]
    fn stores_resolves_and_redacts_secrets_without_leaking() {
        let store = MockStore::default();
        let secret = SecretString::from("test-key-12345".to_string());
        store.set_secret("openai", &secret).unwrap();

        let resolved = resolve_api_key(&store, "openai", None).unwrap().unwrap();
        assert_eq!(resolved.expose_secret(), "test-key-12345");

        let scrubbed = redact_secret("auth failed for test-key-12345 on endpoint", Some(&secret));
        assert!(!scrubbed.contains("test-key-12345"));
        assert!(scrubbed.contains("[REDACTED]"));

        store.delete_secret("openai").unwrap();
        assert!(resolve_api_key(&store, "openai", None).unwrap().is_none());
    }
}
