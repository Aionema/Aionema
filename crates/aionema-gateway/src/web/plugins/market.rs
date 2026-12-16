//! One local search over the native package library and the last catalog snapshot.
use super::{package::*, *};
pub(super) mod docs;
pub(super) mod storage;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use std::collections::BTreeMap;

const PAGE: usize = 12;
const NATIVE: &str = "aionema";
const MAI: &str = "maibot";
const REGISTRY: &str = "registry";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Search {
    key: Option<String>,
    #[serde(default)]
    q: String,
    source: Option<String>,
    status: Option<String>,
    view: Option<String>,
    category: Option<String>,
    sort: Option<String>,
    page: Option<usize>,
}
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Manage {
    pub review_id: Option<uuid::Uuid>,
    pub data_policy: Option<storage::Policy>,
    pub restore_token: Option<String>,
    pub key: String,
    pub version_token: String,
    pub action: String,
    pub config: Option<Config>,
    #[serde(default)]
    pub confirm: bool,
    pub dependency_source: Option<dependencies::Source>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Revision {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    origin: Option<registry::Origin>,
    package: Package,
    config: Config,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    environment: Option<dependencies::Environment>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Install {
    current: Revision,
    previous: Option<Revision>,
    pub generation: String,
    storage_id: String,
    pub enabled: bool,
    source: String,
}
impl Install {
    pub(super) fn key(&self) -> String {
        key(&self.source, self.id())
    }
    pub fn package(&self) -> &Package {
        &self.current.package
    }
    pub fn environment(&self) -> Option<&dependencies::Environment> {
        self.current.environment.as_ref()
    }
    pub fn config(&self) -> &Config {
        &self.current.config
    }
    pub fn id(&self) -> &str {
        &self.package().manifest.id
    }
    fn check(&self) -> Result<(), HostError> {
        if uuid::Uuid::parse_str(&self.storage_id).is_err() {
            return Err(HostError::Forbidden);
        }
        self.current.check(&self.source, self.id())
    }
}

impl Revision {
    fn check(&self, source: &str, id: &str) -> Result<(), HostError> {
        if self.package.manifest.id != id || (source == REGISTRY) != self.origin.is_some() {
            return Err(HostError::Forbidden);
        }
        self.package.validate()?;
        self.package.manifest.validate_config(&self.config)?;
        if let Some(origin) = &self.origin {
            origin.check(&self.package)?;
        }
        if source == MAI {
            compat::verify(&self.package)?;
        } else if !matches!(source, NATIVE | REGISTRY)
            || self.package.upstream.is_some()
            || compat::reserved(id)
        {
            return Err(HostError::Forbidden);
        }
        Ok(())
    }

    fn offered(&self, item: &Listing, catalog: Option<&catalog::Snapshot>) -> bool {
        if self.check(item.source, item.id()).is_err() {
            return false;
        }
        match item.source {
            NATIVE => true,
            REGISTRY => self
                .origin
                .as_ref()
                .and_then(|origin| item.offers.as_ref()?.lookup(origin))
                .is_some_and(|r| r.available() && r.matches(&self.package)),
            MAI => self.package.upstream.as_ref().is_some_and(|proof| {
                catalog.is_some_and(|c| c.permits(item.id(), &self.package.manifest.version, proof))
            }),
            _ => false,
        }
    }

    fn commit(&self) -> Option<&str> {
        self.package
            .upstream
            .as_ref()
            .map(|p| p.commit.as_str())
            .or_else(|| {
                self.origin
                    .as_ref()
                    .map(|o| o.release.source_revision.as_str())
            })
    }
}

fn key(source: &str, id: &str) -> String {
    sha(format!("{source}/{id}"))
}

pub(super) fn installed(
    c: &Connection,
    life: &str,
    id: &str,
) -> Result<Option<Install>, HostError> {
    let row: Option<String> = c
        .query_row(
            "SELECT record FROM plugin_installs WHERE life=?1 AND plugin=?2",
            params![life, id],
            |r| r.get(0),
        )
        .optional()?;
    row.map(|json| {
        let install: Install = serde_json::from_str(&json)?;
        if install.id() != id {
            return Err(HostError::Forbidden);
        }
        install.check()?;
        Ok(install)
    })
    .transpose()
}

/// Only enabled hooks and native planner tools participate in the generation.
/// A manual tool on its own cannot invalidate an ordinary conversation.
pub(super) fn hooks(c: &Connection, life: &str) -> Result<Vec<Install>, HostError> {
    let mut stmt = c.prepare(
        "SELECT plugin FROM plugin_installs WHERE life=?1 AND json_extract(record,'$.enabled')=1
         AND EXISTS (SELECT 1 FROM json_each(record,'$.current.package.manifest.capabilities')
         WHERE value IN ('filter_history','before_plan','after_reply','before_send')
         OR (value IN ('planner_tool','filter_recall','filter_learning') AND json_extract(record,'$.source') IN ('aionema','registry')))
         ORDER BY plugin",
    )?;
    let mut entries = Vec::new();
    for row in stmt.query_map([life], |r| r.get::<_, String>(0))? {
        let item = installed(c, life, &row?)?
            .filter(|i| i.enabled)
            .ok_or(StoreError::Stale)?;
        entries.push(item);
    }
    Ok(entries)
}

/// Freeze the list of subscriber generations, without copying plugin code or
/// actor data into the notification queue.
pub(super) fn subscribers(
    c: &Connection,
    life: &str,
    kind: &str,
) -> Result<Vec<events::Listener>, HostError> {
    let mut stmt = c.prepare(
        "SELECT plugin,json_extract(record,'$.generation'),json_extract(entry.value,'$.name'),
         coalesce(json_extract(entry.value,'$.delivered_only'),0),
         json_extract(record,'$.source'),json_extract(record,'$.current.package.manifest.version')
         FROM plugin_installs,json_each(record,'$.current.package.manifest.components') AS entry
         WHERE life=?1 AND json_extract(record,'$.enabled')=1
         AND json_extract(entry.value,'$.kind')=?2 ORDER BY plugin,entry.key",
    )?;
    let rows = stmt.query_map(params![life, kind], |r| {
        Ok(events::Listener {
            plugin: r.get(0)?,
            key: key(&r.get::<_, String>(4)?, &r.get::<_, String>(0)?),
            version: r.get(5)?,
            generation: r.get(1)?,
            name: r.get(2)?,
            delivered_only: r.get(3)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Never pick by installation order when more than one plugin owns a name.
pub(super) fn resolve_command(
    c: &Connection,
    life: &str,
    id: &str,
    name: &str,
) -> Result<Option<Install>, HostError> {
    if !id.is_empty() {
        return Ok(installed(c, life, id)?
            .filter(|i| i.enabled && i.package().manifest.component("command", name)));
    }
    let mut stmt = c.prepare(
        "SELECT plugin FROM plugin_installs WHERE life=?1 AND json_extract(record,'$.enabled')=1",
    )?;
    let mut found = None;
    for row in stmt.query_map([life], |r| r.get::<_, String>(0))? {
        let Some(item) = installed(c, life, &row?)? else {
            continue;
        };
        if item.package().manifest.component("command", name) {
            if found.is_some() {
                return Ok(None);
            }
            found = Some(item);
        }
    }
    Ok(found)
}

fn catalog(c: &Connection) -> Result<Option<(i64, catalog::Snapshot)>, HostError> {
    let data: Option<(i64, String)> = c
        .query_row(
            "SELECT refreshed,snapshot FROM plugin_catalog WHERE singleton=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    data.map(|(at, doc)| Ok((at, serde_json::from_str(&doc)?)))
        .transpose()
}

pub(super) fn refresh(c: &Connection, new: &catalog::Snapshot) -> Result<(), HostError> {
    // A yanked release, changed source or missing pin cannot keep running
    // under the previous grant. Existing local files remain available for removal.
    let mut stmt = c.prepare("SELECT life,record FROM plugin_installs")?;
    let records = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (life, row) in records {
        let mut installed: Install = serde_json::from_str(&row)?;
        if installed.source != MAI || !installed.enabled {
            continue;
        }
        let active = installed.check().is_ok()
            && installed.package().upstream.as_ref().is_some_and(|proof| {
                new.permits(installed.id(), &installed.package().manifest.version, proof)
            });
        if !active {
            installed.enabled = false;
            installed.generation = uuid::Uuid::new_v4().to_string();
            save(c, &life, &installed)?;
            Record::action(&life, &installed, "withdraw").save(c, Status::Revoked)?;
        }
    }
    // A withdrawn or rewritten listing cannot silently regain a pin if
    // it returns to the index later.
    let allowed: BTreeMap<_, _> = new
        .items
        .iter()
        .filter(|e| compat::can_pin(e))
        .map(|e| (e.id.clone(), compat::identity(e)))
        .collect();
    let mut stmt = c.prepare("SELECT DISTINCT plugin,identity FROM plugin_previews")?;
    let pins = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(stmt);
    for (plugin, identity) in pins {
        if allowed.get(&plugin) != Some(&identity) {
            c.execute(
                "DELETE FROM plugin_previews WHERE plugin=?1 AND identity=?2",
                params![plugin, identity],
            )?;
        }
    }
    c.execute(
        "INSERT OR REPLACE INTO plugin_catalog VALUES(1,?1,?2)",
        params![config::now(), serde_json::to_string(new)?],
    )?;
    Ok(())
}

pub(super) fn refresh_registry(c: &Connection, new: &registry::Snapshot) -> Result<(), HostError> {
    new.store(c)?;
    let mut q = c.prepare(
        "SELECT life,record FROM plugin_installs WHERE json_extract(record,'$.source')='registry'",
    )?;
    let records = q
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(q);
    for (life, row) in records {
        let mut item: Install = serde_json::from_str(&row)?;
        if item.enabled
            && !item
                .current
                .origin
                .as_ref()
                .is_some_and(|o| o.still_listed(&new.index))
        {
            item.enabled = false;
            item.generation = uuid::Uuid::new_v4().to_string();
            save(c, &life, &item)?;
            Record::action(&life, &item, "withdraw").save(c, Status::Revoked)?;
        }
    }
    Ok(())
}

pub(super) fn import(c: &Connection, p: &Package) -> Result<(), HostError> {
    if p.upstream.is_some() {
        return Err(HostError::Forbidden);
    }
    p.validate()?;
    let id = &p.manifest.id;
    if id == EXAMPLE && p.digest()? == Package::example()?.digest()? {
        return Ok(());
    }
    if id == EXAMPLE || compat::reserved(id) || id.starts_with("aionema.") {
        return Err(HostError::Bad(
            "该标识属于内置或受支持的上游插件，请为自建插件选择其他标识。",
        ));
    }
    let old: Option<String> = c
        .query_row(
            "SELECT package FROM plugin_packages WHERE id=?1",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(old) = old {
        let previous: Package = serde_json::from_str(&old)?;
        if p.digest()? == previous.digest()? {
            return Ok(());
        }
        if version(&p.manifest.version) <= version(&previous.manifest.version) {
            return Err(HostError::Bad("同一插件的不同内容需要更高的版本号。"));
        }
    } else {
        let count: i64 = c.query_row("SELECT count(*) FROM plugin_packages", [], |r| r.get(0))?;
        if count >= 256 {
            return Err(HostError::Bad("本机插件库已达到 256 项。"));
        }
    }
    c.execute(
        "INSERT OR REPLACE INTO plugin_packages VALUES(?1,?2)",
        params![id, serde_json::to_string(p)?],
    )?;
    Ok(())
}

struct Listing {
    offers: Option<registry::Offers>,
    source: &'static str,
    meta: Manifest,
    repository: String,
    aliases: Vec<String>,
    status: String,
    reason: String,
    revision: String,
    remote: Option<catalog::Entry>,
    contract: Option<profiles::Contract>,
    package: Option<Package>,
    installed: Option<Install>,
    rollback: bool,
}

fn category(meta: &Manifest) -> &'static str {
    if meta.allows("send.image") || meta.allows("send.emoji") {
        return "media";
    }
    if meta
        .components
        .iter()
        .any(|c| c.kind == "command" || hook(&c.kind))
    {
        return "chat";
    }
    if meta.components.iter().any(|c| c.kind == "tool") {
        return "tool";
    }
    let terms = format!("{} {}", meta.name, meta.tags.join(" ")).to_lowercase();
    for (name, tags) in [
        (
            "media",
            &["图片", "音乐", "语音", "视频", "image", "audio", "媒体"][..],
        ),
        ("management", &["群管", "管理", "禁言", "管理器", "admin"]),
        (
            "integration",
            &["适配器", "adapter", "integration", "外部集成"],
        ),
        ("chat", &["聊天", "对话", "chat", "交互"]),
        ("tool", &["工具", "tool", "查询", "搜索"]),
    ] {
        if tags.iter().any(|k| terms.contains(k)) {
            return name;
        }
    }
    "other"
}
impl Listing {
    fn native(package: Package) -> Result<Self, HostError> {
        let builtin = package.manifest.id == EXAMPLE;
        Ok(Self {
            source: NATIVE,
            offers: None,
            meta: package.manifest.clone(),
            repository: if builtin {
                "https://github.com/Aionema/Aionema".into()
            } else {
                String::new()
            },
            status: "compatible".into(),
            reason: if builtin {
                "内置原生 SDK 示例。".into()
            } else {
                "本机导入的原生插件。".into()
            },
            revision: package.digest()?,
            aliases: vec![],
            remote: None,
            contract: None,
            package: Some(package),
            installed: None,
            rollback: false,
        })
    }
    fn published(offers: registry::Offers) -> Self {
        let available = offers.selected();
        let latest =
            available.unwrap_or_else(|| offers.releases.first().expect("grouped publication"));
        let (status, reason) = if available.is_some() {
            ("compatible", "恒宇目录收录的原生插件。")
        } else if offers.releases.iter().all(|r| r.withdrawn) {
            ("withdrawn", "此插件的所有发布版本均已撤下。")
        } else {
            ("incompatible", "当前系统没有适用的发布版本。")
        };
        Self {
            source: REGISTRY,
            meta: latest.manifest.clone(),
            repository: latest.repository.clone(),
            aliases: vec![latest.publisher.clone()],
            status: status.into(),
            reason: reason.into(),
            revision: format!("{}/{}", offers.revision, latest.sha256),
            remote: None,
            contract: None,
            package: None,
            installed: None,
            rollback: false,
            offers: Some(offers),
        }
    }

    // Called after acquisition and again at confirmation, under the current
    // owner session and catalog snapshot. Nothing from the browser is executable.
    fn validate_target(&self, p: &Package) -> Result<Option<registry::Origin>, HostError> {
        if p.manifest.id != self.id() || p.manifest.version != self.meta.version {
            return Err(StoreError::Stale.into());
        }
        p.validate()?;
        match self.source {
            REGISTRY => Ok(Some(
                self.offers
                    .as_ref()
                    .ok_or(HostError::Forbidden)?
                    .origin(p)?,
            )),
            MAI => {
                let item = self
                    .remote
                    .as_ref()
                    .filter(|e| compat::eligible(e))
                    .ok_or(HostError::Forbidden)?;
                compat::verify(p)?;
                if !p.upstream.as_ref().is_some_and(|proof| proof.matches(item)) {
                    return Err(StoreError::Stale.into());
                }
                Ok(None)
            }
            NATIVE if p.upstream.is_none() && p.digest()? == self.revision => Ok(None),
            _ => Err(StoreError::Stale.into()),
        }
    }

    fn channel(&self) -> &'static str {
        match self.source {
            NATIVE if self.id() == EXAMPLE => "builtin",
            NATIVE => "local",
            _ => self.source,
        }
    }

    fn upstream(e: catalog::Entry) -> Self {
        let tested = compat::tested(&e);
        let candidate = compat::eligible(&e);
        let contract = profiles::Contract::select(&e.manifest)
            .ok()
            .filter(|_| matches!(e.status.as_str(), "unverified" | "refresh"));
        let branch = compat::can_pin(&e);
        let remote = (candidate || branch).then(|| e.clone());
        // The same version or commit may be re-listed with different declarations.
        let revision = format!("{}/{}", compat::identity(&e), e.commit);
        let meta = Manifest {
            format: "maibot".into(),
            dependencies: dependencies::upstream(&e.manifest).unwrap_or_default(),
            id: e.id,
            version: e.version,
            name: e.name,
            author: e.author,
            license: e.license,
            description: e.description,
            tags: e.tags,
            settings: vec![],
            components: vec![],
            capabilities: e.manifest["capabilities"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect(),
        };
        Self {
            source: MAI,
            offers: None,
            meta,
            repository: e.repository,
            aliases: e.aliases,
            revision,
            reason: if let Some(pin) = tested {
                pin.description.into()
            } else if branch && !candidate {
                "固定默认分支的提交后，可检查并安装。".into()
            } else if candidate {
                "安装时检查依赖和接口。".into()
            } else if e.status == "refresh" {
                "同步 MaiBot 目录，获取适用于当前 SDK 的发布版本。".into()
            } else if e.status == "unverified" && dependencies::upstream(&e.manifest).is_err() {
                "此版本需要其他插件或尚不支持的依赖格式。".into()
            } else {
                e.reason
            },
            status: if tested.is_some() {
                "compatible".into()
            } else if candidate {
                "candidate".into()
            } else if branch {
                "preview".into()
            } else {
                e.status
            },
            remote,
            contract,
            package: None,
            installed: None,
            rollback: false,
        }
    }
    fn id(&self) -> &str {
        &self.meta.id
    }
    fn key(&self) -> String {
        key(self.source, self.id())
    }
    fn next_version(&self, i: &Install) -> bool {
        let prior = version(&i.package().manifest.version);
        let current = version(&self.meta.version);
        current > prior
            || (current == prior
                && self.remote.as_ref().is_some_and(|e| {
                    compat::eligible(e)
                        && e.development
                        && i.package().upstream.as_ref().is_some_and(|p| {
                            p.development.is_some()
                                && e.repository == p.repository
                                && e.commit != p.commit
                        })
                }))
    }

    fn report(&self, c: &Connection, life: &str, python: bool) -> Result<Value, HostError> {
        diagnostics::report(
            c,
            life,
            &self.key(),
            self.installed.as_ref(),
            matches!(self.status.as_str(), "compatible" | "inspected"),
            python,
        )
    }

    fn upgrade(&self) -> bool {
        matches!(
            self.status.as_str(),
            "compatible" | "candidate" | "inspected"
        ) && (self.source != MAI || self.remote.as_ref().is_some_and(compat::eligible))
            && self
                .installed
                .as_ref()
                .is_some_and(|i| self.next_version(i))
    }
    fn token(&self, life: &str) -> String {
        let installed = self.installed.as_ref();
        let fallback = installed
            .and_then(|i| i.previous.as_ref())
            .filter(|_| self.rollback)
            .and_then(|r| r.package.digest().ok());
        sha(serde_json::to_vec(&(
            life,
            self.key(),
            &self.meta.version,
            &self.revision,
            &self.status,
            self.contract.as_ref(),
            installed.map(|i| &i.generation),
            fallback,
        ))
        .expect("listing fields are JSON"))
    }
    fn category(&self) -> &'static str {
        if let Some(i) = &self.installed {
            return category(&i.package().manifest);
        }
        if let Some(pin) = self.remote.as_ref().and_then(compat::tested) {
            return if pin.hook.is_some() { "chat" } else { "tool" };
        }
        category(&self.meta)
    }
    fn partial_support(&self) -> bool {
        if self.source != MAI
            || !matches!(self.status.as_str(), "candidate" | "preview" | "inspected")
        {
            return false;
        }
        let package = self.installed.as_ref().map(Install::package);
        let contract = package
            .and_then(|p| p.upstream.as_ref())
            .map(|p| &p.contract)
            .or(self.contract.as_ref());
        contract.is_some_and(profiles::Contract::sdk_only)
            || self
                .meta
                .capabilities
                .iter()
                .any(|cap| !compat::bridged(cap))
            || package.is_some_and(|p| {
                p.manifest
                    .components
                    .iter()
                    .any(|c| matches!(c.kind.as_str(), "tool" | "event"))
            })
    }
    fn matches(&self, q: &Search, query: &str) -> bool {
        if q.key.as_ref().is_some_and(|key| *key != self.key()) {
            return false;
        }
        let filter = |value: &Option<String>, candidate: &str| {
            value
                .as_deref()
                .is_none_or(|s| s == "all" || s == candidate)
        };
        (filter(&q.source, self.source)
            || q.source.as_deref() == Some(self.channel())
            || (self.source == REGISTRY && q.source.as_deref() == Some(NATIVE)))
            && (filter(&q.status, &self.status)
                || q.status.as_deref() == Some("partial") && self.partial_support()
                || q.status.as_deref() == Some("available")
                    && matches!(
                        self.status.as_str(),
                        "compatible" | "candidate" | "inspected" | "preview"
                    )
                || q.status.as_deref() == Some("development")
                    && self.remote.as_ref().is_some_and(|e| e.development))
            && filter(&q.category, self.category())
            && match q.view.as_deref() {
                Some("installed") => self.installed.is_some(),
                Some("updates") => self.upgrade(),
                None | Some("market") => true,
                _ => false,
            }
            && (query.is_empty()
                || self.offers.as_ref().is_some_and(|o| {
                    o.releases
                        .iter()
                        .any(|r| r.notes.values().any(|v| v.to_lowercase().contains(query)))
                })
                || self.contract.as_ref().is_some_and(|c| c.matches(query))
                || self
                    .installed
                    .as_ref()
                    .and_then(|i| i.package().upstream.as_ref())
                    .is_some_and(|proof| proof.contract.matches(query))
                || [
                    &self.meta.name,
                    &self.meta.id,
                    &self.meta.description,
                    &self.meta.author,
                ]
                .into_iter()
                .chain(self.meta.tags.iter())
                .chain(self.aliases.iter())
                .any(|v| v.to_lowercase().contains(query)))
    }
    fn view(
        &self,
        life: &str,
        observers: &events::Observers,
        source: dependencies::Source,
    ) -> Result<Value, HostError> {
        let i = self.installed.as_ref();
        let m = i.map_or(&self.meta, |v| &v.package().manifest);
        let mut row = serde_json::to_value(m)?;
        let runtime = |p: &Package| {
            p.runtime.as_ref().map(|r| {
                json!({
                    "version":r.version,"protocol":r.protocol,"sha256":r.sha256
                })
            })
        };
        row["runtime"] = i
            .map(Install::package)
            .or(self.package.as_ref())
            .and_then(runtime)
            .unwrap_or(Value::Null);
        if self.upgrade() {
            row["update_runtime"] = self
                .package
                .as_ref()
                .and_then(runtime)
                .unwrap_or(Value::Null);
        }
        row["environment"] = i
            .and_then(Install::environment)
            .map_or(Value::Null, dependencies::Environment::summary);
        if self.upgrade() {
            row["update_dependencies"] = json!(self.meta.dependencies);
        }
        row["dependency_source"] = json!(source);
        row["observers"] = if let Some(item) = i {
            observers.stats(item)
        } else {
            json!([])
        };
        let proof = i.and_then(|v| v.package().upstream.as_ref());
        let tested = self
            .remote
            .as_ref()
            .filter(|e| proof.is_none_or(|p| p.matches(e)))
            .and_then(compat::tested);
        if self.source == MAI {
            let contract = proof.map(|p| &p.contract).or(self.contract.as_ref());
            row["maibot"] = json!(contract);
            let unsupported: Vec<_> = self
                .meta
                .capabilities
                .iter()
                .filter(|cap| !compat::bridged(cap))
                .collect();
            let sdk_only = contract.is_some_and(profiles::Contract::sdk_only);
            let limitations = proof.map(|p| p.limitations.as_slice()).unwrap_or_default();
            let level = match self.status.as_str() {
                "compatible" => "verified",
                "refresh" => "refresh",
                "withdrawn" | "incompatible" => "unavailable",
                "unverified" if self.remote.is_none() && contract.is_some() => "unavailable",
                "unverified" => "unverified",
                _ if self.partial_support() => "partial",
                "inspected" => "inspected",
                "candidate" | "preview" => "candidate",
                _ => "unverified",
            };
            row["maibot_compatibility"] = json!({
                "level":level, "unsupported_capabilities":unsupported,
                "limitations":limitations, "sdk_only":sdk_only,
            });
            if self.upgrade() {
                row["update_maibot"] = json!(self.contract);
            }
        }
        let files = proof
            .map(|p| {
                p.modules
                    .iter()
                    .map(|(name, file)| json!({"name":format!("{name}.py"),"sha256":file.sha256}))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if let Some(offers) = &self.offers {
            let latest = offers.selected().unwrap_or(&offers.releases[0]);
            let current = i.and_then(|v| v.current.origin.as_ref());
            let actual = current.and_then(|o| offers.lookup(o)).unwrap_or(latest);
            row["publication"] = actual.summary();
            row["releases"] = Value::Array(offers.releases.iter().map(|r| r.summary()).collect());
            row["publication_revision"] = json!(current.map_or(&offers.revision, |o| &o.revision));
            row["runtime"] = json!(actual.runtime);
            if self.upgrade() {
                row["update_publication"] = latest.summary();
                row["update_runtime"] = json!(latest.runtime);
            }
        }
        let source = if self.source == REGISTRY {
            NATIVE
        } else {
            self.source
        };
        let previous = i.and_then(|v| v.previous.as_ref());
        let rollback = previous.filter(|_| self.rollback);
        let manual_only = self.source == MAI
            && proof.is_some()
            && !m.components.is_empty()
            && m.components
                .iter()
                .all(|c| matches!(c.kind.as_str(), "tool" | "event"));
        let fields = json!({"source":source,"channel":self.channel(),"key":self.key(),"repository":proof.map_or(&self.repository, |p| &p.repository),
            "status":self.status,"reason":self.reason,"category":self.category(),
            "development":self.remote.as_ref().is_some_and(|e|e.development),
            "installed_development":proof.is_some_and(|p|p.development.is_some()),
            "version_token":self.token(life),"installed":i.is_some(),"enabled":i.is_some_and(|v|v.enabled),
            "installed_version":i.map(|v|&v.package().manifest.version),
            "catalog_version":self.meta.version,"catalog_commit":self.remote.as_ref().map(|e|&e.commit),
            "upstream_commit":proof.map(|p| &p.commit).or_else(||self.remote.as_ref().map(|e|&e.commit)),
            "simulation_only":manual_only || tested.is_some_and(|pin| pin.hook.is_none()),
            "extra_files":files,"hook_kind":tested.and_then(|pin|pin.hook).or_else(||m.components.iter().find(|c|hook(&c.kind)).map(|c|c.kind.as_str())),
            "package_sha256":i.map(Install::package).or(self.package.as_ref()).map(|p|sha(&p.code)),"update":self.upgrade(),
            "update_version":self.upgrade().then_some(&self.meta.version),"update_capabilities":self.meta.capabilities,
            "rollback_version":rollback.map(|r|&r.package.manifest.version),
            "rollback_commit":rollback.and_then(Revision::commit),
            "rollback_blocked":previous.is_some() && rollback.is_none(),
            "config":i.map(Install::config)});
        row.as_object_mut()
            .expect("manifest object")
            .extend(fields.as_object().unwrap().clone());
        Ok(row)
    }
}

struct Market {
    registry: Value,
    items: Vec<Listing>,
    revision: Option<String>,
    refreshed: Option<i64>,
}
impl Market {
    fn load(c: &Connection, life: &str) -> Result<Self, HostError> {
        let mut items = vec![Listing::native(Package::example()?)?];
        let mut native = c.prepare("SELECT package FROM plugin_packages ORDER BY id")?;
        for row in native.query_map([], |r| r.get::<_, String>(0))? {
            items.push(Listing::native(serde_json::from_str(&row?)?)?);
        }
        let published = registry::Snapshot::read(c)?;
        let registry = published.summary();
        for releases in published.index.grouped().into_values() {
            items.push(Listing::published(registry::group(
                &published.revision,
                releases,
            )));
        }
        let catalog = catalog(c)?;
        let revision = catalog.as_ref().map(|(_, s)| s.revision.clone());
        let refreshed = catalog.as_ref().map(|(at, _)| *at);
        let upstream = catalog.as_ref().map(|(_, s)| s);
        if let Some(snapshot) = upstream {
            let mut query =
                c.prepare("SELECT plugin,identity,commit_sha FROM plugin_previews WHERE life=?1")?;
            let pins = query
                .query_map([life], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        (r.get::<_, String>(1)?, r.get::<_, String>(2)?),
                    ))
                })?
                .collect::<rusqlite::Result<BTreeMap<_, _>>>()?;
            for mut e in snapshot.items.iter().cloned() {
                if !snapshot.sdk_profiles
                    && e.status == "incompatible"
                    && e.commit.is_empty()
                    && e.manifest["manifest_version"] == 2
                    && profiles::Contract::select(&e.manifest).is_ok()
                {
                    // Only a new catalog can supply missing pins and withdrawal data.
                    e.status = "refresh".into();
                }
                if e.development {
                    // The shared catalog may never supply an installable branch tip.
                    e.commit.clear();
                    if let Some((identity, commit)) = pins.get(&e.id) {
                        if compat::can_pin(&e)
                            && compat::identity(&e) == *identity
                            && catalog::is_sha(commit)
                        {
                            e.commit = commit.clone();
                        }
                    }
                }
                items.push(Listing::upstream(e));
            }
        }
        let mut stmt = c.prepare("SELECT record FROM plugin_installs WHERE life=?1")?;
        for row in stmt.query_map([life], |r| r.get::<_, String>(0))? {
            let install: Install = serde_json::from_str(&row?)?;
            let entry = items
                .iter_mut()
                .find(|e| e.source == install.source && e.id() == install.id());
            if let Some(entry) = entry {
                entry.rollback = install
                    .previous
                    .as_ref()
                    .is_some_and(|prev| prev.offered(entry, upstream));
                if let Some(offers) = &entry.offers {
                    if !install
                        .current
                        .origin
                        .as_ref()
                        .and_then(|o| offers.lookup(o))
                        .is_some_and(|r| r.available())
                    {
                        entry.reason = "已安装版本已撤下，请核对可用更新。".into();
                        entry.status =
                            if offers.selected().is_some() && entry.next_version(&install) {
                                "candidate"
                            } else {
                                "withdrawn"
                            }
                            .into();
                    }
                }
                if let Some(proof) = &install.package().upstream {
                    if entry
                        .remote
                        .as_ref()
                        .is_some_and(|item| proof.matches(item))
                        && install.package().manifest.version == entry.meta.version
                        && entry.remote.as_ref().and_then(compat::tested).is_some()
                    {
                        entry.status = "compatible".into();
                    } else if entry
                        .remote
                        .as_ref()
                        .is_some_and(|item| proof.matches(item))
                        && install.package().manifest.version == entry.meta.version
                        && entry.status == "candidate"
                    {
                        entry.status = "inspected".into();
                        entry.reason = format!(
                            "已完成静态检查，组件需在本机试运行。{}",
                            proof.limitations.join(" · ")
                        );
                    } else if entry
                        .remote
                        .as_ref()
                        .is_some_and(|e| e.development && proof.available(e))
                        && proof.development.is_some()
                    {
                        entry.status = "inspected".into();
                        entry.reason = "已固定开发提交。检查新的提交不会替换当前安装。".into();
                    } else if install.current.offered(entry, upstream) {
                        entry.status = "inspected".into();
                        entry.reason = "当前安装仍在发布目录中。".into();
                    } else if entry.status == "preview" && proof.repository == entry.repository {
                        entry.reason = "开发清单已更新。请固定新提交后核对。".into();
                    } else if matches!(entry.status.as_str(), "candidate" | "compatible")
                        && proof.repository == entry.repository
                        && entry.next_version(&install)
                    {
                        entry.status = "candidate".into();
                        entry.reason = "上游版本已变更，运行已停用。请重新检查并更新。".into();
                    } else {
                        entry.status = "incompatible".into();
                        entry.reason = "已安装的发布版本不再匹配目录，已停用。".into();
                    }
                }
                entry.installed = Some(install);
            } else {
                items.push(Listing {
                    source: if install.source == REGISTRY {
                        REGISTRY
                    } else {
                        MAI
                    },
                    offers: None,
                    meta: install.package().manifest.clone(),
                    repository: String::new(),
                    aliases: vec![],
                    status: "withdrawn".into(),
                    reason: "当前目录已不再提供此版本。".into(),
                    revision: String::new(),
                    remote: None,
                    contract: None,
                    package: None,
                    installed: Some(install),
                    rollback: false,
                });
            }
        }
        Ok(Self {
            items,
            registry,
            revision,
            refreshed,
        })
    }
    fn locate(self, life: &str, key: &str, token: &str) -> Result<Listing, HostError> {
        let row = self
            .items
            .into_iter()
            .find(|i| i.key() == key)
            .ok_or(HostError::NotFound)?;
        if row.token(life) != token {
            return Err(StoreError::Stale.into());
        }
        Ok(row)
    }
}

pub(super) fn search(
    c: &Connection,
    life: &str,
    query: Search,
    python: bool,
    observers: &events::Observers,
    source: dependencies::Source,
    inventory: &storage::Inventory,
) -> Result<Value, HostError> {
    if query.q.chars().count() > 120 {
        return Err(HostError::Bad("搜索词最多 120 个字符。"));
    }
    let q = query.q.trim().to_lowercase();
    let mut list = Market::load(c, life)?;
    list.items.retain(|i| i.matches(&query, &q));
    let sort = query.sort.as_deref().unwrap_or("default");
    list.items.sort_by_cached_key(|i| {
        (
            sort == "installed" && i.installed.is_none(),
            if sort == "name" {
                0
            } else {
                match i.status.as_str() {
                    "compatible" => 0,
                    "inspected" => 1,
                    "candidate" | "preview" => 2,
                    _ => 3,
                }
            },
            sort == "default" && i.source != NATIVE,
            i.meta.name.to_lowercase(),
            i.key(),
        )
    });
    let total = list.items.len();
    let page = query.page.unwrap_or(1).max(1);
    let rows = list
        .items
        .iter()
        .skip((page - 1).saturating_mul(PAGE))
        .take(PAGE)
        .map(|i| {
            let mut view = i.view(life, observers, source)?;
            let mut report = i.report(c, life, python)?;
            view["health"] = report["health"].take();
            view["has_history"] =
                json!(report["entries"].as_array().is_some_and(|e| !e.is_empty()));
            view["storage"] = json!(
                i.installed
                    .as_ref()
                    .and_then(|install| inventory.summary(install, None))
            );
            view["restorable"] = json!(inventory.retained(Some(i)));
            Ok(view)
        })
        .collect::<Result<Vec<_>, HostError>>()?;
    Ok(
        json!({"registry":list.registry,"retained":inventory.retained(None),"items":rows,"page":page,"page_size":PAGE,"total":total,"revision":list.revision,
        "refreshed_at":list.refreshed,"python":python}),
    )
}

pub(super) fn history(
    c: &Connection,
    life: &str,
    key: &str,
    token: &str,
    python: bool,
) -> Result<Value, HostError> {
    Market::load(c, life)?
        .locate(life, key, token)?
        .report(c, life, python)
}

pub(super) fn preview_candidate(
    c: &Connection,
    life: &str,
    m: &Manage,
) -> Result<catalog::Entry, HostError> {
    if m.action != "pin" || !m.confirm || m.config.is_some() || m.dependency_source.is_some() {
        return Err(HostError::Forbidden);
    }
    let item = Market::load(c, life)?.locate(life, &m.key, &m.version_token)?;
    item.remote
        .filter(compat::can_pin)
        .ok_or(HostError::Forbidden)
}

pub(super) fn pin(c: &Connection, life: &str, m: &Manage, commit: &str) -> Result<(), HostError> {
    let item = preview_candidate(c, life, m)?;
    if !catalog::is_sha(commit) {
        return Err(HostError::Forbidden);
    }
    c.execute("INSERT OR REPLACE INTO plugin_previews(life,plugin,identity,commit_sha) VALUES(?1,?2,?3,?4)",
        params![life,item.id,compat::identity(&item),commit.to_ascii_lowercase()])?;
    Ok(())
}

pub(super) enum Fetch {
    Mai(Box<catalog::Entry>),
    Published(Box<registry::Release>, String),
}
impl Fetch {
    pub fn load(self, python: Option<&Path>) -> Result<Package, HostError> {
        match self {
            Self::Mai(item) => compat::checked_release(&item, python),
            Self::Published(p, revision) => p.load(&revision),
        }
    }
}

pub(super) fn requested_release(
    c: &Connection,
    life: &str,
    m: &Manage,
) -> Result<Option<Fetch>, HostError> {
    let item = Market::load(c, life)?.locate(life, &m.key, &m.version_token)?;
    if matches!(item.source, MAI | REGISTRY)
        && ((m.action == "install" && item.installed.is_none())
            || (m.action == "update" && item.upgrade()))
    {
        if m.action == "install" && installed(c, life, item.id())?.is_some() {
            return Err(HostError::Bad(
                "相同 ID 的另一个来源已安装。请先核对来源并卸载旧包。",
            ));
        }
        if let Some(offers) = item.offers {
            let release = offers.selected().ok_or(HostError::Forbidden)?.clone();
            return Ok(Some(Fetch::Published(Box::new(release), offers.revision)));
        }
        return item
            .remote
            .filter(compat::eligible)
            .map(|e| Some(Fetch::Mai(Box::new(e))))
            .ok_or(HostError::Forbidden);
    }
    Ok(None)
}

pub(super) fn checked_change(
    c: &Connection,
    life: &str,
    m: &Manage,
    fetched: Option<Package>,
    inventory: &storage::Inventory,
) -> Result<(Package, Value), HostError> {
    let mut row = Market::load(c, life)?.locate(life, &m.key, &m.version_token)?;
    let (package, origin) = match m.action.as_str() {
        "rollback" if row.rollback && fetched.is_none() => {
            let previous = row
                .installed
                .as_mut()
                .and_then(|i| i.previous.take())
                .ok_or(StoreError::Stale)?;
            (previous.package, previous.origin)
        }
        "update" if row.upgrade() => {
            let package = fetched
                .or_else(|| row.package.take())
                .ok_or(HostError::Forbidden)?;
            let origin = row.validate_target(&package)?;
            (package, origin)
        }
        _ => return Err(StoreError::Stale.into()),
    };
    let old = row.installed.ok_or(HostError::NotFound)?;
    old.check()?;
    let mut changes = review::compare(
        old.package(),
        old.current.origin.as_ref().map(|o| &o.release),
        &package,
        origin.as_ref().map(|o| &o.release),
    )?;
    changes["storage"] = json!(inventory.summary(&old, Some((&package, origin.as_ref()))));
    Ok((package, changes))
}

pub(super) fn attempt(
    c: &Connection,
    life: &str,
    data: &Manage,
) -> Result<Option<Record>, HostError> {
    match data.action.as_str() {
        "reload" | "prepare" | "enable" => {
            let item = Market::load(c, life)?.locate(life, &data.key, &data.version_token)?;
            Ok(item
                .installed
                .as_ref()
                .map(|install| Record::action(life, install, &data.action)))
        }
        _ => Ok(None),
    }
}

pub(super) fn for_dependencies(
    c: &Connection,
    life: &str,
    m: &Manage,
) -> Result<Package, HostError> {
    let row = Market::load(c, life)?.locate(life, &m.key, &m.version_token)?;
    if !matches!(row.status.as_str(), "compatible" | "inspected")
        || m.action != "prepare"
        || !m.confirm
        || m.config.is_some()
        || m.dependency_source.is_none()
    {
        return Err(HostError::Forbidden);
    }
    let item = row
        .installed
        .filter(|i| !i.enabled && !i.package().manifest.dependencies.is_empty())
        .ok_or(HostError::Forbidden)?;
    item.check()?;
    Ok(item.current.package)
}

pub(super) fn for_debug(
    c: &Connection,
    life: &str,
    key: &str,
    token: &str,
) -> Result<Install, HostError> {
    let item = Market::load(c, life)?.locate(life, key, token)?;
    if !matches!(item.status.as_str(), "compatible" | "inspected") {
        return Err(HostError::Forbidden);
    }
    let i = item
        .installed
        .filter(|i| i.enabled)
        .ok_or(HostError::Forbidden)?;
    i.check()?;
    Ok(i)
}

fn save(c: &Connection, life: &str, install: &Install) -> Result<(), HostError> {
    c.execute(
        "INSERT OR REPLACE INTO plugin_installs(life,plugin,record) VALUES(?1,?2,?3)",
        params![life, install.id(), serde_json::to_string(install)?],
    )?;
    Ok(())
}

pub(super) fn manage(
    c: &Connection,
    life: &str,
    m: Manage,
    fetched: Option<Package>,
    host: &Host,
    staged: Option<dependencies::Environment>,
    inventory: &storage::Inventory,
) -> Result<(String, Vec<dependencies::Environment>), HostError> {
    m.check_data_policy()?;
    let mut retired = Vec::new();
    if (m.action == "prepare") != m.dependency_source.is_some() {
        return Err(HostError::Forbidden);
    }
    let mut row = Market::load(c, life)?.locate(life, &m.key, &m.version_token)?;
    let id = row.id().to_owned();
    let rollback = m.action == "rollback" && row.rollback && m.confirm;
    let origin = if rollback {
        let expected = row
            .installed
            .as_ref()
            .and_then(|i| i.previous.as_ref())
            .ok_or(StoreError::Stale)?;
        if fetched.as_ref().ok_or(HostError::ReviewExpired)?.digest()?
            != expected.package.digest()?
        {
            return Err(StoreError::Stale.into());
        }
        None
    } else {
        fetched
            .as_ref()
            .map(|p| row.validate_target(p))
            .transpose()?
            .flatten()
    };
    if !matches!(row.status.as_str(), "compatible" | "inspected")
        && !(row.status == "candidate" && matches!(m.action.as_str(), "install" | "update"))
        && !matches!(m.action.as_str(), "remove" | "disable" | "clear_data")
        && !rollback
    {
        return Err(HostError::Forbidden);
    }
    let upgrade = row.upgrade();
    let mut install = match m.action.as_str() {
        "install" if row.installed.is_none() => {
            if installed(c, life, &id)?.is_some() {
                return Err(HostError::Bad(
                    "相同 ID 的另一个来源已安装。请先核对来源并卸载旧包。",
                ));
            }
            let p = row.package.or(fetched).ok_or(HostError::Forbidden)?;
            if p.manifest.id != id {
                return Err(HostError::Forbidden);
            }
            let config = p.manifest.defaults();
            Install {
                source: row.source.into(),
                current: Revision {
                    origin,
                    package: p,
                    config,
                    environment: None,
                },
                previous: None,
                enabled: false,
                generation: String::new(),
                storage_id: uuid::Uuid::new_v4().to_string(),
            }
        }
        "remove" if m.confirm && row.installed.is_some() && m.config.is_none() => {
            inventory.remove(
                c,
                life,
                row.installed.as_ref().ok_or(StoreError::Stale)?,
                m.data_policy,
            )?;
            c.execute(
                "DELETE FROM plugin_installs WHERE life=?1 AND plugin=?2",
                params![life, id],
            )?;
            if let Some(item) = row.installed.take() {
                Record::action(life, &item, "remove").save(c, Status::Ok)?;
                retired.extend(item.current.environment);
                retired.extend(item.previous.and_then(|r| r.environment));
            }
            return Ok((id, retired));
        }
        action => {
            let mut item = row.installed.take().ok_or(HostError::Forbidden)?;
            match action {
                "prepare" if m.confirm && !item.enabled && m.config.is_none() => {
                    let environment = staged.ok_or(HostError::Forbidden)?;
                    retired.extend(item.current.environment.replace(environment));
                    host.environments
                        .verify(&item, host.python().ok_or(dependencies::MISSING)?)?;
                }
                "enable" if m.confirm && !item.enabled && host.python().is_some() => {
                    host.environments
                        .verify(&item, host.python().ok_or(dependencies::MISSING)?)?;
                    item.enabled = true;
                }
                "reload" if m.confirm && item.enabled && m.config.is_none() => {
                    // Workers are per invocation. Verify the exact files and
                    // rotate the grant so no previous callback can commit.
                    host.environments
                        .verify(&item, host.python().ok_or(HostError::Bad(NO_PYTHON))?)?;
                }
                "disable" if item.enabled => item.enabled = false,
                "clear_data" if m.confirm && m.config.is_none() => {
                    storage::clear(c, life, &mut item)?;
                    item.enabled = false;
                }
                "configure" if m.config.is_some() => {}
                "update" if upgrade && m.confirm => {
                    let p = fetched.ok_or(HostError::ReviewExpired)?;
                    let next = Revision {
                        origin,
                        config: p.manifest.defaults(),
                        environment: None,
                        package: p,
                    };
                    retired.extend(item.previous.take().and_then(|r| r.environment));
                    inventory.replace(c, life, &mut item, &next, m.data_policy)?;
                    item.previous = Some(std::mem::replace(&mut item.current, next));
                    item.enabled = false;
                }
                "rollback" if rollback => {
                    retired.extend(item.current.environment.take());
                    let next = item.previous.take().ok_or(StoreError::Stale)?;
                    inventory.replace(c, life, &mut item, &next, m.data_policy)?;
                    item.current = next;
                    item.enabled = false;
                    // A missing or changed Python environment can be prepared
                    // again without downloading the plugin or losing its settings.
                    if item.environment().is_some()
                        && !host
                            .python()
                            .is_some_and(|python| host.environments.verify(&item, python).is_ok())
                    {
                        retired.extend(item.current.environment.take());
                    }
                }
                _ => return Err(HostError::Bad("插件状态、确认或 Python 环境不满足该操作。")),
            }
            item
        }
    };
    if let Some(token) = m.restore_token.as_deref() {
        inventory.restore(c, life, &mut install, token)?;
    }
    if let Some(config) = m.config {
        if !matches!(m.action.as_str(), "configure" | "enable") {
            return Err(HostError::Forbidden);
        }
        install.current.config = config;
    }
    install.generation = uuid::Uuid::new_v4().to_string();
    install.check()?;
    save(c, life, &install)?;
    let kind = if m.restore_token.is_some() {
        "restore"
    } else {
        m.action.as_str()
    };
    Record::action(life, &install, kind).save(c, Status::Ok)?;
    Ok((id, retired))
}
