//! Local picture corrections. A checkpoint freezes source keys, never image bytes
//! or captions. Every read resolves those keys against current source authority.
use super::*;
use crate::store::{
    editor::EditorIdentity,
    study::{Branch, ResearchSpec},
};

mod repair;
#[cfg(test)]
mod tests;

pub(in crate::store) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE visual_branch_sources(
            branch TEXT NOT NULL REFERENCES research_branches(id) ON DELETE CASCADE,
            event TEXT NOT NULL REFERENCES visual_sources(event) ON DELETE CASCADE,
            revision INTEGER NOT NULL, version INTEGER NOT NULL, generation TEXT NOT NULL,
            PRIMARY KEY(branch,event));
         CREATE INDEX visual_branches_by_event ON visual_branch_sources(event);
         CREATE TABLE visual_drafts(
            branch TEXT NOT NULL, event TEXT NOT NULL, version INTEGER NOT NULL,
            picture TEXT NOT NULL, operator TEXT NOT NULL, reason TEXT NOT NULL, at INTEGER NOT NULL,
            PRIMARY KEY(branch,event,version),
            FOREIGN KEY(branch,event) REFERENCES visual_branch_sources(branch,event) ON DELETE CASCADE);
         CREATE TABLE visual_history(
            event TEXT NOT NULL REFERENCES visual_sources(event) ON DELETE CASCADE,
            version INTEGER NOT NULL, picture TEXT NOT NULL, operator TEXT, reason TEXT, at INTEGER NOT NULL,
            PRIMARY KEY(event,version));
         CREATE TRIGGER close_visual_editor AFTER UPDATE OF active ON research_sessions
         WHEN NEW.active=0 BEGIN
            DELETE FROM visual_branch_sources WHERE branch IN
              (SELECT id FROM research_branches WHERE session=NEW.id);
         END;
         CREATE TRIGGER release_visual_repair AFTER DELETE ON visual_branch_sources BEGIN
            DELETE FROM scope_repairs WHERE branch=OLD.branch AND item='picture:'||OLD.event;
         END;",
    )?;
    Ok(())
}

#[derive(Clone, Debug, Serialize)]
pub struct Revision {
    pub version: u64,
    pub picture: Picture,
    /// Absent on the original automatic description.
    pub operator: Option<String>,
    pub reason: Option<String>,
    pub at: i64,
}

#[derive(Debug, Serialize)]
pub struct Detail {
    pub item: VisualItem,
    pub main: VisualItem,
    pub edits: Vec<Revision>,
    pub history: Vec<Revision>,
}

#[derive(Debug, Serialize)]
pub struct Preview {
    pub before: VisualItem,
    pub after: VisualItem,
    pub token: String,
    pub life_id: LifeId,
    pub main_revision: i64,
    pub expires_at: i64,
}

fn generation(db: &Connection, s: &Snapshot, scope: &Scope) -> Result<Option<String>> {
    let key: Option<String> = db
        .query_row(
            "SELECT generation FROM visual_access WHERE life=?1 AND start_revision<=?2",
            params![s.birth().life_id.to_string(), s.revision],
            |r| r.get(0),
        )
        .optional()?;
    Ok(key.filter(|key| scope_permitted(key, scope)))
}

/// Called only when opening a fresh editor. A late observation (even of an
/// earlier receipt) cannot grow the set of objects available to this branch.
pub(in crate::store) fn freeze(
    tx: &Transaction<'_>,
    s: &Snapshot,
    branch: &Branch,
    scope: &Scope,
) -> Result<usize> {
    let Some(key) = generation(tx, s, scope)? else {
        return Ok(0);
    };
    let sources = Sources::new(&s.subject);
    let mut stmt = tx.prepare(
        "SELECT event,digest,at,picture,revision,version FROM visual_sources
         WHERE generation=?1 AND scope=?2 AND picture IS NOT NULL AND revision<=?3",
    )?;
    let mut rows = stmt.query(params![key, serde_json::to_string(scope)?, s.revision])?;
    let mut add = tx.prepare("INSERT INTO visual_branch_sources VALUES(?1,?2,?3,?4,?5)")?;
    let mut count = 0;
    while let Some(row) = rows.next()? {
        if let Some(item) = search::read_item(row, &sources, scope)? {
            count += add.execute(params![
                branch.id(),
                item.event,
                item.source_revision,
                item.version as i64,
                key
            ])?;
        }
    }
    Ok(count)
}

struct View {
    experiment: Option<(Branch, ResearchSpec)>,
    scope: Scope,
    horizon: i64,
    generation: Option<String>,
}

