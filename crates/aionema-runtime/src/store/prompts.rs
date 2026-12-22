//! Role instructions belong to one Life. An authorized live maintenance
//! session can edit the role text, never alter server-side action permissions.
use super::*;
use crate::provider::catalog::Prompt;
use aionema_life::Scope;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Instructions(BTreeMap<Prompt, String>);

fn normalized(text: String) -> Result<String> {
    let text = text.trim().replace("\r\n", "\n");
    if text.is_empty()
        || text.chars().count() > 12_000
        || text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
    {
        return Err(Error::InvalidEvent.into());
    }
    Ok(text)
}

impl Instructions {
    pub(crate) fn text(&self, key: Prompt) -> &str {
        self.0
            .get(&key)
            .map_or_else(|| key.default_text(), String::as_str)
    }

    pub(crate) fn custom(&self, key: Prompt) -> Option<&str> {
        self.0.get(&key).map(String::as_str)
    }

    pub(crate) fn append(&self, out: &mut String, key: Prompt) {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(self.text(key));
    }

    fn set(&mut self, key: Prompt, value: String) -> Result<()> {
        let value = normalized(value)?;
        if value == key.default_text() {
            self.0.remove(&key);
        } else {
            if key == Prompt::EmbeddingSample && value.len() > 8192 {
                return Err(Error::InvalidEvent.into());
            }
            self.0.insert(key, value);
        }
        Ok(())
    }

    fn validate(&self) -> Result<()> {
        let mut canonical = Self::default();
        for (key, value) in &self.0 {
            canonical.set(*key, value.clone())?;
        }
        if *self != canonical {
            return Err(StoreError::Format);
        }
        Ok(())
    }

    /// The public search connectivity test uses a synthetic query.
    pub fn search_sample(&self) -> &str {
        self.text(Prompt::SearchSample)
    }

    /// Keep a changed multimodal embedding instruction out of an old vector space.
    pub fn image_embedding_override(&self) -> Option<&str> {
        self.custom(Prompt::ImageEmbedding)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Saved {
    text: Instructions,
    version: i64,
    operator: String,
    at: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Update {
    pub life: LifeId,
    pub version: i64,
    pub planner: String,
    pub replyer: String,
    #[serde(default)]
    templates: BTreeMap<Prompt, String>,
}

impl Subject {
    pub(crate) fn prompt_text(&self) -> Instructions {
        self.prompts
            .as_ref()
            .map(|p| p.text.clone())
            .unwrap_or_default()
    }

    pub(crate) fn guidance_revision(&self) -> [i64; 2] {
        [
            self.profile_version(),
            self.prompts.as_ref().map_or(0, |p| p.version),
        ]
    }
}

impl Snapshot {
    /// Host-only configuration. Serialize only the selected instructions to a provider.
    pub fn model_prompts(&self) -> Instructions {
        self.subject.prompt_text()
    }

    pub fn custom_system_prompts(&self) -> bool {
        self.subject
            .prompts
            .as_ref()
            .is_some_and(|p| p.text != Instructions::default())
    }

    pub(super) fn validate_prompts(&self) -> Result<()> {
        if let Some(p) = &self.subject.prompts {
            if self.is_shadow()
                || !(1..=self.revision).contains(&p.version)
                || !(self.birth().at..=self.committed_at).contains(&p.at)
                || p.operator.trim().is_empty()
                || p.operator.len() > 512
                || p.text.validate().is_err()
            {
                return Err(StoreError::Format);
            }
        }
        Ok(())
    }

    fn prompt_view(&self) -> serde_json::Value {
        let text = self.subject.prompt_text();
        let saved = self.subject.prompts.as_ref();
        let split = self.replyer().target.is_some();
        let defaults: BTreeMap<_, _> = Prompt::ALL.iter().map(|&k| (k, k.default_text())).collect();
        let templates: BTreeMap<_, _> = Prompt::ALL.iter().map(|&k| (k, text.text(k))).collect();
        serde_json::json!({
            "life":self.birth().life_id,"version":self.subject.guidance_revision()[1],"split":split,
            "operator":saved.map(|p|&p.operator),"updated_at":saved.map(|p|p.at),
            "planner":text.text(Prompt::Planner),"replyer":text.text(Prompt::Replyer),
            "defaults":defaults,"templates":templates,
            "protocol":{"planner":text.text(Prompt::PlannerProtocol),"replyer":text.text(Prompt::ReplyerProtocol)}
        })
    }
}

impl Ledger {
    /// A room identifies the live session. No room can silently override this
    /// configuration, and an isolated experiment has no write access.
    pub fn research_prompts(
        &mut self,
        who: &editor::EditorIdentity,
        scope: &Scope,
        update: Option<Update>,
        clock: &impl Clock,
    ) -> Result<serde_json::Value> {
        self.change(clock, "system_prompts", |tx, state, at| {
            state.active()?;
            editor::maintenance::authorize(tx, state, who, scope, at)?;
            let Some(u) = update else {
                return Ok((state.prompt_view(), false));
            };
            if state.birth().life_id != u.life || state.subject.guidance_revision()[1] != u.version
            {
                return Err(StoreError::Stale);
            }
            for grant in state.grants() {
                editor::writable(tx, &grant.scope, at)?;
            }
            let mut text = state.subject.prompt_text();
            text.set(Prompt::Planner, u.planner)?;
            text.set(Prompt::Replyer, u.replyer)?;
            for (key, value) in u.templates {
                if matches!(key, Prompt::Planner | Prompt::Replyer) {
                    return Err(Error::InvalidEvent.into());
                }
                text.set(key, value)?;
            }
            if state.subject.prompt_text() == text {
                return Ok((state.prompt_view(), false));
            }
            state.subject.prompts = Some(Saved {
                text,
                version: u.version.checked_add(1).ok_or(StoreError::Stale)?,
                operator: who.operator.clone(),
                at,
            });
            state.fence_chat_work(at);
            Ok((state.prompt_view(), true))
        })
    }
}
