//! Exercise the real read, correction and erasure boundaries with synthetic images.
use super::*;
use crate::store::{
    editor::EditorIdentity,
    recall::{Browse, Erase, media::memory_record},
};
use aionema_memory::long_term::{Direction, Partition};
use serde_json::{Value, json};

fn browse(db: &Ledger, scope: &Scope, text: &str, history: bool) -> Value {
    db.browse_memory(
        scope,
        &Browse {
            kind: "media".into(),
            q: text.into(),
            history,
            ..Default::default()
        },
        false,
        &NOW,
    )
    .unwrap()
}

fn projected(page: &Value) -> &Value {
    page["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["origin"]["type"] == "picture")
        .unwrap()
}

fn local(db: &mut Ledger, scope: &Scope) -> EditorIdentity {
    let mut operator = EditorIdentity {
        operator: "owner".into(),
        login: "fixture".into(),
        expected_branch: None,
    };
    operator.expected_branch = Some(
        db.enable_maintenance(&operator, scope, 5000, &NOW)
            .unwrap()
            .branch,
    );
    operator
}

#[test]
fn visual_terms_and_digests_are_searchable_only_in_a_current_local_workspace() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = start(&tmp.path().join("life"));
    let scope = room("alpha");
    describe(&mut db, &scope, "sign", "a note");
    let picture = db.lookup_picture(KEY, &scope, "sign").unwrap().unwrap();
    let q = Browse {
        q: "violet".into(),
        ..Default::default()
    };
    let result = db.browse_memory(&scope, &q, false, &NOW).unwrap();
    let doc = projected(&result);
    assert_eq!(doc["record"]["evidence"][0]["media_sha256"], picture.digest);
    assert_eq!(doc["record"]["evidence"][0]["direction"], "media");
    assert_eq!(doc["record"]["valid"]["from"], 1);
    assert!(
        doc["record"]["body"]
            .as_str()
            .unwrap()
            .contains("周六北坡集合")
    );
    assert!(result["media_token"].is_string());
    assert!(!result.to_string().contains(KEY));
    for term in ["violet", "北坡", "mountain", &picture.digest] {
        assert_eq!(projected(&browse(&db, &scope, term, false)), doc);
        assert_eq!(browse(&db, &room("other"), term, true)["total"], 0);
        assert!(
            db.memory_catalog(&scope, term, true, 20)
                .unwrap()
                .is_empty()
        );
    }
    assert_eq!(browse(&db, &scope, "foggy", false)["total"], 0);
    for grant in [None, Some("stale")] {
        let hidden = db
            .browse_memory_with_visual(&scope, &q, false, grant, &NOW)
            .unwrap();
        assert_eq!(hidden["total"], 0);
        assert!(hidden["media_token"].is_null());
    }
    let network = db.browse_memory(&scope, &q, true, &NOW).unwrap();
    assert!(
        network["edges"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["relation"] == "media_for" && e["record"]["origin"]["type"] == "picture")
    );
    assert!(
        db.memory_records(&scope)
            .unwrap()
            .iter()
            .all(|r| !r.body.contains("violet") && !r.body.contains("北坡"))
    );
    let rows:i64=db.connection.query_row(
        "SELECT (SELECT count(*) FROM lm_records WHERE document LIKE '%violet%' OR id LIKE 'picture-%')
            +(SELECT count(*) FROM lm_fts_records WHERE id LIKE 'picture-%')
            +(SELECT count(*) FROM lm_edges WHERE payload LIKE '%picture-%')
            +(SELECT count(*) FROM lm_index_jobs WHERE id LIKE 'picture-%')",
        [],|r|r.get(0)).unwrap();
    assert_eq!(rows, 0);
    let revision = db.head_revision().unwrap();
    db.reset_visual(None, &NOW).unwrap();
    assert_eq!(db.head_revision().unwrap(), revision);
    assert_eq!(browse(&db, &scope, "", true)["total"], 0);
    assert_eq!(
        db.browse_memory(&scope, &q, true, &NOW).unwrap()["edges"],
        json!([])
    );
    assert!(
        db.workspace_media_token(&scope, Some(KEY), &NOW)
            .unwrap()
            .is_none()
    );
    db.reset_visual(Some("next-generation"), &NOW).unwrap();
    assert_eq!(browse(&db, &scope, "violet", true)["total"], 0);
}

