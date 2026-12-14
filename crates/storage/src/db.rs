use std::path::Path;

use chrono::{DateTime, Utc};
use recette_core::{Account, NewAccount, NewProject, Project};
use rusqlite::{Connection, params};
use thiserror::Error;
use uuid::Uuid;

const MIGRATIONS: &[(&str, &str)] = &[("0001_initial", include_str!("../migrations/0001_initial.sql"))];

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("Invalid UUID in database: {0}")]
    InvalidUuid(#[from] uuid::Error),
    #[error("Invalid timestamp in database: {0}")]
    InvalidTimestamp(#[from] chrono::ParseError),
    #[error("Keyring error: {0}")]
    Keyring(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

pub struct Storage {
    conn: Connection,
}

impl Storage {
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self, StorageError> {
        if let Some(parent) = path.as_ref().parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        let storage = Self { conn };
        storage.init()?;
        Ok(storage)
    }

    pub fn open_in_memory() -> Result<Self, StorageError> {
        let conn = Connection::open_in_memory()?;
        let storage = Self { conn };
        storage.init()?;
        Ok(storage)
    }

    fn init(&self) -> Result<(), StorageError> {
        self.conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             PRAGMA journal_mode = WAL;
             CREATE TABLE IF NOT EXISTS schema_migrations (
                 version TEXT PRIMARY KEY NOT NULL,
                 applied_at TEXT NOT NULL
             );",
        )?;
        self.run_migrations()?;
        Ok(())
    }

    pub fn run_migrations(&self) -> Result<(), StorageError> {
        for (version, sql) in MIGRATIONS {
            let already_applied: bool = self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE version = ?1)",
                params![version],
                |row| row.get(0),
            )?;
            if !already_applied {
                self.conn.execute_batch(sql)?;
                let now = Utc::now().to_rfc3339();
                self.conn.execute(
                    "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
                    params![version, now],
                )?;
            }
        }
        Ok(())
    }

    pub fn applied_migrations(&self) -> Result<Vec<String>, StorageError> {
        let mut stmt = self
            .conn
            .prepare("SELECT version FROM schema_migrations ORDER BY version ASC")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut versions = Vec::new();
        for row in rows {
            versions.push(row?);
        }
        Ok(versions)
    }

    pub fn create_project(&self, input: &NewProject) -> Result<Project, StorageError> {
        let now = Utc::now();
        let project = Project {
            id: Uuid::new_v4(),
            name: input.name.trim().to_string(),
            base_url: input.base_url.trim().to_string(),
            run_prefix: if input.run_prefix.trim().is_empty() {
                "RECETTE-".to_string()
            } else {
                input.run_prefix.trim().to_string()
            },
            active_environment: if input.active_environment.trim().is_empty() {
                "staging".to_string()
            } else {
                input.active_environment.trim().to_string()
            },
            created_at: now,
            updated_at: now,
        };

        self.conn.execute(
            "INSERT INTO projects (id, name, base_url, run_prefix, active_environment, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                project.id.to_string(),
                project.name,
                project.base_url,
                project.run_prefix,
                project.active_environment,
                project.created_at.to_rfc3339(),
                project.updated_at.to_rfc3339(),
            ],
        )?;

        Ok(project)
    }

    pub fn list_projects(&self) -> Result<Vec<Project>, StorageError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, base_url, run_prefix, active_environment, created_at, updated_at
             FROM projects
             ORDER BY created_at DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
            ))
        })?;

        let mut projects = Vec::new();
        for row in rows {
            let (id, name, base_url, run_prefix, active_environment, created_at, updated_at) = row?;
            projects.push(Project {
                id: Uuid::parse_str(&id)?,
                name,
                base_url,
                run_prefix,
                active_environment,
                created_at: DateTime::parse_from_rfc3339(&created_at)?.with_timezone(&Utc),
                updated_at: DateTime::parse_from_rfc3339(&updated_at)?.with_timezone(&Utc),
            });
        }
        Ok(projects)
    }

    pub fn delete_project(&self, project_id: Uuid) -> Result<usize, StorageError> {
        let affected = self.conn.execute(
            "DELETE FROM projects WHERE id = ?1",
            params![project_id.to_string()],
        )?;
        Ok(affected)
    }

    pub fn create_account(&self, input: &NewAccount) -> Result<Account, StorageError> {
        let now = Utc::now();
        let account = Account {
            id: Uuid::new_v4(),
            project_id: input.project_id,
            role_label: input.role_label.trim().to_string(),
            username_or_email: input.username_or_email.trim().to_string(),
            login_mode: input.login_mode.trim().to_string(),
            secret_key_ref: input.secret_key_ref.clone(),
            created_at: now,
        };

        self.conn.execute(
            "INSERT INTO accounts (id, project_id, role_label, username_or_email, login_mode, secret_key_ref, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                account.id.to_string(),
                account.project_id.to_string(),
                account.role_label,
                account.username_or_email,
                account.login_mode,
                account.secret_key_ref,
                account.created_at.to_rfc3339(),
            ],
        )?;

        Ok(account)
    }

    pub fn list_accounts_for_project(&self, project_id: Uuid) -> Result<Vec<Account>, StorageError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, project_id, role_label, username_or_email, login_mode, secret_key_ref, created_at
             FROM accounts
             WHERE project_id = ?1
             ORDER BY created_at ASC",
        )?;
        let rows = stmt.query_map(params![project_id.to_string()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, String>(6)?,
            ))
        })?;

        let mut accounts = Vec::new();
        for row in rows {
            let (id, pid, role_label, username_or_email, login_mode, secret_key_ref, created_at) =
                row?;
            accounts.push(Account {
                id: Uuid::parse_str(&id)?,
                project_id: Uuid::parse_str(&pid)?,
                role_label,
                username_or_email,
                login_mode,
                secret_key_ref,
                created_at: DateTime::parse_from_rfc3339(&created_at)?.with_timezone(&Utc),
            });
        }
        Ok(accounts)
    }

    pub fn count_suites_for_project(&self, project_id: Uuid) -> Result<i64, StorageError> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM test_suites WHERE project_id = ?1",
            params![project_id.to_string()],
            |row| row.get(0),
        )?;
        Ok(count)
    }

    pub fn count_runs_for_project(&self, project_id: Uuid) -> Result<i64, StorageError> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM runs WHERE project_id = ?1",
            params![project_id.to_string()],
            |row| row.get(0),
        )?;
        Ok(count)
    }

    pub fn count_anomalies_for_project(&self, project_id: Uuid) -> Result<i64, StorageError> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*)
             FROM anomalies a
             INNER JOIN runs r ON r.id = a.run_id
             WHERE r.project_id = ?1",
            params![project_id.to_string()],
            |row| row.get(0),
        )?;
        Ok(count)
    }
}
