//! Profile generations live with credentials. The native ledger holds only pinned references.
use super::*;
use aionema_life::LifeId;
use aionema_runtime::provider::{Profile, tasks::ModelTask};
use aionema_runtime::store::{
    Ledger, StoreError,
    binding::{ModelRef, Registry},
    editor::EditorIdentity,
};
use serde::Deserialize;
use std::collections::BTreeMap;

const INVALID: HostError = HostError::Bad("请核对模型参数范围。");

/// A sparse parameter row. Absence means inherit, including when a user
/// explicitly clears an override that was originally set in the profile.
#[derive(Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Parameters {
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    top_p: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_output_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    timeout_seconds: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) reasoning_summary: Option<bool>,
}

impl Parameters {
    fn inherit(&self, parent: &Parameters) -> Parameters {
        Self {
            temperature: self.temperature.or(parent.temperature),
            top_p: self.top_p.or(parent.top_p),
            max_output_tokens: self.max_output_tokens.or(parent.max_output_tokens),
            timeout_seconds: self.timeout_seconds.or(parent.timeout_seconds),
            reasoning_summary: self.reasoning_summary.or(parent.reasoning_summary),
            reasoning_effort: self
                .reasoning_effort
                .clone()
                .or_else(|| parent.reasoning_effort.clone()),
        }
    }

    pub(super) fn apply_to(mut self, mut config: Value) -> Result<Value, HostError> {
        self.validate()?;
        if let Some(effort) = self.reasoning_effort.take() {
            config["reasoning"] = json!({"effort":effort});
        }
        if let Value::Object(fields) = serde_json::to_value(self)? {
            config.as_object_mut().ok_or(INVALID)?.extend(fields);
        }
        Ok(config)
    }

    pub(super) fn import(config: &Value) -> Result<Self, HostError> {
        serde_json::from_value(json!({
            "temperature":config["temperature"],
            "top_p":config["top_p"],
            "max_output_tokens":config["max_output_tokens"],
            "timeout_seconds":config["timeout_seconds"],
            "reasoning_summary":config["reasoning_summary"],
            "reasoning_effort":config["reasoning"]["effort"]
        }))
        .map_err(|_| INVALID)
    }

    pub(crate) fn validate(&self) -> Result<(), HostError> {
        if self.temperature.is_some_and(|x| !(0.0..=2.0).contains(&x))
            || self.top_p.is_some_and(|x| !(0.0..=1.0).contains(&x))
            || self
                .max_output_tokens
                .is_some_and(|x| !(1..=131072).contains(&x))
            || self
                .timeout_seconds
                .is_some_and(|x| !(1..=600).contains(&x))
            || self.reasoning_effort.as_ref().is_some_and(|s| {
                s.len() > 32
                    || !s.starts_with(|c: char| c.is_ascii_alphanumeric())
                    || !s
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
            })
        {
            return Err(INVALID);
        }
        Ok(())
    }
}

#[derive(Deserialize, Serialize)]
struct Override {
    generation: String,
    values: Parameters,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct ModelTuning {
    #[serde(skip)]
    pub version: i64,
    pub defaults: BTreeMap<String, Parameters>,
    overrides: BTreeMap<String, Override>,
    #[serde(default)]
    role_overrides: BTreeMap<String, BTreeMap<String, Override>>,
}

pub(crate) struct TunedProfile {
    base: Value,
    profile: Profile,
    pub overrides: Parameters,
    pub provider_defaults: Parameters,
    pub role_overrides: BTreeMap<String, Parameters>,
}

impl ModelTuning {
    pub fn read(c: &Connection, life: LifeId) -> Result<Self, HostError> {
        let version = Settings::tuning_version(c, life)?;
        let mut keys = ["chat", "replyer", "learner"]
            .into_iter()
            .chain(ModelTask::ALL.map(ModelTask::as_str));
        if version == 0 {
            let defaults = keys
                .map(|task| (task.to_owned(), Parameters::default()))
                .collect();
            return Ok(Self {
                version,
                defaults,
                overrides: BTreeMap::new(),
                role_overrides: BTreeMap::new(),
            });
        }
        let record: String = c.query_row(
            "SELECT record FROM model_tuning WHERE life=?1 AND version=?2",
            params![life.to_string(), version],
            |r| r.get(0),
        )?;
        let mut settings: Self = serde_json::from_str(&record)?;
        settings.defaults.entry("replyer".into()).or_default();
        settings.defaults.entry("learner".into()).or_default();
        if settings.defaults.len() != 3 + ModelTask::ALL.len()
            || !keys.all(|key| settings.defaults.contains_key(key))
        {
            return Err(INVALID);
        }
        settings.version = version;
        Ok(settings)
    }