impl View {
    fn open(
        tx: &Transaction<'_>,
        s: &Snapshot,
        who: &EditorIdentity,
        scope: &Scope,
        at: i64,
    ) -> Result<Self> {
        if who.expected_branch.is_none() {
            return Err(StoreError::Research(
                "an explicit research branch is required",
            ));
        }
        let (experiment, horizon) = if editor::maintenance::requested(who) {
            editor::maintenance::authorize_picture(tx, s, who, scope, at)?;
            (None, s.revision)
        } else {
            let (branch, spec) = editor::editor(tx, s, who, scope, at)?;
            editor::check_repair_owner(tx, scope, &branch, at)?;
            let checkpoint = spec.checkpoint;
            (Some((branch, spec)), checkpoint)
        };
        Ok(Self {
            experiment,
            scope: scope.clone(),
            horizon,
            generation: generation(tx, s, scope)?,
        })
    }

    fn branch(&self) -> Option<&Branch> {
        self.experiment.as_ref().map(|(branch, _)| branch)
    }

    fn experiment(&self) -> Result<&(Branch, ResearchSpec)> {
        self.experiment
            .as_ref()
            .ok_or(StoreError::Research("an experiment is required"))
    }

    fn detail(&self, tx: &Transaction<'_>, s: &Snapshot, event: &str) -> Result<Detail> {
        let scope = &self.scope;
        let mut stmt = tx.prepare(
            "SELECT v.event,v.digest,v.at,v.picture,v.revision,v.version
             FROM visual_sources v
             WHERE (?1 IS NULL OR EXISTS (SELECT 1 FROM visual_branch_sources b
                   WHERE b.branch=?1 AND b.event=v.event AND b.revision=v.revision
                     AND b.version=v.version AND b.generation=v.generation))
               AND v.event=?2 AND v.scope=?3 AND v.generation=?4
               AND v.picture IS NOT NULL AND v.revision<=?5",
        )?;
        let mut rows = stmt.query(params![
            self.branch().map(|b| b.id()),
            event,
            serde_json::to_string(scope)?,
            self.generation,
            self.horizon
        ])?;
        let row = rows.next()?.ok_or(StoreError::Stale)?;
        let main =
            search::read_item(row, &Sources::new(&s.subject), scope)?.ok_or(StoreError::Stale)?;
        let history = approved_history(tx, &main)?;
        let edits = match self.branch() {
            Some(branch) => revisions(tx, event, Some(branch))?,
            None => vec![],
        };
        let mut item = main.clone();
        if let Some(last) = edits.last() {
            item.version = last.version;
            item.picture = last.picture.clone();
        }
        Ok(Detail {
            item,
            main,
            edits,
            history,
        })
    }
}

/// The caller checks today's grant and the source before reading old text.
/// The workspace never sees drafts or the operator's reasons.
pub(in crate::store) fn approved_history(
    tx: &Transaction<'_>,
    main: &VisualItem,
) -> Result<Vec<Revision>> {
    if main.version == 1 {
        return Ok(vec![Revision {
            version: 1,
            picture: main.picture.clone(),
            operator: None,
            reason: None,
            at: main.at,
        }]);
    }
    let history = revisions(tx, &main.event, None)?;
    if history
        .last()
        .is_none_or(|r| r.version != main.version || r.picture != main.picture)
        || history
            .iter()
            .enumerate()
            .any(|(i, r)| r.version != i as u64 + 1)
        || history.windows(2).any(|w| w[0].at > w[1].at)
    {
        return Err(StoreError::Format);
    }
    Ok(history)
}

fn revisions(tx: &Transaction<'_>, event: &str, branch: Option<&Branch>) -> Result<Vec<Revision>> {
    let mut stmt = tx.prepare(if branch.is_some() {
        "SELECT version,picture,operator,reason,at FROM visual_drafts
         WHERE event=?1 AND branch=?2 ORDER BY version"
    } else {
        "SELECT version,picture,operator,reason,at FROM visual_history
         WHERE event=?1 ORDER BY version"
    })?;
    let mut rows = match branch {
        Some(b) => stmt.query(params![event, b.id()])?,
        None => stmt.query([event])?,
    };
    let mut entries = vec![];
    while let Some(row) = rows.next()? {
        let picture: Picture = serde_json::from_str(&row.get::<_, String>(1)?)?;
        picture.validate().map_err(|_| StoreError::Format)?;
        entries.push(Revision {
            version: attention::unsigned_count(row)?,
            picture,
            operator: row.get(2)?,
            reason: row.get(3)?,
            at: row.get(4)?,
        });
    }
    Ok(entries)
}

