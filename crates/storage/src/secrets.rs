use std::collections::HashMap;
use std::sync::Mutex;

use uuid::Uuid;

use crate::db::StorageError;

const SERVICE_NAME: &str = "RecettePilot";

pub trait SecretStore {
    fn set_secret(&self, key: &str, value: &str) -> Result<(), StorageError>;
    fn get_secret(&self, key: &str) -> Result<Option<String>, StorageError>;
    fn delete_secret(&self, key: &str) -> Result<(), StorageError>;

    fn set_api_key(&self, provider: &str, api_key: &str) -> Result<(), StorageError> {
        let key = format!("llm_api_key:{provider}");
        self.set_secret(&key, api_key)
    }

    fn get_api_key(&self, provider: &str) -> Result<Option<String>, StorageError> {
        let key = format!("llm_api_key:{provider}");
        self.get_secret(&key)
    }

    fn delete_api_key(&self, provider: &str) -> Result<(), StorageError> {
        let key = format!("llm_api_key:{provider}");
        self.delete_secret(&key)
    }

    fn set_account_password(&self, account_id: Uuid, password: &str) -> Result<(), StorageError> {
        let key = format!("account_password:{account_id}");
        self.set_secret(&key, password)
    }

    fn get_account_password(&self, account_id: Uuid) -> Result<Option<String>, StorageError> {
        let key = format!("account_password:{account_id}");
        self.get_secret(&key)
    }

    fn delete_account_password(&self, account_id: Uuid) -> Result<(), StorageError> {
        let key = format!("account_password:{account_id}");
        self.delete_secret(&key)
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct KeyringSecretStore;

impl SecretStore for KeyringSecretStore {
    fn set_secret(&self, key: &str, value: &str) -> Result<(), StorageError> {
        let entry = keyring::Entry::new(SERVICE_NAME, key)
            .map_err(|e| StorageError::Keyring(e.to_string()))?;
        entry
            .set_password(value)
            .map_err(|e| StorageError::Keyring(e.to_string()))?;
        Ok(())
    }

    fn get_secret(&self, key: &str) -> Result<Option<String>, StorageError> {
        let entry = keyring::Entry::new(SERVICE_NAME, key)
            .map_err(|e| StorageError::Keyring(e.to_string()))?;
        match entry.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(StorageError::Keyring(err.to_string())),
        }
    }

    fn delete_secret(&self, key: &str) -> Result<(), StorageError> {
        let entry = keyring::Entry::new(SERVICE_NAME, key)
            .map_err(|e| StorageError::Keyring(e.to_string()))?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(StorageError::Keyring(err.to_string())),
        }
    }
}

#[derive(Debug, Default)]
pub struct MemorySecretStore {
    entries: Mutex<HashMap<String, String>>,
}

impl SecretStore for MemorySecretStore {
    fn set_secret(&self, key: &str, value: &str) -> Result<(), StorageError> {
        let mut map = self
            .entries
            .lock()
            .map_err(|e| StorageError::Keyring(e.to_string()))?;
        map.insert(key.to_string(), value.to_string());
        Ok(())
    }

    fn get_secret(&self, key: &str) -> Result<Option<String>, StorageError> {
        let map = self
            .entries
            .lock()
            .map_err(|e| StorageError::Keyring(e.to_string()))?;
        Ok(map.get(key).cloned())
    }

    fn delete_secret(&self, key: &str) -> Result<(), StorageError> {
        let mut map = self
            .entries
            .lock()
            .map_err(|e| StorageError::Keyring(e.to_string()))?;
        map.remove(key);
        Ok(())
    }
}