    pub fn profile(&self, c: &Connection, pin: &ModelRef) -> Result<TunedProfile, HostError> {
        let (encoded,defaults): (String,Option<String>) = c
            .query_row(
                "SELECT p.config,s.defaults FROM profiles p JOIN profile_versions v ON p.name=v.name
                 LEFT JOIN provider_models m ON m.name=p.name
                 LEFT JOIN model_providers s ON s.id=m.provider_id
                 WHERE p.name=?1 AND v.generation=?2",
                params![pin.name, pin.generation],
                |r| Ok((r.get(0)?,r.get(1)?)),
            )
            .optional()?
            .ok_or(StoreError::Stale)?;
        let mut base: Value = serde_json::from_str(&encoded)?;
        let overrides = match self.overrides.get(&pin.name) {
            Some(row) if row.generation == pin.generation => row.values.clone(),
            _ => Parameters::import(&base)?,
        };
        let fields = base.as_object_mut().ok_or(INVALID)?;
        for field in [
            "temperature",
            "top_p",
            "max_output_tokens",
            "timeout_seconds",
            "reasoning",
            "reasoning_summary",
        ] {
            fields.remove(field);
        }
        let profile = serde_json::from_value(base.clone())?;
        let role_overrides = ["chat", "replyer", "learner"]
            .into_iter()
            .map(|role| {
                let values = self
                    .role_overrides
                    .get(&pin.name)
                    .and_then(|roles| roles.get(role))
                    .filter(|row| row.generation == pin.generation)
                    .map(|r| r.values.clone())
                    .unwrap_or_default();
                (role.to_string(), values)
            })
            .collect();
        Ok(TunedProfile {
            base,
            profile,
            overrides,
            provider_defaults: defaults
                .as_deref()
                .map(serde_json::from_str)
                .transpose()?
                .unwrap_or_default(),
            role_overrides,
        })
    }

    /// The output budget inherited when visual memory has no specific override.
    pub(crate) fn vision_output_tokens(
        &self,
        c: &Connection,
        pin: &ModelRef,
    ) -> Result<u32, HostError> {
        self.profile(c, pin)?
            .effective(self, Some(ModelTask::Vision))
            .max_output_tokens
            .ok_or(INVALID)
    }

    pub fn set_default(&mut self, task: &str, values: Parameters) -> Result<(), HostError> {
        if values.reasoning_summary.is_some() && !matches!(task, "chat" | "replyer") {
            return Err(INVALID);
        }
        let row = self.defaults.get_mut(task).ok_or(INVALID)?;
        if matches!(task, "text_embedding" | "image_embedding")
            && (values.temperature.is_some()
                || values.top_p.is_some()
                || values.max_output_tokens.is_some()
                || values.reasoning_effort.is_some())
        {
            return Err(HostError::Bad("嵌入任务仅支持超时时间。"));
        }
        *row = values;
        Ok(())
    }

