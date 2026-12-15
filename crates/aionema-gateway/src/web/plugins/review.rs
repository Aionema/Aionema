//! Inspect first, then apply the exact checked package to the same installation.
//! Only declarative differences reach the console. Executable text stays in memory.
use super::{package::*, *};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::{Duration, Instant};
use uuid::Uuid;

const TTL: Duration = Duration::from_secs(15 * 60);
const SLOTS: usize = 8;

struct Pending {
    id: Uuid,
    created: Instant,
    life: String,
    login: String,
    key: String,
    version: String,
    action: String,
    package: Package,
}

#[derive(Default)]
pub(super) struct Reviews(Mutex<VecDeque<Pending>>);

impl Reviews {
    fn remember(
        &self,
        login: &str,
        life: &str,
        data: &market::Manage,
        package: Package,
    ) -> Result<Uuid, HostError> {
        let id = Uuid::new_v4();
        let mut pending = self.0.lock().map_err(|_| HostError::ReviewExpired)?;
        pending.retain(|p| p.created.elapsed() < TTL);
        while pending.len() >= SLOTS {
            pending.pop_front();
        }
        pending.push_back(Pending {
            id,
            created: Instant::now(),
            life: life.into(),
            login: login.into(),
            key: data.key.clone(),
            action: data.action.clone(),
            version: data.version_token.clone(),
            package,
        });
        Ok(id)
    }

