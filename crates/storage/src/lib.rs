pub mod db;
pub mod secrets;

pub use db::{Storage, StorageError};
pub use secrets::{KeyringSecretStore, MemorySecretStore, SecretStore};

#[cfg(test)]
mod tests {
    use recette_core::{NewAccount, NewProject};
    use uuid::Uuid;

    use super::*;

    #[test]
    fn migrations_are_idempotent() {
        let storage = Storage::open_in_memory().expect("open in-memory db");
        assert_eq!(
            storage.applied_migrations().expect("migrations"),
            vec!["0001_initial".to_string()]
        );

        // Running migrations again should succeed cleanly with no duplicates.
        storage.run_migrations().expect("rerun migrations");
        assert_eq!(
            storage.applied_migrations().expect("migrations"),
            vec!["0001_initial".to_string()]
        );
    }

    #[test]
    fn project_and_account_crud_with_cascade_delete() {
        let storage = Storage::open_in_memory().expect("open in-memory db");

        let project = storage
            .create_project(&NewProject {
                name: "Bluestocks".to_string(),
                base_url: "https://dev.bluestocks.xyz".to_string(),
                run_prefix: "RECETTE-".to_string(),
                active_environment: "staging".to_string(),
            })
            .expect("create project");

        let projects = storage.list_projects().expect("list projects");
        assert_eq!(projects.len(), 1);
        assert_eq!(projects[0].name, "Bluestocks");

        let account = storage
            .create_account(&NewAccount {
                project_id: project.id,
                role_label: "Gérant".to_string(),
                username_or_email: "gerant@magasin.mg".to_string(),
                login_mode: "test_account_button".to_string(),
                secret_key_ref: Some("account_password:gerant".to_string()),
            })
            .expect("create account");

        let accounts = storage
            .list_accounts_for_project(project.id)
            .expect("list accounts");
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].id, account.id);

        assert_eq!(storage.count_suites_for_project(project.id).unwrap(), 0);
        assert_eq!(storage.count_runs_for_project(project.id).unwrap(), 0);
        assert_eq!(storage.count_anomalies_for_project(project.id).unwrap(), 0);

        let deleted = storage.delete_project(project.id).expect("delete project");
        assert_eq!(deleted, 1);
        assert!(storage.list_projects().unwrap().is_empty());
        assert!(storage.list_accounts_for_project(project.id).unwrap().is_empty());
    }

    #[test]
    fn memory_secret_store_roundtrip() {
        let store = MemorySecretStore::default();
        assert_eq!(store.get_api_key("gemini").unwrap(), None);

        store.set_api_key("gemini", "test-secret-key").unwrap();
        assert_eq!(
            store.get_api_key("gemini").unwrap(),
            Some("test-secret-key".to_string())
        );

        store.delete_api_key("gemini").unwrap();
        assert_eq!(store.get_api_key("gemini").unwrap(), None);

        let account_id = Uuid::new_v4();
        store.set_account_password(account_id, "hunter2").unwrap();
        assert_eq!(
            store.get_account_password(account_id).unwrap(),
            Some("hunter2".to_string())
        );
        store.delete_account_password(account_id).unwrap();
        assert_eq!(store.get_account_password(account_id).unwrap(), None);
    }

    #[test]
    fn test_suites_upsert_list_and_delete() {
        let storage = Storage::open_in_memory().expect("open in-memory db");
        let project = storage
            .create_project(&NewProject {
                name: "Bluestocks".to_string(),
                base_url: "https://dev.bluestocks.xyz".to_string(),
                run_prefix: "RECETTE-".to_string(),
                active_environment: "staging".to_string(),
            })
            .expect("create project");

        let created = storage
            .upsert_test_suite(project.id, None, "Smoke Suite", "en", "suite:\n  name: Smoke")
            .expect("insert suite");
        assert_eq!(created.name, "Smoke Suite");

        let updated = storage
            .upsert_test_suite(
                project.id,
                Some(created.id),
                "Smoke Suite v2",
                "fr",
                "suite:\n  name: Smoke v2",
            )
            .expect("update suite");
        assert_eq!(updated.id, created.id);
        assert_eq!(updated.created_at, created.created_at);
        assert_eq!(updated.name, "Smoke Suite v2");

        let second = storage
            .upsert_test_suite(project.id, None, "Checkout Suite", "en", "suite:\n  name: Checkout")
            .expect("insert second suite");

        let listed = storage
            .list_test_suites_for_project(project.id)
            .expect("list suites");
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].id, second.id);
        assert_eq!(listed[1].id, created.id);
        assert_eq!(storage.count_suites_for_project(project.id).unwrap(), 2);

        let deleted = storage.delete_test_suite(created.id).expect("delete suite");
        assert_eq!(deleted, 1);
        assert_eq!(storage.list_test_suites_for_project(project.id).unwrap().len(), 1);
    }
}