    pub fn set_override(
        &mut self,
        c: &Connection,
        pin: &ModelRef,
        role: Option<&str>,
        values: Parameters,
    ) -> Result<(), HostError> {
        let model = self.profile(c, pin)?;
        if values.reasoning_summary.is_some() && !model.profile.supports_reasoning_summary() {
            return Err(INVALID);
        }
        if values
            .reasoning_effort
            .as_ref()
            .is_some_and(|effort| !model.profile.supports_reasoning_effort(effort))
        {
            return Err(HostError::Bad("该模型不支持所选思考力度。"));
        }
        let row = Override {
            generation: pin.generation.clone(),
            values,
        };
        match role {
            Some("learner") if row.values.reasoning_summary.is_some() => return Err(INVALID),
            Some(role @ ("chat" | "replyer" | "learner")) => {
                self.role_overrides
                    .entry(pin.name.clone())
                    .or_default()
                    .insert(role.into(), row);
            }
            None => {
                self.overrides.insert(pin.name.clone(), row);
            }
            _ => return Err(INVALID),
        }
        Ok(())
    }

    pub fn save(&mut self, c: &Connection, life: LifeId) -> Result<(), HostError> {
        let next = self.version.checked_add(1).ok_or(StoreError::Stale)?;
        let rows = c.execute(
            "INSERT INTO model_tuning(life,version,record) VALUES (?1,?2,?3)
             ON CONFLICT(life) DO UPDATE SET version=excluded.version,record=excluded.record
             WHERE model_tuning.version=?4",
            params![
                life.to_string(),
                next,
                serde_json::to_string(self)?,
                self.version
            ],
        )?;
        if rows != 1 {
            return Err(StoreError::Stale.into());
        }
        self.version = next;
        Ok(())
    }
}

impl TunedProfile {
    pub fn efforts(&self) -> Option<Vec<&'static str>> {
        (self.base["provider"] != "openai_compatible").then(|| {
            ["none", "minimal", "low", "medium", "high", "xhigh", "max"]
                .into_iter()
                .filter(|v| self.profile.supports_reasoning_effort(v))
                .collect()
        })
    }

    /// None denotes ordinary generation, including studies and comparisons.
    pub fn effective(&self, tuning: &ModelTuning, task: Option<ModelTask>) -> Parameters {
        let Some(task) = task else {
            return self.chat_parameters(tuning, false);
        };
        let defaults = &tuning.defaults[task.as_str()];
        let own = self.overrides.inherit(&self.provider_defaults);
        let mut values = Parameters {
            timeout_seconds: own
                .timeout_seconds
                .or(defaults.timeout_seconds)
                .or(Some(60)),
            ..Parameters::default()
        };
        if task == ModelTask::Vision {
            values.temperature = own.temperature.or(defaults.temperature);
            values.top_p = own.top_p.or(defaults.top_p);
            values.max_output_tokens = own
                .max_output_tokens
                .or(defaults.max_output_tokens)
                .or(Some(1024));
            values.reasoning_effort = own
                .reasoning_effort
                .as_ref()
                .or(defaults.reasoning_effort.as_ref())
                .filter(|s| self.profile.supports_reasoning_effort(s))
                .cloned();
        }
        values
    }

    pub fn chat_parameters(&self, tuning: &ModelTuning, replyer: bool) -> Parameters {
        self.role_parameters(tuning, if replyer { "replyer" } else { "chat" })
    }

    pub fn role_parameters(&self, tuning: &ModelTuning, role: &str) -> Parameters {
        let defaults = tuning.defaults[role].inherit(&tuning.defaults["chat"]);
        let mut values = self.role_overrides[role]
            .inherit(&self.overrides)
            .inherit(&self.provider_defaults)
            .inherit(&defaults);
        if role == "learner" || !self.profile.supports_reasoning_summary() {
            values.reasoning_summary = None;
        }
        values.timeout_seconds.get_or_insert(60);
        values.max_output_tokens.get_or_insert(1024);
        values.reasoning_effort = values
            .reasoning_effort
            .filter(|s| self.profile.supports_reasoning_effort(s));
        values
    }

    fn config(
        &self,
        tuning: &ModelTuning,
        task: Option<ModelTask>,
        cap: Option<u32>,
    ) -> Result<Value, HostError> {
        self.apply(self.effective(tuning, task), cap)
    }

