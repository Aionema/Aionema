//! Local operator credentials and model configuration, outside the subject archive.

pub(crate) mod library;
mod models;
pub(crate) use models::{ModelTuning, Parameters};

use crate::HostError;
use aionema_life::Scope;
use aionema_runtime::provider::{ApiModel, Profiles};
use aionema_runtime::store::{branches::BranchIdentity, editor::EditorIdentity};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub struct Settings {
    conn: Connection,
}
#[derive(Clone, Debug, Serialize)]
pub struct Operator {
    pub name: String,
    pub owner: bool,
}

fn secret() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}
fn digest(s: &str) -> Vec<u8> {
    Sha256::digest(s.as_bytes()).to_vec()
}
pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

pub fn private_dir(path: &Path) -> Result<(), HostError> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)?;
    Ok(())
}

impl Settings {
    pub fn path(data: &Path) -> PathBuf {
        data.join("console.db")
    }
    pub fn open(path: &Path) -> Result<Self, HostError> {
        let conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute_batch("PRAGMA foreign_keys=ON;
          CREATE TABLE IF NOT EXISTS operators (name TEXT PRIMARY KEY, digest BLOB NOT NULL UNIQUE, owner INTEGER NOT NULL);
          CREATE TABLE IF NOT EXISTS sessions (digest BLOB PRIMARY KEY, name TEXT NOT NULL REFERENCES operators(name) ON DELETE CASCADE, expires INTEGER NOT NULL);
          CREATE TABLE IF NOT EXISTS profiles (name TEXT PRIMARY KEY, config TEXT NOT NULL, secret TEXT);
          CREATE TABLE IF NOT EXISTS model_providers(
            id TEXT PRIMARY KEY,generation TEXT NOT NULL,name TEXT NOT NULL UNIQUE,
            provider TEXT NOT NULL,base_url TEXT NOT NULL,defaults TEXT NOT NULL,secret TEXT);
          CREATE TABLE IF NOT EXISTS provider_models(
            name TEXT PRIMARY KEY REFERENCES profiles(name) ON DELETE CASCADE,
            provider_id TEXT NOT NULL REFERENCES model_providers(id) ON DELETE RESTRICT);
          CREATE INDEX IF NOT EXISTS models_by_provider ON provider_models(provider_id);
          CREATE TABLE IF NOT EXISTS model_tasks(life TEXT NOT NULL,task TEXT NOT NULL,version INTEGER NOT NULL,record TEXT NOT NULL,PRIMARY KEY(life,task));
          CREATE TABLE IF NOT EXISTS model_tuning(life TEXT PRIMARY KEY NOT NULL,version INTEGER NOT NULL,record TEXT NOT NULL);
          CREATE TABLE IF NOT EXISTS ranker4m_install(life TEXT PRIMARY KEY NOT NULL,digest TEXT NOT NULL);
          CREATE TABLE IF NOT EXISTS local_compute(life TEXT PRIMARY KEY NOT NULL,record TEXT NOT NULL);
          CREATE TABLE IF NOT EXISTS visual_grants(life TEXT PRIMARY KEY NOT NULL,record TEXT NOT NULL);
          CREATE TABLE IF NOT EXISTS platform_connections(life TEXT NOT NULL,kind TEXT NOT NULL,record TEXT NOT NULL,PRIMARY KEY(life,kind));
          CREATE TABLE IF NOT EXISTS telegram_cursors(life TEXT NOT NULL,account TEXT NOT NULL,origin TEXT NOT NULL,next_id INTEGER NOT NULL,at INTEGER NOT NULL,PRIMARY KEY(life,account,origin));
          CREATE TABLE IF NOT EXISTS plugin_catalog(singleton INTEGER PRIMARY KEY CHECK(singleton=1), refreshed INTEGER NOT NULL, snapshot TEXT NOT NULL);
          CREATE TABLE IF NOT EXISTS native_catalog(singleton INTEGER PRIMARY KEY CHECK(singleton=1), revision TEXT NOT NULL, refreshed INTEGER NOT NULL, snapshot TEXT NOT NULL);
          CREATE TABLE IF NOT EXISTS plugin_packages(id TEXT PRIMARY KEY, package TEXT NOT NULL);
          CREATE TABLE IF NOT EXISTS plugin_previews(life TEXT NOT NULL,plugin TEXT NOT NULL,
           identity TEXT NOT NULL,commit_sha TEXT NOT NULL,PRIMARY KEY(life,plugin));
          CREATE TABLE IF NOT EXISTS plugin_installs(life TEXT NOT NULL,plugin TEXT NOT NULL,record TEXT NOT NULL,PRIMARY KEY(life,plugin));
          CREATE TABLE IF NOT EXISTS plugin_retained(life TEXT NOT NULL,token TEXT NOT NULL,record TEXT NOT NULL,PRIMARY KEY(life,token));
          CREATE TABLE IF NOT EXISTS plugin_diagnostics(
           seq INTEGER PRIMARY KEY,life TEXT NOT NULL,listing TEXT NOT NULL,grant_id TEXT NOT NULL,record TEXT NOT NULL);
          CREATE INDEX IF NOT EXISTS plugin_diagnostics_by_listing ON plugin_diagnostics(life,listing,seq);
          CREATE INDEX IF NOT EXISTS plugin_diagnostics_by_life ON plugin_diagnostics(life,seq);
          CREATE TABLE IF NOT EXISTS plugin_storage_cleanup(life TEXT NOT NULL,plugin TEXT NOT NULL,storage_id TEXT NOT NULL,PRIMARY KEY(life,plugin,storage_id));
        ")?;
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version > 2 {
            return Err(HostError::Bad(
                "unsupported operator settings database version",
            ));
        }
        if version < 2 {
            let tx = rusqlite::Transaction::new_unchecked(
                &conn,
                rusqlite::TransactionBehavior::Immediate,
            )?;
            if version == 0 {
                tx.execute_batch("CREATE TABLE IF NOT EXISTS profile_versions(name TEXT PRIMARY KEY REFERENCES profiles(name) ON DELETE CASCADE,generation TEXT NOT NULL);
                INSERT OR IGNORE INTO profile_versions SELECT name,lower(hex(randomblob(16))) FROM profiles;
                ")?;
            }
            // A stable local account generation is independent of its display name and
            // credentials. Recreating an administrator never transfers authorship.
            tx.execute_batch("CREATE TABLE IF NOT EXISTS operator_generations(
                    name TEXT PRIMARY KEY REFERENCES operators(name) ON DELETE CASCADE,
                    principal TEXT NOT NULL UNIQUE);
                INSERT OR IGNORE INTO operator_generations SELECT name,lower(hex(randomblob(32))) FROM operators;
                CREATE TRIGGER IF NOT EXISTS register_operator_generation AFTER INSERT ON operators
                    BEGIN
                        INSERT INTO operator_generations VALUES (NEW.name,lower(hex(randomblob(32))));
                    END;
                PRAGMA user_version=2;")?;
            tx.commit()?;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        }
        Ok(Self { conn })
    }

    /// Issue the initial deployment credential once. The service stores only its digest.
    pub fn bootstrap(&mut self, provided: Option<&str>) -> Result<Option<String>, HostError> {
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if tx.query_row("SELECT EXISTS(SELECT 1 FROM operators)", [], |r| {
            r.get::<_, bool>(0)
        })? {
            return Ok(None);
        }
        let token = provided.map(str::to_owned).unwrap_or_else(secret);
        if token.len() < 24 {
            return Err(HostError::Bad(
                "administrator tokens need at least 24 characters",
            ));
        }
        tx.execute(
            "INSERT INTO operators VALUES ('deployer',?1,1)",
            [digest(&token)],
        )?;
        tx.commit()?;
        Ok(if provided.is_none() {
            Some(token)
        } else {
            None
        })
    }
    pub fn add_admin(&self, name: &str) -> Result<String, HostError> {
        if name.trim().is_empty() || name.len() > 96 {
            return Err(HostError::Bad("invalid administrator name"));
        }
        let token = secret();
        self.conn.execute(
            "INSERT INTO operators VALUES(?1,?2,0)",
            params![name, digest(&token)],
        )?;
        Ok(token)
    }
    pub fn revoke_admin(
        &mut self,
        name: &str,
        ledger: &mut aionema_runtime::store::Ledger,
    ) -> Result<bool, HostError> {
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM operators WHERE name=?1 AND owner=0)",
            [name],
            |r| r.get::<_, bool>(0),
        )? {
            return Ok(false);
        }
        if !ledger.snapshot()?.is_shadow() {
            let mut query = tx.prepare("SELECT lower(hex(digest)) FROM sessions WHERE name=?1")?;
            let logins = query
                .query_map([name], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            drop(query);
            for login in logins {
                ledger.disable_editor(
                    &aionema_runtime::store::editor::EditorIdentity {
                        operator: name.into(),
                        login,
                        expected_branch: None,
                    },
                    None,
                )?;
            }
            ledger.revoke_research_operator(name)?;
        }
        tx.execute("DELETE FROM operators WHERE name=?1", [name])?;
        tx.commit()?;
        Ok(true)
    }
    pub fn login(&mut self, token: &str) -> Result<(String, Operator), HostError> {
        // The adapter may be restoring its cursor on a second connection.
        // Wait for the writer before reading, so session creation never has
        // to upgrade a read lock held against that same writer.
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let op = tx
            .query_row(
                "SELECT name,owner FROM operators WHERE digest=?1",
                [digest(token)],
                |r| {
                    Ok(Operator {
                        name: r.get(0)?,
                        owner: r.get(1)?,
                    })
                },
            )
            .optional()?
            .ok_or(HostError::Unauthorized)?;
        let session = secret();
        tx.execute("DELETE FROM sessions WHERE expires<=?1", [now()])?;
        tx.execute(
            "INSERT INTO sessions VALUES(?1,?2,?3)",
            params![digest(&session), op.name, now() + 43_200_000],
        )?;
        tx.commit()?;
        Ok((session, op))
    }
    pub(crate) fn with_operator<T>(
        &mut self,
        who: &EditorIdentity,
        operation: impl FnOnce() -> Result<T, HostError>,
    ) -> Result<T, HostError> {
        self.with_login(who, |_| operation())
    }

    /// Keep a grant change ordered with invocation and account revocation.
    pub(crate) fn with_plugin_host<T>(
        &mut self,
        operation: impl FnOnce(&Connection) -> Result<T, HostError>,
    ) -> Result<T, HostError> {
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let result = operation(&tx)?;
        tx.commit()?;
        Ok(result)
    }

    pub(crate) fn with_branch_operator<T>(
        &mut self,
        who: &EditorIdentity,
        operation: impl FnOnce(&BranchIdentity) -> Result<T, HostError>,
    ) -> Result<T, HostError> {
        self.with_login(who, |tx| {
            let principal = tx.query_row(
                "SELECT principal FROM operator_generations WHERE name=?1",
                [&who.operator],
                |row| row.get(0),
            )?;
            operation(&BranchIdentity {
                editor: who.clone(),
                principal,
            })
        })
    }

    pub(crate) fn with_login<T>(
        &mut self,
        who: &EditorIdentity,
        operation: impl FnOnce(&Connection) -> Result<T, HostError>,
    ) -> Result<T, HostError> {
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        Self::login_expiry(&tx, who)?;
        let result = operation(&tx)?;
        tx.commit()?;
        Ok(result)
    }
    pub fn session(&self, token: &str) -> Result<Operator, HostError> {
        self.conn.query_row("SELECT o.name,o.owner FROM sessions s JOIN operators o ON s.name=o.name WHERE s.digest=?1 AND s.expires>?2",
            params![digest(token),now()],|r|Ok(Operator{name:r.get(0)?,owner:r.get(1)?})).optional()?.ok_or(HostError::Unauthorized)
    }
    pub fn logout(&self, token: &str) -> Result<(), HostError> {
        self.conn
            .execute("DELETE FROM sessions WHERE digest=?1", [digest(token)])?;
        Ok(())
    }
    pub fn save_profile(
        &self,
        name: &str,
        config: Value,
        key: Option<String>,
    ) -> Result<(), HostError> {
        self.save_profile_as(name, config, key, None)
    }
    pub(crate) fn save_profile_as(
        &self,
        name: &str,
        mut config: Value,
        key: Option<String>,
        who: Option<&aionema_runtime::store::editor::EditorIdentity>,
    ) -> Result<(), HostError> {
        if name.trim().is_empty() || name.len() > 80 {
            return Err(HostError::Bad("invalid profile name"));
        }
        let fields = config
            .as_object_mut()
            .ok_or(HostError::Bad("expected model profile"))?;
        if fields.contains_key("api_key_env") {
            return Err(HostError::Bad(
                "environment variable access is managed by the deployer",
            ));
        }
        let has_key = key.as_ref().is_some_and(|s| !s.is_empty());
        if has_key {
            fields.insert("api_key_env".into(), json!("AIONEMA_PROFILE_SECRET"));
        }
        let profiles: Profiles = serde_json::from_value(json!({"providers":{name:&config}}))
            .map_err(|_| HostError::Bad("invalid model profile"))?;
        Parameters::import(&config)?.validate()?;
        // Validation builds the transport. It makes no network request and never
        // reuses another profile's secret when its endpoint or model is changed.
        profiles
            .connect_with(name, vec![], |_| key.clone())
            .map_err(|_| HostError::Bad("check the model, API base and credential"))?;
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        if let Some(who) = who {
            let path = self
                .conn
                .path()
                .and_then(|path| Path::new(path).parent())
                .map(crate::life_path)
                .ok_or(HostError::Forbidden)?;
            aionema_runtime::store::Ledger::open_read_only(path)?
                .check_life_operator(who, &crate::WallClock)?;
            Self::login_expiry(&tx, who)?;
        }
        // The standalone editor may never rewrite a model that borrows a
        // provider credential, even if the caller knows its profile name.
        if tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM provider_models WHERE name=?1)",
            [name],
            |r| r.get::<_, bool>(0),
        )? {
            return Err(HostError::Bad("请在模型库中编辑供应商管理的模型。"));
        }
        tx.execute("INSERT INTO profiles VALUES (?1,?2,?3) ON CONFLICT(name) DO UPDATE SET config=excluded.config,secret=excluded.secret",
            params![name,serde_json::to_string(&config)?,key.filter(|k|!k.is_empty())])?;
        tx.execute("INSERT INTO profile_versions VALUES(?1,?2) ON CONFLICT(name) DO UPDATE SET generation=excluded.generation",
            params![name,Uuid::new_v4().simple().to_string()])?;
        tx.commit()?;
        if let Some(dir) = self.conn.path().and_then(|p| Path::new(p).parent()) {
            let path = crate::life_path(dir);
            if path.exists() {
                self.with_registry(
                    &mut aionema_runtime::store::Ledger::open(path)?,
                    None,
                    |_, _, _| Ok(()),
                )?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod login_tests {
    use super::*;
    use std::{cell::OnceCell, sync::mpsc, time::Duration};

    #[test]
    fn login_waits_for_a_resuming_telegram_cursor_before_reading_the_operator() {
        let dir = tempfile::tempdir().unwrap();
        let path = Settings::path(dir.path());
        let mut login = Settings::open(&path).unwrap();
        let token = login.bootstrap(None).unwrap().unwrap();
        let mut platform = Settings::open(&path).unwrap();
        let writer = platform
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .unwrap();
        writer
            .execute(
                "INSERT INTO telegram_cursors VALUES('life','fixture','local',1,0)",
                [],
            )
            .unwrap();

        // The lock holder commits only after SQLite asks the login connection
        // to wait. A deferred read-to-write upgrade would bypass this handler.
        let (start, blocked) = mpsc::channel();
        let client = std::thread::spawn(move || {
            thread_local! {
                static WAIT: OnceCell<mpsc::Sender<mpsc::Sender<()>>> = const { OnceCell::new() };
            }
            WAIT.with(|slot| slot.set(start).unwrap());
            login
                .conn
                .busy_handler(Some(|count| {
                    let (done, release) = mpsc::channel();
                    count == 0
                        && WAIT.with(|s| s.get().is_some_and(|sender| sender.send(done).is_ok()))
                        && release.recv_timeout(Duration::from_secs(5)).is_ok()
                }))
                .unwrap();
            let (session, op) = login.login(&token)?;
            Ok::<_, HostError>(op.owner && login.session(&session)?.name == op.name)
        });
        let release = blocked.recv_timeout(Duration::from_secs(5));
        writer.commit().unwrap();
        if let Ok(signal) = release {
            let _ = signal.send(());
        }
        assert!(client.join().unwrap().unwrap());
    }
}