impl Ledger {
    /// Maintenance sees the current authorized rows. Experiments overlay
    /// only their own drafts on the sources frozen at their checkpoint.
    pub fn editor_pictures(
        &mut self,
        who: &EditorIdentity,
        scope: &Scope,
        query: &str,
        clock: &impl Clock,
    ) -> Result<Vec<VisualItem>> {
        self.change(clock, "editor_pictures", |tx, s, at| {
            let view = View::open(tx, s, who, scope, at)?;
            let mut stmt = tx.prepare(
                "SELECT v.event,v.digest,v.at,coalesce(d.picture,v.picture),v.revision,
                        coalesce(d.version,v.version)
                 FROM visual_sources v
                 LEFT JOIN visual_branch_sources b ON b.branch=?1 AND b.event=v.event
                    AND b.revision=v.revision AND b.version=v.version AND b.generation=v.generation
                 LEFT JOIN visual_drafts d ON d.branch=b.branch AND d.event=b.event
                   AND d.version=(SELECT max(version) FROM visual_drafts
                                  WHERE branch=b.branch AND event=b.event)
                 WHERE (?1 IS NULL OR b.branch IS NOT NULL) AND v.scope=?2 AND v.generation=?3
                   AND v.picture IS NOT NULL AND v.revision<=?4 ORDER BY v.revision DESC",
            )?;
            let mut rows = stmt.query(params![
                view.branch().map(|b| b.id()),
                serde_json::to_string(scope)?,
                view.generation,
                view.horizon
            ])?;
            let needle = query.trim().to_lowercase();
            let sources = Sources::new(&s.subject);
            let mut items = vec![];
            while let Some(row) = rows.next()? {
                if let Some(item) = search::read_item(row, &sources, scope)? {
                    if needle.is_empty()
                        || item.caption.to_lowercase().contains(&needle)
                        || item.picture.index_text().to_lowercase().contains(&needle)
                    {
                        items.push(item);
                        if items.len() == 50 {
                            break;
                        }
                    }
                }
            }
            Ok((items, false))
        })
    }

    pub fn editor_picture(
        &mut self,
        who: &EditorIdentity,
        scope: &Scope,
        event: &str,
        clock: &impl Clock,
    ) -> Result<Detail> {
        self.change(clock, "editor_picture", |tx, s, at| {
            let view = View::open(tx, s, who, scope, at)?;
            Ok((view.detail(tx, s, event)?, false))
        })
    }

    /// Save a current correction or an experiment draft. The source message and attachment
    /// cannot be supplied or replaced by the operator.
    #[allow(clippy::too_many_arguments)]
    pub fn edit_picture(
        &mut self,
        who: &EditorIdentity,
        scope: &Scope,
        event: &str,
        expected_version: u64,
        picture: Picture,
        reason: &str,
        clock: &impl Clock,
    ) -> Result<Detail> {
        if picture.validate().is_err()
            || reason.trim().is_empty()
            || reason.len() > 512
            || reason
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        {
            return Err(StoreError::Research(
                "a valid picture and a reason of up to 512 UTF-8 bytes are required",
            ));
        }
        let operation = if editor::maintenance::requested(who) {
            "picture_repair"
        } else {
            "picture_edit"
        };
        self.change_in_room(clock, operation, scope, |tx, s, at| {
            let view = View::open(tx, s, who, scope, at)?;
            let mut detail = view.detail(tx, s, event)?;
            if detail.item.version != expected_version {
                return Err(StoreError::Stale);
            }
            if detail.item.picture == picture {
                return Err(StoreError::Research("the picture has not changed"));
            }
            let version = expected_version.checked_add(1).ok_or(StoreError::Format)?;
            let reason = reason.trim();
            let Some(branch) = view.branch() else {
                let mut after = detail.main.clone();
                after.version = version;
                after.picture = picture;
                repair::publish(tx, s, &view, &after, &who.operator, reason, at)?;
                return Ok((view.detail(tx, s, event)?, true));
            };
            tx.execute(
                "INSERT INTO visual_drafts VALUES(?1,?2,?3,?4,?5,?6,?7)",
                params![
                    branch.id(),
                    event,
                    i64::try_from(version).map_err(|_| StoreError::Format)?,
                    serde_json::to_string(&picture)?,
                    who.operator.clone(),
                    reason,
                    at
                ],
            )?;
            tx.execute(
                "DELETE FROM scope_repairs WHERE branch=?1 AND item=?2",
                params![branch.id(), format!("picture:{event}")],
            )?;
            detail.item.version = version;
            detail.item.picture = picture.clone();
            detail.edits.push(Revision {
                version,
                picture,
                operator: Some(who.operator.clone()),
                reason: Some(reason.into()),
                at,
            });
            Ok((detail, false))
        })
    }
}