    pub(super) fn take(
        &self,
        login: &str,
        life: &str,
        data: &market::Manage,
    ) -> Result<Package, HostError> {
        if !matches!(data.action.as_str(), "update" | "rollback")
            || !data.confirm
            || data.config.is_some()
            || data.dependency_source.is_some()
        {
            return Err(HostError::Forbidden);
        }
        let id = data.review_id.ok_or(HostError::ReviewExpired)?;
        let mut pending = self.0.lock().map_err(|_| HostError::ReviewExpired)?;
        pending.retain(|p| p.created.elapsed() < TTL);
        let pos = pending
            .iter()
            .position(|p| {
                p.id == id
                    && p.life == life
                    && p.login == login
                    && p.key == data.key
                    && p.action == data.action
                    && p.version == data.version_token
            })
            .ok_or(HostError::ReviewExpired)?;
        Ok(pending.remove(pos).ok_or(HostError::ReviewExpired)?.package)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Target {
    action: Option<String>,
    key: String,
    version_token: String,
}

pub(super) async fn inspect(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Json(target): Json<Target>,
) -> Result<Json<Value>, HostError> {
    blocking(move || {
        let data = market::Manage {
            action: match target.action.as_deref() {
                None | Some("update") => "update",
                Some("rollback") => "rollback",
                _ => return Err(HostError::Forbidden),
            }
            .into(),
            key: target.key,
            version_token: target.version_token,
            ..Default::default()
        };
        let request = owner(&app, &who, |c, _, life| {
            market::requested_release(c, life, &data)
        })?;
        // Never hold a SQLite transaction across a network request or Python analysis.
        let fetched = request.map(|r| r.load(app.plugins.python())).transpose()?;
        owner(&app, &who, |c, db, life| {
            let inventory = market::storage::Inventory::read(c, db, life)?;
            let (package, mut review) =
                market::checked_change(c, life, &data, fetched, &inventory)?;
            review["review_id"] = json!(
                app.plugins
                    .reviews
                    .remember(&who.login, life, &data, package)?
            );
            review["expires_in_seconds"] = json!(TTL.as_secs());
            Ok(Json(review))
        })
    })
    .await
}

fn diff<T: Serialize, K: Ord>(
    before: &[T],
    after: &[T],
    key: impl Fn(&T) -> K,
) -> Result<Value, HostError> {
    let index = |list: &[T]| {
        list.iter()
            .map(|t| Ok((key(t), serde_json::to_value(t)?)))
            .collect::<Result<BTreeMap<_, _>, serde_json::Error>>()
    };
    let before = index(before)?;
    let after = index(after)?;
    let mut added = vec![];
    let mut removed = vec![];
    let mut changed = vec![];
    for (id, new) in &after {
        match before.get(id) {
            None => added.push(new),
            Some(old) if old != new => changed.push(json!({"before":old,"after":new})),
            _ => {}
        }
    }
    for (id, old) in &before {
        if !after.contains_key(id) {
            removed.push(old);
        }
    }
    Ok(json!({"added":added,"removed":removed,"changed":changed}))
}

fn files(p: &Package) -> Vec<Value> {
    let mut entries = vec![json!({"name":"plugin.py","sha256":sha(&p.code)})];
    if let Some(proof) = &p.upstream {
        entries.extend(
            proof
                .modules
                .iter()
                .map(|(name, m)| json!({"name":format!("{name}.py"),"sha256":m.sha256})),
        );
    }
    entries
}

fn describe(p: &Package, release: Option<&registry::Release>) -> Result<Value, HostError> {
    let m = &p.manifest;
    let proof = p.upstream.as_ref();
    let repository = release
        .map(|r| &r.repository)
        .or_else(|| proof.map(|p| &p.repository));
    let commit = release
        .map(|r| &r.source_revision)
        .or_else(|| proof.map(|p| &p.commit));
    let runtime = p.runtime.as_ref().map(|r| {
        json!({
            "version":r.version,"protocol":r.protocol,"sha256":r.sha256
        })
    });
    Ok(json!({
        "name":m.name,"author":m.author,"license":m.license,"version":m.version,
        "repository":repository.map_or("",String::as_str),"commit":commit,
        "publisher":release.map(|r|&r.publisher),
        "sha256":p.digest()?,"runtime":runtime,"maibot":proof.map(|p|&p.contract)
    }))
}

pub(super) fn compare(
    before: &Package,
    current: Option<&registry::Release>,
    after: &Package,
    target: Option<&registry::Release>,
) -> Result<Value, HostError> {
    let a = &before.manifest;
    let b = &after.manifest;
    // The verified bridge already maps send.text to reply and derives hook grants.
    // Mixing a raw upstream declaration with the adapter grants would produce false changes.
    let old: BTreeSet<_> = a.capabilities.iter().collect();
    let new: BTreeSet<_> = b.capabilities.iter().collect();
    let permissions = json!({
        "added":new.difference(&old).collect::<Vec<_>>(),
        "removed":old.difference(&new).collect::<Vec<_>>()
    });
    let deps = diff(&a.dependencies, &b.dependencies, |d| {
        dependencies::canonical(&d.name)
    })?;
    let components = diff(&a.components, &b.components, |c| {
        (c.kind.clone(), c.name.clone())
    })?;
    let settings = diff(&a.settings, &b.settings, |s| s.key.clone())?;
    let sources = diff(&files(before), &files(after), |v| {
        v["name"].as_str().unwrap_or_default().to_owned()
    })?;
    Ok(json!({
        "from":describe(before,current)?, "to":describe(after,target)?,
        "changes":{"permissions":permissions,"components":components,"settings":settings,"dependencies":deps,"files":sources}
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirmations_expire_and_cannot_move_across_lives() {
        let reviews = Reviews::default();
        let mut data = market::Manage {
            action: "update".into(),
            confirm: true,
            key: "key".into(),
            version_token: "release".into(),
            ..Default::default()
        };
        let package = Package::example().unwrap();
        let id = reviews.remember("login", "a", &data, package).unwrap();
        data.review_id = Some(id);
        assert!(reviews.take("login", "b", &data).is_err());
        data.action = "rollback".into();
        assert!(reviews.take("login", "a", &data).is_err());
        data.action = "update".into();
        let mut guard = reviews.0.lock().unwrap();
        assert_eq!(guard.len(), 1);
        guard[0].created -= TTL;
        drop(guard);
        assert!(matches!(
            reviews.take("login", "a", &data),
            Err(HostError::ReviewExpired)
        ));
        assert!(reviews.0.lock().unwrap().is_empty());
    }
}
