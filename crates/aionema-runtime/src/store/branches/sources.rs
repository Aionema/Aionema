//! A read grant is insufficient to fork another participant's history.
use super::*;

fn supports(item: &Learned) -> bool {
    matches!(
        (item.kind, item.basis),
        (
            LearnedKind::Expression | LearnedKind::Jargon | LearnedKind::Sticker,
            LearningBasis::Observation
        ) | (
            LearnedKind::Memory,
            LearningBasis::SelfReport | LearningBasis::Inference
        ) | (LearnedKind::Sticker, LearningBasis::Inference)
    ) && (item.kind == LearnedKind::Sticker) == item.media.is_some()
}

/// The original versions and every contributing observation must still be
/// authorized. Later identical observations need not move the fork point.
pub(super) fn allowed(
    db: &Connection,
    parent: &Snapshot,
    scope: &Scope,
    owner: &str,
    item: &Learned,
) -> Result<bool> {
    let s = &parent.subject;
    if scope.platform != "console"
        || item.scope != *scope
        || !supports(item)
        || item.evidence.is_empty()
        || !s.grant(scope).is_some_and(|g| g.can_send)
    {
        return Ok(false);
    }
    let Some(current) = s.library.get(scope, &item.id) else {
        return Ok(false);
    };
    if !supports(current)
        || current.label != item.label
        || current.detail != item.detail
        || current.media != item.media
        || current.speaker != item.speaker
        || current.kind != item.kind
        || !s.library.history(scope, &item.id).any(|v| v == item)
    {
        return Ok(false);
    }
    for id in &item.evidence {
        let Some(event) = s.event(id) else {
            return Ok(false);
        };
        let EventKind::Message {
            reply_to: None,
            media,
            ..
        } = &event.kind
        else {
            return Ok(false);
        };
        if event.scope != *scope
            || event.speaker != item.speaker
            || !crate::store::personality::ordinary_message(event)
            || !s.trace().iter().any(|row| row.event==*id && row.stage==Stage::Observed
                && row.reviewed && !row.receive_only && !row.disabled_learning.contains(&item.kind))
            // A proposed memory is eligible only as its original quotation.
            // A proposed sticker inherits only the actual scoped attachment.
            || (item.kind!=LearnedKind::Sticker && (item.detail.trim().is_empty()
                || !item.detail.contains(&item.label) || !event.text.contains(&item.detail)))
            || s.social.superseded.values().any(|next| next == id)
            || s.knowledge(event)
                .is_none_or(|k| k.withdrawn || k.confidential || k.superseded)
            || (item.media.is_some() && &item.media != media)
            || governance::erased(db, scope, id)?
        {
            return Ok(false);
        }
        let owned: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM console_source_owners
            WHERE fingerprint=?1 AND event_hash=?2 AND owner_hash=?3)",
            params![
                archive::digest(&(scope, id))?,
                archive::digest(event)?,
                owner
            ],
            |r| r.get(0),
        )?;
        if !owned {
            return Ok(false);
        }
    }
    if let Some(media) = &item.media {
        let valid:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM chat_media WHERE scope=?1 AND digest=?2 AND mime=?3 AND length(data)=?4)",
            params![serde_json::to_string(scope)?,media.digest,media.mime,i64::try_from(media.bytes).map_err(|_|StoreError::Format)?],|r|r.get(0))?;
        if !valid {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(super) fn candidates(
    db: &Connection,
    parent: &Snapshot,
    scope: &Scope,
    owner: &str,
) -> Result<Vec<Learned>> {
    let mut result = Vec::new();
    for item in parent.subject.library.all(scope) {
        if parent
            .subject
            .library
            .settings()
            .category(item.kind)
            .use_catalog
            && allowed(db, parent, scope, owner, item)?
        {
            result.push(item.clone());
        }
    }
    result.sort_by(|a, b| b.at.cmp(&a.at).then(a.id.cmp(&b.id)));
    Ok(result)
}

pub(super) fn request(
    parent: &Snapshot,
    scope: &Scope,
    who: &BranchIdentity,
    spec: &BranchSpec,
) -> Result<String> {
    archive::digest(&(
        "aionema-fork-request-v1",
        parent.birth().life_id,
        scope,
        who.owner()?,
        &who.editor.login,
        spec,
    ))
}

pub(super) fn preview(
    tx: &Transaction<'_>,
    parent: &Snapshot,
    scope: &Scope,
    who: &BranchIdentity,
    spec: &BranchSpec,
) -> Result<BranchPreview> {
    let name = spec.name.trim();
    if name.is_empty()
        || name.chars().count() > 80
        || name.chars().any(char::is_control)
        || name.to_lowercase() == parent.birth().profile.name.trim().to_lowercase()
        || tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM independent_lives WHERE name_key=?1 AND owner_hash=?2 AND scope=?3)",
            params![name.to_lowercase(),who.owner()?,serde_json::to_string(scope)?],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Err(denied(
            "choose a distinct, nonempty branch name of at most 80 characters",
        ));
    }
    if spec.items.len() > 64 || spec.items.iter().collect::<BTreeSet<_>>().len() != spec.items.len()
    {
        return Err(denied("select up to 64 distinct catalog items"));
    }
    let owner = who.owner()?;
    let mut items = Vec::new();
    let mut evidence = BTreeMap::new();
    for id in &spec.items {
        let item = parent.subject.library.get(scope, id).ok_or(Error::Scope)?;
        if !parent
            .subject
            .library
            .settings()
            .category(item.kind)
            .use_catalog
            || !allowed(tx, parent, scope, &owner, item)?
        {
            return Err(Error::Scope.into());
        }
        for source in &item.evidence {
            let event = parent.event(source).ok_or(Error::Scope)?;
            evidence.insert(source, archive::digest(event)?);
        }
        items.push(item.clone());
    }
    let (personality, origin) =
        personality::select(parent, scope, &items, spec.personality.as_ref())?;
    let sources_hash = archive::digest(&(
        "aionema-fork-sources-v2",
        &items,
        evidence,
        &personality,
        &origin,
    ))?;
    let checkpoint_hash = archive::digest(parent)?;
    let receipt = archive::digest(&(
        "aionema-fork-receipt-v1",
        request(parent, scope, who, spec)?,
        parent.revision,
        &checkpoint_hash,
        &sources_hash,
    ))?;
    Ok(BranchPreview {
        parent: parent.birth().life_id,
        name: name.into(),
        scope: scope.clone(),
        operator: who.editor.operator.clone(),
        checkpoint: parent.revision,
        checkpoint_hash,
        sources_hash,
        items,
        receipt,
        personality,
        origin,
    })
}
