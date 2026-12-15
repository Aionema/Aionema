//! Per-Life ownership of plugin data. Values and evidence stay in the native
//! ledger. Operator settings contain only a random slot and package metadata.
use super::*;
use commands::{PluginStorageSummary, StorageAccess};
use uuid::Uuid;

const POLICY: HostError = HostError::Bad("请选择保留或清空插件数据。");
const INCOMPATIBLE: HostError = HostError::Bad("来源或读取权限已变化，无法沿用原有插件数据。");

#[derive(Debug, Eq, PartialEq, Copy, Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Policy {
    Keep,
    Clear,
    Restore,
}

impl Manage {
    pub(in crate::web::plugins) fn check_data_policy(&self) -> Result<(), HostError> {
        let valid = match self.data_policy {
            None => self.restore_token.is_none(),
            Some(Policy::Keep | Policy::Clear) => {
                self.confirm
                    && self.restore_token.is_none()
                    && matches!(self.action.as_str(), "remove" | "update" | "rollback")
            }
            Some(Policy::Restore) => {
                self.confirm && self.restore_token.is_some() && self.action == "install"
            }
        };
        if !valid || (self.action == "clear_data" && !self.confirm) {
            return Err(POLICY);
        }
        Ok(())
    }
}

impl Install {
    pub(in crate::web::plugins) fn access(&self) -> Option<StorageAccess<'_>> {
        let m = &self.package().manifest;
        m.allows("storage").then_some(StorageAccess {
            id: &self.storage_id,
            history: m.allows("message.get_recent"),
        })
    }

    fn channel(&self) -> &str {
        match self.source.as_str() {
            NATIVE if self.id() == EXAMPLE => "builtin",
            NATIVE => "local",
            s => s,
        }
    }

    fn publisher(&self) -> &str {
        self.current
            .origin
            .as_ref()
            .map_or(&self.package().manifest.author, |o| &o.release.publisher)
    }

    fn repository(&self) -> &str {
        self.current
            .origin
            .as_ref()
            .map(|o| o.release.repository.as_str())
            .or_else(|| {
                self.package()
                    .upstream
                    .as_ref()
                    .map(|p| p.repository.as_str())
            })
            .unwrap_or("")
    }
}

#[derive(Serialize, Deserialize)]
struct Retained {
    id: String,
    storage_id: String,
    channel: String,
    name: String,
    version: String,
    publisher: String,
    repository: String,
    digest: String,
    // Catalog identity that can be compared without acquiring another package.
    listed: String,
    saved_at: i64,
}

impl Retained {
    fn new(item: &Install) -> Result<Self, HostError> {
        let digest = item.package().digest()?;
        let listed = item
            .current
            .origin
            .as_ref()
            .map(|o| o.release.sha256.clone())
            .or_else(|| item.package().upstream.as_ref().map(|p| p.commit.clone()))
            .unwrap_or_else(|| digest.clone());
        Ok(Self {
            id: item.id().into(),
            channel: item.channel().into(),
            name: item.package().manifest.name.clone(),
            version: item.package().manifest.version.clone(),
            publisher: item.publisher().into(),
            repository: item.repository().into(),
            storage_id: item.storage_id.clone(),
            digest,
            listed,
            saved_at: config::now(),
        })
    }

    fn offered(&self, row: &Listing) -> bool {
        if row.installed.is_some()
            || self.id != row.id()
            || self.channel != row.channel()
            || self.version != row.meta.version
        {
            return false;
        }
        match row.source {
            MAI => row.remote.as_ref().is_some_and(|e| {
                compat::eligible(e) && e.repository == self.repository && e.commit == self.listed
            }),
            REGISTRY => row
                .offers
                .as_ref()
                .and_then(registry::Offers::selected)
                .is_some_and(|r| {
                    r.publisher == self.publisher
                        && r.repository == self.repository
                        && r.sha256 == self.listed
                }),
            NATIVE => self.digest == row.revision,
            _ => false,
        }
    }