    fn apply(&self, mut params: Parameters, cap: Option<u32>) -> Result<Value, HostError> {
        params.validate()?;
        // Experiment budgets constrain the fully merged parameters.
        if let (Some(limit), Some(tokens)) = (cap, params.max_output_tokens.as_mut()) {
            *tokens = (*tokens).min(limit);
        }
        params.apply_to(self.base.clone())
    }

    pub fn fingerprint(
        &self,
        tuning: &ModelTuning,
        task: ModelTask,
    ) -> Result<Option<String>, HostError> {
        let profile: Profile = serde_json::from_value(self.config(tuning, Some(task), None)?)?;
        Ok(profile.task_fingerprint(task).ok())
    }
}

impl Settings {
    pub(crate) fn tuning_version(conn: &Connection, life: LifeId) -> Result<i64, HostError> {
        Ok(conn
            .query_row(
                "SELECT version FROM model_tuning WHERE life=?1",
                [life.to_string()],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0))
    }
    fn native(&self) -> Result<Ledger, HostError> {
        let dir = self
            .conn
            .path()
            .and_then(|p| Path::new(p).parent())
            .ok_or(HostError::Bad("missing settings directory"))?;
        Ok(Ledger::open(crate::life_path(dir))?)
    }
    pub(crate) fn registry(conn: &Connection) -> Result<Registry, HostError> {
        let registry = {
            let mut query=conn.prepare("SELECT p.name,v.generation,json_extract(p.config,'$.provider'),json_extract(p.config,'$.model')
                FROM profiles p JOIN profile_versions v ON p.name=v.name")?;
            query
                .query_map([], |r| {
                    let name: String = r.get(0)?;
                    Ok((
                        name.clone(),
                        ModelRef {
                            name,
                            generation: r.get(1)?,
                            provider: r.get(2)?,
                            model: r.get(3)?,
                        },
                    ))
                })?
                .collect::<rusqlite::Result<Registry>>()?
        };
        Ok(registry)
    }
    pub(crate) fn with_registry<T>(
        &self,
        ledger: &mut Ledger,
        who: Option<&EditorIdentity>,
        operation: impl FnOnce(&Connection, &Registry, &mut Ledger) -> Result<T, HostError>,
    ) -> Result<T, HostError> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        if let Some(who) = who {
            Self::login_expiry(&tx, who)?;
        }
        let registry = Self::registry(&tx)?;
        ledger.sync_model_registry(&registry, &crate::WallClock)?;
        let value = operation(&tx, &registry, ledger)?;
        tx.commit()?;
        Ok(value)
    }
    pub(crate) fn login_expiry(conn: &Connection, who: &EditorIdentity) -> Result<i64, HostError> {
        conn.query_row(
            "SELECT expires FROM sessions WHERE lower(hex(digest))=?1 AND name=?2 AND expires>?3",
            params![who.login, who.operator, now()],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(HostError::Unauthorized)
    }
    pub(crate) fn connect_pin(
        conn: &Connection,
        life: LifeId,
        profile: &ModelRef,
        scope: &Scope,
        cap: Option<u32>,
    ) -> Result<ApiModel, HostError> {
        Self::connect_scopes(conn, life, profile, vec![scope.clone()], None, cap)
    }
    pub(crate) fn connect_task_pin(
        conn: &Connection,
        life: LifeId,
        profile: &ModelRef,
        task: ModelTask,
    ) -> Result<ApiModel, HostError> {
        Self::connect_scopes(conn, life, profile, vec![], Some(task), None)
    }
    pub(crate) fn connect_scopes(
        conn: &Connection,
        life: LifeId,
        profile: &ModelRef,
        scopes: Vec<Scope>,
        task: Option<ModelTask>,
        cap: Option<u32>,
    ) -> Result<ApiModel, HostError> {
        let tuning = ModelTuning::read(conn, life)?;
        let config = tuning.profile(conn, profile)?.config(&tuning, task, cap)?;
        Self::connect_config(conn, profile, scopes, config)
    }

    pub(crate) fn connect_role(
        role: &str,
        conn: &Connection,
        life: LifeId,
        profile: &ModelRef,
        scopes: Vec<Scope>,
    ) -> Result<ApiModel, HostError> {
        let tuning = ModelTuning::read(conn, life)?;
        let tuned = tuning.profile(conn, profile)?;
        let config = tuned.apply(tuned.role_parameters(&tuning, role), None)?;
        Self::connect_config(conn, profile, scopes, config)
    }

    fn connect_config(
        conn: &Connection,
        profile: &ModelRef,
        scopes: Vec<Scope>,
        config: Value,
    ) -> Result<ApiModel, HostError> {
        let key: Option<String> = conn
            .query_row(
                "SELECT CASE WHEN m.provider_id IS NULL THEN p.secret ELSE s.secret END
                 FROM profiles p JOIN profile_versions v ON v.name=p.name
                 LEFT JOIN provider_models m ON m.name=p.name
                 LEFT JOIN model_providers s ON s.id=m.provider_id
                 WHERE p.name=?1 AND v.generation=?2 AND
                   (m.provider_id IS NULL OR (s.provider=?3 AND s.base_url=?4))",
                params![
                    profile.name,
                    profile.generation,
                    config["provider"].as_str(),
                    config["base_url"].as_str()
                ],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(StoreError::Stale)?;
        let profiles: Profiles =
            serde_json::from_value(json!({"providers":{&profile.name:config}}))?;
        profiles
            .connect_with(&profile.name, scopes, |_| key)
            .map_err(|_| HostError::Bad("invalid selected model profile"))
    }
    pub(crate) fn profiles_for(&self, ledger: &mut Ledger) -> Result<Value, HostError> {
        self.with_registry(ledger, None, |conn, registry, ledger| {
            let state = ledger.snapshot()?;
            let binding = state.global_model_binding();
            let global_model = binding.target.as_ref().map(|target| target.name.as_str());
            let tuning = ModelTuning::read(conn, state.birth().life_id)?;
            let mut items = Vec::new();
            for pin in registry.values() {
                let config = tuning.profile(conn,pin)?.config(&tuning, None, None)?;
                items.push(json!({
                    "name": pin.name, "generation": pin.generation, "provider": pin.provider,
                    "model": pin.model, "base_url": config["base_url"], "reasoning": config["reasoning"]
                }));
            }
            Ok(json!({"global_model": global_model, "global_version": binding.version, "items": items}))
        })
    }
    pub fn profiles(&self) -> Result<Value, HostError> {
        self.profiles_for(&mut self.native()?)
    }
    pub fn select(&self, room: &str, name: Option<&str>) -> Result<(), HostError> {
        let mut ledger = self.native()?;
        let scope = crate::resolve(&ledger, room)?;
        self.with_registry(&mut ledger, None, |_, registry, ledger| {
            let current = ledger.snapshot()?.model_binding(&scope)?;
            let target = name
                .map(|name| {
                    registry
                        .get(name)
                        .cloned()
                        .ok_or(HostError::Bad("unknown profile"))
                })
                .transpose()?;
            ledger.select_room_model(
                &scope,
                current.version,
                target,
                "local operator",
                &crate::WallClock,
            )?;
            Ok(())
        })
    }
    pub(crate) fn bound_model(
        &self,
        ledger: &mut Ledger,
        scope: &Scope,
    ) -> Result<(i64, Option<ApiModel>), HostError> {
        self.with_registry(ledger, None, |conn, _, ledger| {
            let snapshot = ledger.snapshot()?;
            let current = snapshot.model_binding(scope)?;
            let model = current
                .target
                .as_ref()
                .map(|p| Self::connect_pin(conn, snapshot.birth().life_id, p, scope, None))
                .transpose()?;
            Ok((
                current.version,
                model.map(|m| m.with_prompts(snapshot.model_prompts())),
            ))
        })
    }
    pub fn model(&self, scope: &Scope) -> Result<Option<ApiModel>, HostError> {
        Ok(self.bound_model(&mut self.native()?, scope)?.1)
    }
}
