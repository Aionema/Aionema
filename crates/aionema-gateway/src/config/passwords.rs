//! Console credentials live in console.db. A bootstrap token never grants a session.
use super::{Operator, Settings, digest, now, secret};
use crate::HostError;
use aionema_runtime::store::{Ledger, editor::EditorIdentity};
use ring::{
    pbkdf2,
    rand::{SecureRandom, SystemRandom},
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::num::NonZeroU32;
use std::sync::LazyLock;

// Schema 3 stores a 16-byte salt alongside a 32-byte PBKDF2-HMAC-SHA256 verifier.
// A NULL salt identifies an unconsumed initial credential, including pre-upgrade tokens.
const ROUNDS: NonZeroU32 = NonZeroU32::new(600_000).unwrap();
const ALGORITHM: pbkdf2::Algorithm = pbkdf2::PBKDF2_HMAC_SHA256;
static SYMBOL: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"[\p{P}\p{S}]").unwrap());

fn new_credential(current: &str, password: &str) -> Result<([u8; 16], [u8; 32]), HostError> {
    if current == password {
        return Err(HostError::Bad("choose a different password"));
    }
    if password.chars().count() < 8
        || !password.bytes().any(|b| b.is_ascii_lowercase())
        || !password.bytes().any(|b| b.is_ascii_uppercase())
        || !password.bytes().any(|b| b.is_ascii_digit())
        || !SYMBOL.is_match(password)
    {
        return Err(HostError::Bad(
            "password needs 8 characters, uppercase, lowercase, a digit and a symbol",
        ));
    }
    let mut salt = [0; 16];
    SystemRandom::new()
        .fill(&mut salt)
        .map_err(|_| HostError::Bad("password setup unavailable"))?;
    let mut hash = [0; 32];
    pbkdf2::derive(ALGORITHM, ROUNDS, &salt, password.as_bytes(), &mut hash);
    Ok((salt, hash))
}

fn issue_session(tx: &Connection, op: Operator) -> Result<(String, Operator), HostError> {
    let session = secret();
    tx.execute("DELETE FROM sessions WHERE expires<=?1", [now()])?;
    tx.execute(
        "INSERT INTO sessions VALUES(?1,?2,?3)",
        params![digest(&session), op.name, now() + 43_200_000],
    )?;
    Ok((session, op))
}

impl Settings {
    /// Identify an unused deployment or invitation token without authenticating a browser.
    pub(crate) fn initial_operator(
        &self,
        name: &str,
        token: &str,
    ) -> Result<Option<Operator>, HostError> {
        let operator = self
            .conn
            .query_row(
                "SELECT name,owner FROM operators
             WHERE digest=?1 AND password_salt IS NULL AND (?2='' OR name=?2)",
                params![digest(token), name],
                |r| {
                    Ok(Operator {
                        name: r.get(0)?,
                        owner: r.get(1)?,
                    })
                },
            )
            .optional()?;
        Ok(operator)
    }

    /// Consume an initial token and create the account's first authenticated session atomically.
    pub fn set_initial_password(
        &mut self,
        name: &str,
        token: &str,
        password: &str,
    ) -> Result<(String, Operator), HostError> {
        let op = self
            .initial_operator(name, token)?
            .ok_or(HostError::Unauthorized)?;
        let (salt, hash) = new_credential(token, password)?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if tx.execute(
            "UPDATE operators SET digest=?1,password_salt=?2
                WHERE name=?3 AND digest=?4 AND password_salt IS NULL",
            params![hash, salt, op.name, digest(token)],
        )? != 1
        {
            return Err(HostError::Unauthorized);
        }
        let result = issue_session(&tx, op)?;
        tx.commit()?;
        Ok(result)
    }