    fn view(&self, token: &str, s: &PluginStorageSummary) -> Value {
        json!({"token":token,"id":self.id,"name":self.name,"channel":self.channel,
           "version":self.version,"publisher":self.publisher,"repository":self.repository,
           "saved_at":self.saved_at,"rooms":s.rooms,"bytes":s.bytes,"history":s.history})
    }
}

fn compatible(
    old: &Install,
    package: &Package,
    origin: Option<&registry::Origin>,
    summary: &PluginStorageSummary,
) -> bool {
    let m = &package.manifest;
    if old.access().is_none()
        || !m.allows("storage")
        || m.id != old.id()
        || (summary.history && !m.allows("message.get_recent"))
    {
        return false;
    }
    match old.source.as_str() {
        REGISTRY => origin.is_some_and(|o| {
            o.release.publisher == old.publisher() && o.release.repository == old.repository()
        }),
        MAI => old
            .package()
            .upstream
            .as_ref()
            .zip(package.upstream.as_ref())
            .is_some_and(|(a, b)| {
                a.repository == b.repository
                    && a.development.is_some() == b.development.is_some()
                    && m.author == old.package().manifest.author
            }),
        NATIVE => {
            m.author == old.package().manifest.author
                && package.upstream.is_none()
                && origin.is_none()
        }
        _ => false,
    }
}

#[derive(Default)]
pub struct Inventory {
    counts: BTreeMap<String, PluginStorageSummary>,
    retained: BTreeMap<String, Retained>,
}