#[test]
fn corrected_visual_rows_keep_source_versions_and_old_text_requires_history() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = start(&tmp.path().join("life"));
    let scope = room("alpha");
    describe(&mut db, &scope, "sign", "map");
    let first = browse(&db, &scope, "violet", false);
    let operator = local(&mut db, &scope);
    let mut correction = picture();
    correction.description = "A silver sign".into();
    correction.ocr = "南门集合".into();
    db.edit_picture(
        &operator,
        &scope,
        "sign",
        1,
        correction,
        "never print this reason",
        &NOW,
    )
    .unwrap();
    let today = browse(&db, &scope, "silver", false);
    let doc = projected(&today);
    assert_ne!(today["media_token"], first["media_token"]);
    assert_eq!(doc["record"]["key"]["version"], 2);
    assert_eq!(doc["record"]["provenance"], "research_edit");
    assert_eq!(
        doc["record"]["key"]["id"],
        projected(&first)["record"]["key"]["id"]
    );
    assert_eq!(browse(&db, &scope, "violet", false)["total"], 0);
    let old = browse(&db, &scope, "violet", true);
    assert_eq!(projected(&old)["record"]["status"], "superseded");
    assert!(!old.to_string().contains("never print this reason"));
    assert_eq!(browse(&db, &scope, "南门", false)["total"], 1);
    let key = doc["record"]["key"]["id"].as_str().unwrap();
    let query = Browse {
        id: Some(key.into()),
        history: true,
        ..Default::default()
    };
    let history = db.browse_memory(&scope, &query, false, &NOW).unwrap();
    assert_eq!(history["total"], 2);
    assert_eq!(history["items"][0]["record"]["key"]["version"], 2);
    let graph = db.browse_memory(&scope, &query, true, &NOW).unwrap();
    assert!(
        graph["edges"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["relation"] == "corrects")
    );
    let archive = serde_json::to_string(&db.export_life_archive().unwrap()).unwrap();
    assert!(!archive.contains("A silver sign") && !archive.contains("周六北坡集合"));
    let mut erase = Erase {
        life: db.snapshot().unwrap().birth().life_id,
        revision: db.head_revision().unwrap(),
        id: key.into(),
        version: 1,
        event: "sign".into(),
        confirm_name: "Dawn".into(),
        reason: "synthetic".into(),
    };
    assert!(
        db.erase_memory_source(&operator, &scope, &erase, &NOW)
            .is_err()
    );
    erase.version = 2;
    db.erase_memory_source(&operator, &scope, &erase, &NOW)
        .unwrap();
    assert_eq!(browse(&db, &scope, "", true)["total"], 0);
    assert!(db.lookup_picture(KEY, &scope, "sign").unwrap().is_none());
}

#[test]
fn pure_visual_mapping_checks_partition_and_binds_the_original_revision() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = start(&tmp.path().join("life"));
    let scope = room("alpha");
    describe(&mut db, &scope, "target", "map");
    let mut item = db.lookup_picture(KEY, &scope, "target").unwrap().unwrap();
    let p = Partition {
        scope: scope.clone(),
        branch: "native".into(),
        life_id: db.snapshot().unwrap().birth().life_id,
    };
    let mapped = memory_record(&item, &p, 2).unwrap();
    assert_eq!(mapped.evidence[0].revision, item.source_revision as u64);
    assert_eq!(mapped.evidence[0].direction, Direction::Media);
    assert_eq!(mapped.key.version, item.version);
    assert!(memory_record(&item, &p, 0).is_none());
    assert!(
        memory_record(
            &item,
            &Partition {
                scope: room("other"),
                ..p.clone()
            },
            2
        )
        .is_none()
    );
    // Privacy is enforced at the source, before projection. A detached
    // caption cannot grant access or impose a restriction on its own.
    item.caption = "Keep this private".into();
    assert!(memory_record(&item, &p, 2).is_some());
    db.receive_chat(
        input(&scope, "hold", "private", false, Some("target")),
        &NOW,
    )
    .unwrap();
    assess(
        &mut db,
        "hold",
        crate::meaning::Meaning {
            privacy: crate::meaning::Privacy::HoldQuoted,
            ..Default::default()
        },
        vec![],
    );
    assert!(db.lookup_picture(KEY, &scope, "target").unwrap().is_none());
    assert_eq!(browse(&db, &scope, "", true)["total"], 0);
    item.caption.clear();
    item.digest = "invalid".into();
    assert!(memory_record(&item, &p, 2).is_none());
    db.grant_chat_scope(
        Grant {
            scope: scope.clone(),
            can_send: false,
        },
        &NOW,
    )
    .unwrap();
    assert_eq!(browse(&db, &scope, "", true)["total"], 0);
}