    // Do the expensive work outside the SQLite write lock. Recheck the verifier
    // under that lock before issuing a session or replacing a password.
    fn verified_digest(&self, name: &str, password: &str) -> Result<Vec<u8>, HostError> {
        let record = self
            .conn
            .query_row(
                "SELECT password_salt,digest FROM operators
             WHERE name=?1 AND password_salt IS NOT NULL",
                [name],
                |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?)),
            )
            .optional()?;
        let known = record.is_some();
        let (salt, hash) = record.unwrap_or_else(|| (vec![0; 16], vec![0; 32]));
        let verified = pbkdf2::verify(ALGORITHM, ROUNDS, &salt, password.as_bytes(), &hash);
        if !known || verified.is_err() {
            return Err(HostError::Unauthorized);
        }
        Ok(hash)
    }

    /// Sign in using the operator name and its configured password.
    pub fn login(&mut self, name: &str, password: &str) -> Result<(String, Operator), HostError> {
        let hash = self.verified_digest(name, password)?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let op = tx
            .query_row(
                "SELECT name,owner FROM operators
             WHERE name=?1 AND digest=?2 AND password_salt IS NOT NULL",
                params![name, hash],
                |r| {
                    Ok(Operator {
                        name: r.get(0)?,
                        owner: r.get(1)?,
                    })
                },
            )
            .optional()?
            .ok_or(HostError::Unauthorized)?;
        let session = issue_session(&tx, op)?;
        tx.commit()?;
        Ok(session)
    }

    pub(super) fn close_editors(
        tx: &Connection,
        name: &str,
        ledger: &mut Ledger,
    ) -> Result<(), HostError> {
        let mut query = tx.prepare("SELECT lower(hex(digest)) FROM sessions WHERE name=?1")?;
        let logins = query.query_map([name], |r| r.get::<_, String>(0))?;
        for login in logins {
            ledger.disable_editor(
                &EditorIdentity {
                    operator: name.into(),
                    login: login?,
                    expected_branch: None,
                },
                None,
            )?;
        }
        Ok(())
    }

    /// Reissue a one-use credential from the host CLI without replacing the operator.
    /// This operation is intentionally unavailable over HTTP.
    pub fn reset_password(&mut self, name: &str) -> Result<String, HostError> {
        let data = self
            .conn
            .path()
            .and_then(|path| std::path::Path::new(path).parent())
            .ok_or(HostError::Forbidden)?;
        let path = crate::life_path(data);
        let token = secret();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if tx.execute(
            "UPDATE operators SET digest=?1,password_salt=NULL WHERE name=?2",
            params![digest(&token), name],
        )? != 1
        {
            return Err(HostError::Bad("unknown administrator"));
        }
        if path.try_exists()? {
            let mut ledger = crate::existing_console_ledger(&path)?;
            if !ledger.snapshot()?.is_shadow() {
                Self::close_editors(&tx, name, &mut ledger)?;
            }
        }
        tx.execute("DELETE FROM sessions WHERE name=?1", [name])?;
        tx.commit()?;
        Ok(token)
    }

    pub(crate) fn change_password(
        &mut self,
        who: &EditorIdentity,
        current: &str,
        password: &str,
        ledger: Option<&mut Ledger>,
    ) -> Result<(), HostError> {
        let hash = self
            .verified_digest(&who.operator, current)
            .map_err(|error| match error {
                HostError::Unauthorized => HostError::Bad("incorrect current password"),
                other => other,
            })?;
        let (salt, new_hash) = new_credential(current, password)?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        Self::login_expiry(&tx, who)?;
        if tx.execute(
            "UPDATE operators SET digest=?1,password_salt=?2
                WHERE name=?3 AND digest=?4 AND password_salt IS NOT NULL",
            params![new_hash, salt, who.operator, hash],
        )? != 1
        {
            return Err(HostError::Unauthorized);
        }
        if let Some(ledger) = ledger {
            Self::close_editors(&tx, &who.operator, ledger)?;
        }
        tx.execute("DELETE FROM sessions WHERE name=?1", [&who.operator])?;
        tx.commit()?;
        Ok(())
    }
}