impl Inventory {
    pub fn read(c: &Connection, db: &Ledger, life: &str) -> Result<Self, HostError> {
        let counts: BTreeMap<_, _> = db
            .plugin_storage_summary()?
            .into_iter()
            .map(|s| (s.storage_id.clone(), s))
            .collect();
        let mut q = c.prepare("SELECT token,record FROM plugin_retained WHERE life=?1")?;
        let rows = q
            .query_map([life], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(q);
        let mut retained = BTreeMap::new();
        for (token, json) in rows {
            let item: Retained = serde_json::from_str(&json)?;
            if counts
                .get(&item.storage_id)
                .is_some_and(|s| s.plugin == item.id)
            {
                retained.insert(token, item);
            } else {
                // A source withdrawal or erasure may have removed the last value.
                c.execute(
                    "DELETE FROM plugin_retained WHERE life=?1 AND token=?2",
                    params![life, token],
                )?;
            }
        }
        Ok(Self { counts, retained })
    }

    fn count(&self, item: &Install) -> Option<&PluginStorageSummary> {
        self.counts
            .get(&item.storage_id)
            .filter(|s| s.plugin == item.id())
    }

    pub(super) fn retained(&self, listing: Option<&Listing>) -> Vec<Value> {
        let mut rows: Vec<_> = self
            .retained
            .iter()
            .filter(|(_, r)| listing.is_none_or(|l| r.offered(l)))
            .filter_map(|(token, r)| self.counts.get(&r.storage_id).map(|s| r.view(token, s)))
            .collect();
        rows.sort_by_key(|r| std::cmp::Reverse(r["saved_at"].as_i64()));
        rows
    }

    pub(super) fn summary(
        &self,
        item: &Install,
        target: Option<(&Package, Option<&registry::Origin>)>,
    ) -> Option<Value> {
        let s = self.count(item)?;
        let mut summary = json!({"rooms":s.rooms,"bytes":s.bytes,"history":s.history});
        if let Some((package, origin)) = target {
            summary["can_keep"] = json!(compatible(item, package, origin, s));
        }
        Some(summary)
    }

    // Only reattach a previously detached namespace after rechecking the
    // exact package, its publisher and the capabilities of this new grant.
    pub(super) fn restore(
        &self,
        c: &Connection,
        life: &str,
        item: &mut Install,
        token: &str,
    ) -> Result<(), HostError> {
        let saved = self.retained.get(token).ok_or(StoreError::Stale)?;
        let current = Retained::new(item)?;
        let s = self
            .counts
            .get(&saved.storage_id)
            .ok_or(StoreError::Stale)?;
        if saved.id != current.id
            || saved.channel != current.channel
            || saved.publisher != current.publisher
            || saved.repository != current.repository
            || saved.digest != current.digest
            || saved.listed != current.listed
            || !item
                .access()
                .is_some_and(|access| !s.history || access.history)
        {
            return Err(INCOMPATIBLE);
        }
        consume(c, life, token)?;
        item.storage_id = saved.storage_id.clone();
        Ok(())
    }

    pub(super) fn remove(
        &self,
        c: &Connection,
        life: &str,
        item: &Install,
        policy: Option<Policy>,
    ) -> Result<(), HostError> {
        match (self.count(item), policy) {
            (Some(_), Some(Policy::Keep)) => {
                let saved = Retained::new(item)?;
                c.execute(
                    "INSERT INTO plugin_retained(life,token,record) VALUES(?1,?2,?3)",
                    params![
                        life,
                        Uuid::new_v4().to_string(),
                        serde_json::to_string(&saved)?
                    ],
                )?;
                Ok(())
            }
            (Some(_), None) => Err(POLICY),
            (None, Some(Policy::Keep)) => Err(StoreError::Stale.into()),
            _ => retire(c, life, item.id(), &item.storage_id),
        }
    }

    pub(super) fn replace(
        &self,
        c: &Connection,
        life: &str,
        item: &mut Install,
        next: &Revision,
        policy: Option<Policy>,
    ) -> Result<(), HostError> {
        match (self.count(item), policy) {
            (Some(s), Some(Policy::Keep)) => {
                if !compatible(item, &next.package, next.origin.as_ref(), s) {
                    return Err(INCOMPATIBLE);
                }
                Ok(())
            }
            (Some(_), None) => Err(POLICY),
            (None, Some(Policy::Keep)) => Err(StoreError::Stale.into()),
            _ => clear(c, life, item),
        }
    }

    pub fn discard(&self, c: &Connection, life: &str, token: &str) -> Result<(), HostError> {
        let saved = self.retained.get(token).ok_or(StoreError::Stale)?;
        consume(c, life, token)?;
        retire(c, life, &saved.id, &saved.storage_id)
    }
}

fn consume(c: &Connection, life: &str, token: &str) -> Result<(), HostError> {
    if c.execute(
        "DELETE FROM plugin_retained WHERE life=?1 AND token=?2",
        params![life, token],
    )? != 1
    {
        return Err(StoreError::Stale.into());
    }
    Ok(())
}

pub(super) fn clear(c: &Connection, life: &str, item: &mut Install) -> Result<(), HostError> {
    retire(c, life, item.id(), &item.storage_id)?;
    item.storage_id = Uuid::new_v4().to_string();
    Ok(())
}

// The operator and Life ledgers have separate WAL files. Commit detachment
// and this receipt together before deleting only the detached namespace.
fn retire(c: &Connection, life: &str, plugin: &str, id: &str) -> Result<(), HostError> {
    c.execute(
        "INSERT OR IGNORE INTO plugin_storage_cleanup(life,plugin,storage_id) VALUES(?1,?2,?3)",
        params![life, plugin, id],
    )?;
    Ok(())
}

pub fn cleanup(c: &Connection, db: &Ledger, life: &str) -> Result<(), HostError> {
    let mut stmt =
        c.prepare("SELECT plugin,storage_id FROM plugin_storage_cleanup WHERE life=?1")?;
    let pending = stmt
        .query_map([life], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(stmt);
    for (plugin, id) in pending {
        db.clear_plugin_storage(&plugin, &id)?;
        c.execute(
            "DELETE FROM plugin_storage_cleanup WHERE life=?1 AND plugin=?2 AND storage_id=?3",
            params![life, plugin, id],
        )?;
    }
    Ok(())
}
