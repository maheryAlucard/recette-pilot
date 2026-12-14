use std::collections::BTreeMap;

use recette_browser::BrowserDriver;
use recette_core::AccountSpec;

use crate::OrchestratorError;

/// Manages clean role switching across multi-role RBAC scenarios.
#[derive(Debug, Clone, Default)]
pub struct RoleSessionManager {
    pub accounts: BTreeMap<String, AccountSpec>,
    pub active_role: Option<String>,
}

impl RoleSessionManager {
    pub fn new(accounts: BTreeMap<String, AccountSpec>) -> Self {
        Self {
            accounts,
            active_role: None,
        }
    }

    pub fn active_role(&self) -> Option<&str> {
        self.active_role.as_deref()
    }

    /// Switches the active browser session to `role_key`.
    /// Returns `Ok(false)` if already authenticated as `role_key`, or `Ok(true)` if a switch occurred.
    pub fn switch_role(
        &mut self,
        role_key: &str,
        base_url: &str,
        driver: &mut dyn BrowserDriver,
    ) -> Result<bool, OrchestratorError> {
        if self.active_role.as_deref() == Some(role_key) {
            return Ok(false);
        }

        let account = self
            .accounts
            .get(role_key)
            .ok_or_else(|| OrchestratorError::UnknownRole(role_key.to_string()))?
            .clone();

        let base = base_url.trim_end_matches('/');
        if self.active_role.is_some() {
            driver.navigate(&format!("{base}/logout"))?;
        }

        driver.navigate(&format!("{base}/login"))?;
        if account.login_mode == "test_account_button" {
            driver.click(&account.role)?;
        } else {
            driver.fill("email", &account.email)?;
            driver.press("Enter")?;
        }

        self.active_role = Some(role_key.to_string());
        Ok(true)
    }

    pub fn clear_session(&mut self) {
        self.active_role = None;
    }
}
