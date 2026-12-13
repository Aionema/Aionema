//! Profile generations live with credentials. The native ledger holds only pinned references.
use super::*;
use aionema_runtime::store::{
    Ledger, StoreError,
    binding::{ModelRef, Registry},
    editor::EditorIdentity,
};

impl Settings {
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
        profile: &ModelRef,
        scope: &Scope,
        cap: Option<u32>,
    ) -> Result<ApiModel, HostError> {
        Self::connect_scopes(conn, profile, vec![scope.clone()], cap)
    }
    pub(crate) fn connect_task_pin(
        conn: &Connection,
        profile: &ModelRef,
    ) -> Result<ApiModel, HostError> {
        Self::connect_scopes(conn, profile, vec![], None)
    }
    fn connect_scopes(
        conn: &Connection,
        profile: &ModelRef,
        scopes: Vec<Scope>,
        cap: Option<u32>,
    ) -> Result<ApiModel, HostError> {
        let (encoded, key): (String, Option<String>) = conn
            .query_row(
                "SELECT p.config,p.secret FROM profiles p JOIN profile_versions v ON v.name=p.name
            WHERE p.name=?1 AND v.generation=?2",
                params![profile.name, profile.generation],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or(StoreError::Stale)?;
        let mut config: Value = serde_json::from_str(&encoded)?;
        if let Some(cap) = cap {
            let value = config
                .get("max_output_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(u64::from(cap))
                .min(u64::from(cap));
            config["max_output_tokens"] = json!(value);
        }
        let profiles: Profiles =
            serde_json::from_value(json!({"providers":{&profile.name:config}}))?;
        profiles
            .connect_with(&profile.name, scopes, |_| key)
            .map_err(|_| HostError::Bad("invalid selected model profile"))
    }
    pub(crate) fn profiles_for(&self, ledger: &mut Ledger) -> Result<Value, HostError> {
        self.with_registry(ledger,None,|conn,registry,ledger|{
            let state=ledger.snapshot()?;
            let binding = state.global_model_binding();
            let global_model = binding.target.as_ref().map(|target| target.name.as_str());
            let mut items=Vec::new();
            for pin in registry.values(){
                let encoded:String=conn.query_row("SELECT config FROM profiles WHERE name=?1",[&pin.name],|r|r.get(0))?;
                let config:Value=serde_json::from_str(&encoded)?;
                items.push(json!({"name":pin.name,"generation":pin.generation,"provider":pin.provider,"model":pin.model,
                    "base_url":config["base_url"],"reasoning":config["reasoning"]}));
            }
            Ok(json!({"global_model":global_model,"global_version":binding.version,
                "items":items}))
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
            let current = ledger.snapshot()?.model_binding(scope)?;
            let model = current
                .target
                .as_ref()
                .map(|p| Self::connect_pin(conn, p, scope, None))
                .transpose()?;
            Ok((current.version, model))
        })
    }
    pub fn model(&self, scope: &Scope) -> Result<Option<ApiModel>, HostError> {
        Ok(self.bound_model(&mut self.native()?, scope)?.1)
    }
}
