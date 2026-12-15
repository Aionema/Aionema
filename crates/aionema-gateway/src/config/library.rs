//! Named providers own credentials. Library models project into the existing
//! profile registry, so all callers use the same permission and version checks.
use super::*;
use aionema_life::LifeId;
use aionema_runtime::{provider::Provider, store::StoreError};
use reqwest::Url;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::time::Duration;

const INVALID: HostError = HostError::Bad("请检查供应商名称、协议、API 地址与密钥。");
const INVALID_MODEL: HostError = HostError::Bad("请检查模型名称、模型 ID、参数与供应商协议。");
const CHANGED: HostError = HostError::Bad("供应商地址或协议已变化，请重新输入密钥。");
const OFFLINE: HostError =
    HostError::Bad("未能读取模型列表。请检查供应商配置，或手动填写模型 ID。");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProviderEdit {
    pub life: LifeId,
    id: Option<String>,
    generation: Option<String>,
    name: String,
    provider: Provider,
    base_url: Option<String>,
    key: Option<String>,
    #[serde(default)]
    clear_key: bool,
    #[serde(default)]
    defaults: Parameters,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ModelEdit {
    pub life: LifeId,
    provider_id: String,
    provider_generation: String,
    previous_name: Option<String>,
    generation: Option<String>,
    name: String,
    model: String,
    chat_token_field: Option<String>,
    #[serde(default)]
    overrides: Parameters,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RemoveProvider {
    pub life: LifeId,
    id: String,
    generation: String,
    confirm: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RemoveModel {
    pub life: LifeId,
    name: String,
    generation: String,
    confirm: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Discover {
    pub life: LifeId,
    pub id: String,
    pub generation: String,
}

// No serialization or Debug implementation on credential-bearing records.
#[derive(PartialEq)]
pub(crate) struct Account {
    name: String,
    protocol: String,
    base_url: String,
    defaults: Parameters,
    key: Option<String>,
}

fn stamp() -> String {
    Uuid::new_v4().simple().to_string()
}

fn label(s: &str, limit: usize) -> bool {
    !s.is_empty() && s.trim() == s && s.len() <= limit && !s.chars().any(char::is_control)
}

fn api_base(protocol: Provider, custom: Option<&str>) -> Result<String, HostError> {
    let base = custom
        .filter(|s| !s.is_empty())
        .or_else(|| protocol.base())
        .ok_or(INVALID)?;
    if !label(base, 2048) {
        return Err(INVALID);
    }
    let url = Url::parse(base).map_err(|_| INVALID)?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(INVALID);
    }
    Ok(url.into())
}

pub(crate) fn account(c: &Connection, id: &str, generation: &str) -> Result<Account, HostError> {
    let (name, protocol, base_url, defaults, key) = c
        .query_row(
            "SELECT name,provider,base_url,defaults,secret FROM model_providers
         WHERE id=?1 AND generation=?2",
            params![id, generation],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get::<_, String>(3)?,
                    r.get(4)?,
                ))
            },
        )
        .optional()?
        .ok_or(StoreError::Stale)?;
    Ok(Account {
        name,
        protocol,
        base_url,
        defaults: serde_json::from_str(&defaults)?,
        key,
    })
}

impl Account {
    fn project(&self, mut config: Value) -> Result<Value, HostError> {
        config["provider"] = json!(self.protocol);
        config["base_url"] = json!(self.base_url);
        let fields = config.as_object_mut().ok_or(INVALID_MODEL)?;
        fields.remove("api_key_env");
        if self.key.is_some() {
            fields.insert("api_key_env".into(), json!("AIONEMA_PROFILE_SECRET"));
        }
        let profiles: Profiles = serde_json::from_value(json!({"providers":{"validate":config}}))
            .map_err(|_| INVALID_MODEL)?;
        // Validate the effective protocol and credential without sending anything.
        profiles
            .connect_with("validate", vec![], |_| self.key.clone())
            .map_err(|_| INVALID_MODEL)?;
        Ok(config)
    }
}

