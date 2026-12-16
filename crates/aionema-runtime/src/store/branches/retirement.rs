//! Apply parent evidence changes in the very transaction that makes them
//! visible. Child snapshots are replaced in place. The audit retains digests.
use super::*;

pub(in crate::store) fn reconcile(
    tx: &Transaction<'_>,
    parent: &Snapshot,
    operation: &str,
    room: Option<&Scope>,
    at: i64,
) -> Result<()> {
    // Operations which can add, replace, withhold, recall or erase evidence.
    // Every child read also checks its surviving evidence independently.
    if !matches!(
        operation,
        "observe"
            | "chat_observe"
            | "chat_recall"
            | "catalog_repair"
            | "erase_evidence"
            | "grant_chat_scope"
            | "decision"
            | "settle_model"
            | "review_archive_entry"
            | "import_archive"
            | crate::store::personality::OPERATION
            | "knowledge_revocation"
            | "terminate"
    ) {
        return Ok(());
    }
    // A native chat can affect only its exact room. Avoid decoding other
    // children's histories for routine traffic, especially on live adapters.
    if room.is_some_and(|s| s.platform != "console") {
        return Ok(());
    }
    let (sql, args) = if let Some(scope) = room {
        (
            "SELECT life,owner_hash FROM independent_lives WHERE scope=?1",
            vec![serde_json::to_string(scope)?],
        )
    } else {
        ("SELECT life,owner_hash FROM independent_lives", vec![])
    };
    let mut stmt = tx.prepare(sql)?;
    let children = stmt
        .query_map(rusqlite::params_from_iter(args), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(stmt);
    let mut invalid = BTreeSet::new();
    for (life, owner) in children {
        let mut record = Record::verified(tx, parent, &life)?;
        let mut roots = BTreeSet::new();
        let mut retained = Vec::new();
        for item in record.inherited.drain(..) {
            if parent.lifecycle != Lifecycle::Terminated
                && sources::allowed(tx, parent, &record.info.scope, &owner, &item)?
            {
                retained.push(item);
            } else {
                roots.insert(state::projection_id(&item)?);
                if matches!(
                    operation,
                    "observe"
                        | "chat_observe"
                        | "chat_recall"
                        | "knowledge_revocation"
                        | "catalog_repair"
                        | "erase_evidence"
                ) {
                    invalid.extend(item.evidence);
                }
            }
        }
        let changed = personality::prune(parent, &mut record, &retained)?;
        if roots.is_empty() && !changed {
            continue;
        }
        record.inherited = retained;
        record.info.inherited = record.inherited.len();
        record.info.removed += roots.len();
        remove_derivatives(&mut record.subject, &record.info.scope, &roots);
        record.save(tx, "withdraw_inheritance", at)?;
    }
    if !invalid.is_empty() {
        super::super::governance::purge_checkpoints(tx, &invalid)?;
    }
    Ok(())
}

fn remove_derivatives(subject: &mut Subject, scope: &Scope, roots: &BTreeSet<String>) {
    // Trace order is causal. A later model turn may have seen an earlier
    // inherited answer in its chat history. Retire that output too, but keep
    // independently authored observations and the child's own learned items.
    let mut affected = roots.clone();
    for row in &subject.trace {
        if matches!(row.stage, Stage::Decision { .. })
            && row.evidence.iter().any(|id| affected.contains(id))
        {
            affected.insert(row.event.clone());
        }
    }
    subject.library.erase_derived(scope, roots);
    subject.social.erase(roots);
    subject.social.predictions.retire_deliveries(&affected);
    subject.pending.retain(|id| !affected.contains(id));
    subject.outbox.retain(|id, q| {
        !affected.contains(id) && !q.evidence.iter().any(|id| affected.contains(id))
    });
    subject.events.retain(|id, _| !roots.contains(id));
    subject.trace.retain(|row| {
        !roots.contains(&row.event)
            && (row.stage == Stage::Observed
                || (!affected.contains(&row.event)
                    && !row.evidence.iter().any(|id| affected.contains(id))))
    });
}
