//! Role instructions belong to one Life. An authorized live maintenance
//! session can edit the role text, never alter server-side action permissions.
use super::*;
use crate::provider::{chat_roles as roles, wire};
use aionema_life::Scope;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Instructions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) planner: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) replyer: Option<String>,
}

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
    pub(crate) fn planner(&self) -> &str {
        self.planner.as_deref().unwrap_or(wire::PLANNER)
    }
    pub(crate) fn replyer(&self) -> &str {
        self.replyer.as_deref().unwrap_or(roles::REPLYER)
    }
    fn from_editor(planner: String, replyer: String) -> Result<Self> {
        let planner = normalized(planner)?;
        let replyer = normalized(replyer)?;
        Ok(Self {
            planner: (planner != wire::PLANNER).then_some(planner),
            replyer: (replyer != roles::REPLYER).then_some(replyer),
        })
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
                || Instructions::from_editor(
                    p.text.planner().to_owned(),
                    p.text.replyer().to_owned(),
                )
                .ok()
                .as_ref()
                    != Some(&p.text)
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
        serde_json::json!({
            "life":self.birth().life_id,"version":self.subject.guidance_revision()[1],"split":split,
            "operator":saved.map(|p|&p.operator),"updated_at":saved.map(|p|p.at),
            "planner":text.planner(),"replyer":text.replyer(),
            "defaults":{"planner":wire::PLANNER,"replyer":roles::REPLYER},
            "protocol":{"planner":wire::PLANNER_PROTOCOL,"replyer":roles::WRITER_PROTOCOL}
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
            let text = Instructions::from_editor(u.planner, u.replyer)?;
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