/// The caller holds the same settings writer lock across all child rotations.
pub(crate) fn save_provider(c: &Connection, input: ProviderEdit) -> Result<(), HostError> {
    input.defaults.validate()?;
    if !label(&input.name, 80)
        || (input.defaults.reasoning_summary.is_some()
            && !input.provider.supports_reasoning_summary())
    {
        return Err(INVALID);
    }
    let protocol = input.provider.name();
    let base_url = api_base(input.provider, input.base_url.as_deref())?;
    let (id, previous) = match (input.id, input.generation) {
        (Some(id), Some(revision)) => {
            let old = account(c, &id, &revision)?;
            (id, Some(old))
        }
        (None, None) => (stamp(), None),
        _ => return Err(StoreError::Stale.into()),
    };
    if c.query_row(
        "SELECT EXISTS(SELECT 1 FROM model_providers WHERE name=?1 AND id<>?2)",
        params![input.name, id],
        |r| r.get::<_, bool>(0),
    )? {
        return Err(HostError::Bad("该供应商名称已存在。"));
    }
    let fresh = input.key.filter(|s| !s.is_empty());
    let key = match (fresh, input.clear_key) {
        (Some(_), true) => return Err(INVALID),
        (Some(k), false) if k.len() <= 8192 && k.bytes().all(|b| b.is_ascii_graphic()) => Some(k),
        (Some(_), false) => return Err(INVALID),
        (None, true) => None,
        (None, false) => match previous.as_ref() {
            Some(old)
                if old.key.is_some() && (old.protocol != protocol || old.base_url != base_url) =>
            {
                return Err(CHANGED);
            }
            other => other.and_then(|old| old.key.clone()),
        },
    };
    if key.is_none() && input.provider != Provider::OpenaiCompatible {
        return Err(INVALID);
    }
    let account = Account {
        name: input.name,
        protocol: protocol.into(),
        base_url,
        defaults: input.defaults,
        key,
    };
    if previous.as_ref() == Some(&account) {
        return Ok(());
    }
    c.execute(
        "INSERT INTO model_providers(id,generation,name,provider,base_url,defaults,secret)
         VALUES(?1,?2,?3,?4,?5,?6,?7)
         ON CONFLICT(id) DO UPDATE SET generation=excluded.generation,name=excluded.name,
         provider=excluded.provider,base_url=excluded.base_url,defaults=excluded.defaults,secret=excluded.secret",
        params![id,stamp(),account.name,account.protocol,account.base_url,serde_json::to_string(&account.defaults)?,account.key],
    )?;
    let children = {
        let mut stmt = c.prepare(
            "SELECT p.name,p.config FROM profiles p JOIN provider_models m ON m.name=p.name
             WHERE m.provider_id=?1",
        )?;
        stmt.query_map([&id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (name, encoded) in children {
        let config = account.project(serde_json::from_str(&encoded)?)?;
        write(c, &id, &name, &config)?;
    }
    Ok(())
}

fn write(c: &Connection, id: &str, name: &str, config: &Value) -> Result<(), HostError> {
    c.execute(
        "INSERT INTO profiles(name,config,secret) VALUES(?1,?2,NULL)
         ON CONFLICT(name) DO UPDATE SET config=excluded.config,secret=NULL",
        params![name, serde_json::to_string(config)?],
    )?;
    c.execute(
        "INSERT INTO profile_versions(name,generation) VALUES(?1,?2)
         ON CONFLICT(name) DO UPDATE SET generation=excluded.generation",
        params![name, stamp()],
    )?;
    c.execute(
        "INSERT INTO provider_models(name,provider_id) VALUES(?1,?2)
         ON CONFLICT(name) DO NOTHING",
        params![name, id],
    )?;
    Ok(())
}

pub(crate) fn save_model(c: &Connection, input: ModelEdit) -> Result<(), HostError> {
    if !label(&input.name, 80) || !label(&input.model, 256) {
        return Err(INVALID_MODEL);
    }
    let owner = account(c, &input.provider_id, &input.provider_generation)?;
    let mut fields = json!({"model":input.model});
    if let Some(field) = input.chat_token_field {
        fields["chat_token_field"] = json!(field);
    }
    let config = owner.project(input.overrides.apply_to(fields)?)?;
    let existing = match (&input.previous_name, &input.generation) {
        (Some(old), Some(generation)) => {
            let encoded: String = c
                .query_row(
                    "SELECT p.config FROM profiles p JOIN profile_versions v ON p.name=v.name
                 JOIN provider_models m ON p.name=m.name
                 WHERE p.name=?1 AND v.generation=?2 AND m.provider_id=?3",
                    params![old, generation, input.provider_id],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or(StoreError::Stale)?;
            if old == &input.name && config == serde_json::from_str::<Value>(&encoded)? {
                return Ok(());
            }
            Some(old)
        }
        (None, None) => None,
        _ => return Err(StoreError::Stale.into()),
    };
    if existing != Some(&input.name) {
        if c.query_row(
            "SELECT EXISTS(SELECT 1 FROM profiles WHERE name=?1)",
            [&input.name],
            |r| r.get::<_, bool>(0),
        )? {
            return Err(HostError::Bad("模型名称已存在，请选择另一个本地名称。"));
        }
        if let Some(old) = existing {
            c.execute("DELETE FROM profiles WHERE name=?1", [old])?;
        }
    }
    write(c, &input.provider_id, &input.name, &config)
}

pub(crate) fn remove_model(c: &Connection, input: RemoveModel) -> Result<(), HostError> {
    if !input.confirm {
        return Err(HostError::Forbidden);
    }
    let count = c.execute(
        "DELETE FROM profiles WHERE name=?1 AND EXISTS(
         SELECT 1 FROM profile_versions v WHERE v.name=?1 AND v.generation=?2)",
        params![input.name, input.generation],
    )?;
    if count != 1 {
        return Err(StoreError::Stale.into());
    }
    Ok(())
}

pub(crate) fn remove_provider(c: &Connection, input: RemoveProvider) -> Result<(), HostError> {
    if !input.confirm {
        return Err(HostError::Forbidden);
    }
    account(c, &input.id, &input.generation)?;
    if c.query_row(
        "SELECT EXISTS(SELECT 1 FROM provider_models WHERE provider_id=?1)",
        [&input.id],
        |r| r.get::<_, bool>(0),
    )? {
        return Err(HostError::Bad("请先移除该供应商下的模型。"));
    }
    c.execute(
        "DELETE FROM model_providers WHERE id=?1 AND generation=?2",
        params![input.id, input.generation],
    )?;
    Ok(())
}

pub(crate) fn view(
    c: &Connection,
    life: LifeId,
    assigned: &BTreeMap<String, Vec<&str>>,
) -> Result<Value, HostError> {
    let mut stmt = c.prepare(
        "SELECT s.id,s.generation,s.name,s.provider,s.base_url,s.secret IS NOT NULL,s.defaults,
             (SELECT count(*) FROM provider_models m WHERE m.provider_id=s.id)
         FROM model_providers s ORDER BY s.name",
    )?;
    let mut rows = stmt.query([])?;
    let mut providers = Vec::new();
    while let Some(r) = rows.next()? {
        let defaults: Parameters = serde_json::from_str(&r.get::<_, String>(6)?)?;
        providers.push(
            json!({"id":r.get::<_,String>(0)?,"generation":r.get::<_,String>(1)?,
            "name":r.get::<_,String>(2)?,"provider":r.get::<_,String>(3)?,
            "base_url":r.get::<_,String>(4)?,"has_key":r.get::<_,bool>(5)?,
            "defaults":defaults,"model_count":r.get::<_,i64>(7)?}),
        );
    }
    let mut stmt = c.prepare(
        "SELECT p.name,v.generation,p.config,m.provider_id,
           CASE WHEN m.provider_id IS NULL THEN p.secret IS NOT NULL ELSE s.secret IS NOT NULL END
         FROM profiles p JOIN profile_versions v ON p.name=v.name
         LEFT JOIN provider_models m ON p.name=m.name
         LEFT JOIN model_providers s ON s.id=m.provider_id ORDER BY p.name",
    )?;
    let mut rows = stmt.query([])?;
    let mut models = Vec::new();
    while let Some(r) = rows.next()? {
        let name: String = r.get(0)?;
        let config: Value = serde_json::from_str(&r.get::<_, String>(2)?)?;
        let roles = assigned.get(&name).map_or(&[][..], Vec::as_slice);
        models.push(json!({"name":name,"generation":r.get::<_,String>(1)?,
            "provider_id":r.get::<_,Option<String>>(3)?,"provider":config["provider"],
            "base_url":config["base_url"],"model":config["model"],"assigned":roles,
            "has_key":r.get::<_,bool>(4)?,"chat_token_field":config["chat_token_field"],
            "overrides":Parameters::import(&config)?}));
    }
    Ok(json!({"life":life,"providers":providers,"models":models}))
}

impl Account {
    /// One owner-initiated read. Never follow a redirect, forward credentials
    /// via a proxy, or return upstream response bodies and error text.
    pub(crate) fn discover(&self) -> Result<Value, HostError> {
        const LIMIT: u64 = 1024 * 1024;
        const MAX_IDS: usize = 512;
        let mut url = Url::parse(&self.base_url).map_err(|_| INVALID)?;
        url.path_segments_mut()
            .map_err(|_| INVALID)?
            .pop_if_empty()
            .push("models");
        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(12))
            .build()
            .map_err(|_| OFFLINE)?;
        let gemini = self.protocol == "gemini";
        let mut request = client.get(url).header("Accept", "application/json");
        if let Some(key) = &self.key {
            if gemini {
                let mut value = reqwest::header::HeaderValue::from_str(key).map_err(|_| INVALID)?;
                value.set_sensitive(true);
                request = request.header("x-goog-api-key", value);
            } else {
                request = request.bearer_auth(key);
            }
        }
        let response = request.send().map_err(|_| OFFLINE)?;
        if !response.status().is_success() {
            return Err(OFFLINE);
        }
        let mut bytes = Vec::new();
        response
            .take(LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| OFFLINE)?;
        if bytes.len() as u64 > LIMIT {
            return Err(OFFLINE);
        }
        let data: Value = serde_json::from_slice(&bytes).map_err(|_| OFFLINE)?;
        let list = data[if gemini { "models" } else { "data" }]
            .as_array()
            .ok_or(OFFLINE)?;
        let mut ids = BTreeSet::new();
        let mut truncated = data["has_more"] == true
            || data["nextPageToken"]
                .as_str()
                .is_some_and(|s| !s.is_empty());
        for item in list {
            let Some(name) = item[if gemini { "name" } else { "id" }].as_str() else {
                continue;
            };
            let id = if gemini {
                name.strip_prefix("models/").unwrap_or(name)
            } else {
                name
            };
            if !label(id, 256) || self.key.as_ref().is_some_and(|key| id.contains(key)) {
                continue;
            }
            ids.insert(id);
            if ids.len() > MAX_IDS {
                ids.pop_last();
                truncated = true;
                break;
            }
        }
        Ok(json!({"models":ids,"truncated":truncated}))
    }
}
