use aionema_life::{Audience, BirthProfile, Grant, Scope};
use aionema_memory::{
    archive::Status,
    learning::{Basis, Kind},
};
use aionema_migration::{
    export_personality, inspect, inspect_file,
    transfer::{self, Mapping, Route},
};
use aionema_runtime::{
    Clock, Gate,
    store::{Ledger, Lifecycle, archive::Decision},
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

struct Tick;
impl Clock for Tick {
    fn now(&self) -> i64 {
        1_800_000_000_000
    }
}
fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}
fn room(direct: bool) -> Scope {
    Scope {
        platform: "console".into(),
        account: "local".into(),
        audience: if direct {
            Audience::Direct
        } else {
            Audience::Group
        },
        conversation: if direct { "Notebook" } else { "Observatory" }.into(),
        topic: None,
    }
}
fn birth() -> BirthProfile {
    BirthProfile {
        name: "Aster".into(),
        source: "synthetic test".into(),
        grants: [false, true]
            .map(|d| Grant {
                scope: room(d),
                can_send: true,
            })
            .to_vec(),
    }
}
fn route(d: bool) -> Route {
    let scope = room(d);
    Route {
        source_audience: scope.audience.clone(),
        to: scope,
        actors: BTreeMap::new(),
    }
}
fn setup(path: &Path) -> (Ledger, Mapping) {
    let db = Ledger::create(path, birth(), &Tick, Gate::Relevant).unwrap();
    let map = Mapping {
        life: db.snapshot().unwrap().birth().life_id,
        namespace: "synthetic-observatory".into(),
        routes: BTreeMap::from([
            ("chat/stream-notebook".into(), route(true)),
            ("chat/stream-observatory".into(), route(false)),
        ]),
        only: None,
        exclude: BTreeSet::new(),
        birth_persona: None,
    };
    (db, map)
}
fn example() -> Value {
    json!({"format":"maibot.personality","version":1,"profile":{"name":"  Observatory  ","personality":"A weather observer","behavior_style":"Wait for evidence","reply_style":"Brief","group_chat_prompt":"Group forecast","private_chat_prompts":"Private diary"}})
}
fn cli(args: &[&str]) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_aionema-import"))
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn original_exporter_files_preserve_levels_images_and_private_origins() {
    let knowledge = inspect_file(&fixture("knowledge.amembundle")).unwrap();
    assert_eq!(knowledge.source.level.as_deref(), Some("knowledge"));
    assert_eq!(knowledge.entries.len(), 4);
    assert_eq!(
        knowledge
            .source
            .notes
            .iter()
            .filter(|n| n.code == "verified_vectors_unused")
            .count(),
        2
    );
    let full = inspect_file(&fixture("full.amembundle")).unwrap();
    assert_eq!(full.source.version, 1);
    assert!(
        full.entries
            .iter()
            .any(|e| e.item.category == "claim" && e.item.text == "west gate")
    );
    let file = fixture("with-image.amembundle");
    let before = std::fs::read(&file).unwrap();
    let src = inspect_file(&file).unwrap();
    assert_eq!(src.source.version, 2);
    assert_eq!(src.images.len(), 1);
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("life.db");
    let (mut db, mut map) = setup(&path);
    let before_rev = db.snapshot().unwrap().revision();
    let before_journal = db.journal().unwrap().len();
    let plan = transfer::review(&path, &src, &map, &Tick).unwrap();
    assert!(plan.isolated_replay);
    assert!(plan.omitted.is_empty());
    assert_eq!(plan.impact.results.len(), src.entries.len());
    assert_eq!(db.snapshot().unwrap().revision(), before_rev);
    assert_eq!(db.journal().unwrap().len(), before_journal);
    assert!(db.archived_events(&room(false)).unwrap().is_empty());
    assert!(transfer::apply(&path, &src, &map, "incorrect", &Tick).is_err());
    let receipt = &plan.impact.receipt;
    let saved = transfer::apply(&path, &src, &map, receipt, &Tick).unwrap();
    assert!(!saved.impact.replayed);
    let after = db.snapshot().unwrap();
    let catalog = after.catalog(&room(false));
    assert!(catalog.iter().all(|i| i.basis == Basis::Inherited));
    assert!(catalog.iter().any(|i| i.kind == Kind::Person));
    assert!(
        catalog
            .iter()
            .any(|i| i.media.is_some() && i.kind == Kind::Memory)
    );
    assert!(after.dialogue(&room(false)).is_empty());
    let private = after.catalog(&room(true));
    assert_eq!(private.len(), 1);
    let private_id = &private[0].evidence[0];
    assert!(
        db.archive_record(&room(false), private_id)
            .unwrap()
            .is_none()
    );
    assert!(
        db.archive_record(&room(true), private_id)
            .unwrap()
            .is_some()
    );
    let replay = transfer::apply(&path, &src, &map, receipt, &Tick).unwrap();
    assert!(replay.impact.replayed);
    assert_eq!(db.snapshot().unwrap().revision(), after.revision());
    let again = transfer::review(&path, &src, &map, &Tick).unwrap();
    assert!(
        again
            .impact
            .results
            .iter()
            .all(|r| r.decision == Decision::Duplicate)
    );
    let image = plan
        .impact
        .results
        .iter()
        .find(|r| r.category == "image-occurrence")
        .unwrap()
        .event
        .as_deref()
        .unwrap();
    let erased = db
        .erase_evidence(map.life, &room(false), image, &Tick)
        .unwrap();
    assert!(erased.removed_media > 0);
    assert!(db.archive_record(&room(false), image).unwrap().is_none());
    assert!(
        db.snapshot()
            .unwrap()
            .catalog(&room(false))
            .iter()
            .all(|r| r.media.is_none())
    );
    let reviewed = transfer::review(&path, &src, &map, &Tick).unwrap();
    assert_eq!(
        reviewed
            .impact
            .results
            .iter()
            .find(|r| r.category == "image-occurrence")
            .unwrap()
            .decision,
        Decision::Erased
    );
    let mut private_into_group = route(false);
    private_into_group.source_audience = Audience::Direct;
    map.routes
        .insert("chat/stream-notebook".into(), private_into_group);
    let rejected = transfer::prepare(&src, &map).unwrap();
    assert!(
        rejected
            .omitted
            .iter()
            .any(|r| r.reason == "audience_mismatch")
    );
    assert_eq!(std::fs::read(file).unwrap(), before);
}

#[test]
fn personality_round_trip_and_cli_birth_use_confirmed_staging() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("persona.json");
    let b = serde_json::to_string(&example()).unwrap();
    std::fs::write(&file, format!("\x60\x60\x60JSON\n{b}\n\x60\x60\x60")).unwrap();
    let source = cli(&["inspect", file.to_str().unwrap(), "--details"]);
    assert_eq!(source["source"]["format"], "maibot.personality");
    let key = source["objects"][0]["key"].as_str().unwrap();
    let path = tmp.path().join("life.db");
    let profile = tmp.path().join("birth.json");
    std::fs::write(&profile, serde_json::to_vec(&birth()).unwrap()).unwrap();
    let result = cli(&["init", path.to_str().unwrap(), profile.to_str().unwrap()]);
    assert_eq!(result["lifecycle"], "staged");
    assert!(
        !Command::new(env!("CARGO_BIN_EXE_aionema-import"))
            .args(["init", path.to_str().unwrap(), profile.to_str().unwrap()])
            .output()
            .unwrap()
            .status
            .success()
    );
    let map = tmp.path().join("map.json");
    std::fs::write(&map,serde_json::to_vec(&json!({"life":result["life"],"namespace":"sky","routes":{"persona-library":route(false)},"birth_persona":key})).unwrap()).unwrap();
    let args = [
        path.to_str().unwrap(),
        file.to_str().unwrap(),
        map.to_str().unwrap(),
    ];
    let plan = cli(&["plan", args[0], args[1], args[2]]);
    assert_eq!(plan["isolated_replay"], true);
    let confirmed = cli(&[
        "apply",
        args[0],
        args[1],
        args[2],
        plan["impact"]["receipt"].as_str().unwrap(),
    ]);
    let evid = confirmed["impact"]["results"][0]["event"].as_str().unwrap();
    let scope = tmp.path().join("scope.json");
    std::fs::write(&scope, serde_json::to_vec(&room(false)).unwrap()).unwrap();
    let export = cli(&["export-persona", args[0], scope.to_str().unwrap(), evid]);
    assert_eq!(export["profile"]["name"], "Observatory");
    let p = inspect("again.json", &serde_json::to_vec(&export).unwrap())
        .unwrap()
        .entries
        .remove(0)
        .item
        .persona
        .unwrap();
    assert_eq!(
        p.view(&Audience::Group, "").audience_guidance,
        "Group forecast"
    );
    assert!(
        !serde_json::to_string(&p.view(&Audience::Group, ""))
            .unwrap()
            .contains("Private diary")
    );
    assert_eq!(
        p.view(&Audience::Direct, "").audience_guidance,
        "Private diary"
    );
    assert_eq!(export_personality(&p), export);
    let mut wrong = example();
    wrong["profile"]["multiple_probability"] = json!(1.1);
    assert!(inspect("x", &serde_json::to_vec(&wrong).unwrap()).is_err());
    let mut unknown = example();
    unknown["profile"]["other"] = json!(true);
    assert!(inspect("x", &serde_json::to_vec(&unknown).unwrap()).is_err());
}
#[test]
fn unrelated_configuration_is_never_emitted_and_unjudged_slang_is_archival() {
    let config = r#"[personality]
selected_profile="Sky"
personality="current"
behavior_style="quiet"
reply_style="brief"
[[personality.profiles]]
name="Sky"
personality="saved"
behavior_style="quiet"
reply_style="brief"
group_chat_prompt="saved group"
private_chat_prompts="saved direct"
[chat.reply_style]
group_chat_prompt="current group"
private_chat_prompts="current direct"
[service]
api_key="fixture-value-must-stay-out"
"#;
    let a = inspect("bot_config.toml", config.as_bytes()).unwrap();
    assert_eq!(a.entries.len(), 2);
    assert!(
        !a.report(true)
            .to_string()
            .contains("fixture-value-must-stay-out")
    );
    assert_eq!(
        a.entries[0].item.persona.as_ref().unwrap().group_guidance,
        "current group"
    );
    let v = json!({"type":"maibot.jargon.export","version":1,"count":1,"jargons":[{"content":"Moonbell","is_jargon":false,"is_complete":false}]});
    let src = inspect("slang.json", &serde_json::to_vec(&v).unwrap()).unwrap();
    assert_eq!(src.entries[0].item.status, Status::Inactive);
    assert!(src.entries[0].item.metadata["is_jargon"].is_null());
}
#[test]
fn retraction_blocks_an_existing_dependent_in_the_same_batch_and_stale_reviews() {
    let t = tempfile::tempdir().unwrap();
    let path = t.path().join("life.db");
    let (db, mut map) = setup(&path);
    let mut src = inspect_file(&fixture("knowledge.amembundle")).unwrap();
    map.routes.remove("chat/stream-notebook");
    let first = transfer::review(&path, &src, &map, &Tick).unwrap();
    transfer::apply(&path, &src, &map, &first.impact.receipt, &Tick).unwrap();
    let old = transfer::review(&path, &src, &map, &Tick).unwrap();
    src.entries
        .iter_mut()
        .find(|e| e.item.category == "paragraph")
        .unwrap()
        .item
        .status = Status::Deleted;
    assert!(transfer::apply(&path, &src, &map, &old.impact.receipt, &Tick).is_err());
    assert!(db.snapshot().unwrap().catalog(&room(false)).len() == 1);
    let retraction = transfer::review(&path, &src, &map, &Tick).unwrap();
    assert!(
        retraction
            .impact
            .results
            .iter()
            .any(|r| r.decision == Decision::Tombstone)
    );
    assert!(
        !retraction
            .impact
            .results
            .iter()
            .any(|r| r.decision == Decision::Duplicate)
    );
    transfer::apply(&path, &src, &map, &retraction.impact.receipt, &Tick).unwrap();
    assert!(db.snapshot().unwrap().catalog(&room(false)).is_empty());
    assert_eq!(db.snapshot().unwrap().lifecycle(), Lifecycle::Staged);
}

fn zipped(members: &[(String, Vec<u8>)]) -> Vec<u8> {
    use std::io::{Cursor, Write};
    let mut z = zip::ZipWriter::new(Cursor::new(vec![]));
    for (name, data) in members {
        z.start_file(
            name,
            zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated),
        )
        .unwrap();
        z.write_all(data).unwrap();
    }
    z.finish().unwrap().into_inner()
}
#[test]
fn webui_backup_only_reads_the_declared_portable_parts() {
    let config=b"[personality]\nselected_profile='Sky'\npersonality='Observer'\nbehavior_style='Quiet'\nreply_style='Brief'\n[chat.reply_style]\ngroup_chat_prompt='group'\nprivate_chat_prompts='direct'\n[service]\nsecret='private-fixture-never-import'\n".to_vec();
    let bundle = std::fs::read(fixture("knowledge.amembundle")).unwrap();
    let plugin = b"unused-plugin-fixture".to_vec();
    let manifest = json!({"format":"maibot-data-archive","format_version":1,"maibot_version":"1.4.9",
        "included":["config","data","plugins"],"parts":{"config":{"file_count":1,"total_bytes":config.len()},"data":{"file_count":1,"total_bytes":bundle.len()},"plugins":{"file_count":1,"total_bytes":plugin.len()}}});
    let mut members = vec![
        (
            "manifest.json".into(),
            serde_json::to_vec(&manifest).unwrap(),
        ),
        ("config/bot_config.toml".into(), config),
        ("data/observatory.amembundle".into(), bundle),
        ("plugins/synthetic.txt".into(), plugin),
    ];
    let report = aionema_migration::inspect_upload("snapshot.zip", &zipped(&members)).unwrap();
    assert_eq!(report.entries.len(), 5);
    assert_eq!(report.source.components.len(), 2);
    assert!(
        !report
            .report(true)
            .to_string()
            .contains("private-fixture-never-import")
    );
    assert!(
        !report
            .report(true)
            .to_string()
            .contains("unused-plugin-fixture")
    );
    let mut wrong = manifest.clone();
    wrong["parts"]["config"]["file_count"] = json!(2);
    members[0].1 = serde_json::to_vec(&wrong).unwrap();
    assert!(inspect("snapshot.zip", &zipped(&members)).is_err());
}
#[test]
fn mismatched_member_and_semantic_digests_are_rejected() {
    use std::io::{Cursor, Read};
    let bytes = std::fs::read(fixture("knowledge.amembundle")).unwrap();
    let mut bundle = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut members = vec![];
    for i in 0..bundle.len() {
        let mut f = bundle.by_index(i).unwrap();
        let mut data = vec![];
        f.read_to_end(&mut data).unwrap();
        members.push((f.name().to_owned(), data));
    }
    let i = members
        .iter()
        .position(|(name, _)| name == "knowledge.json")
        .unwrap();
    let mut knowledge: Value = serde_json::from_slice(&members[i].1).unwrap();
    knowledge["docs"][0]["passage"] = json!("A different observation.");
    members[i].1 = serde_json::to_vec(&knowledge).unwrap();
    assert!(
        inspect("old.amembundle", &zipped(&members))
            .unwrap_err()
            .to_string()
            .contains("member checksum")
    );
    let hash = aionema_migration::sha(&members[i].1);
    let sum = members
        .iter_mut()
        .find(|(name, _)| name == "checksums.json")
        .unwrap();
    let mut sums: Value = serde_json::from_slice(&sum.1).unwrap();
    sums["files"]["knowledge.json"] = json!(hash);
    sum.1 = serde_json::to_vec(&sums).unwrap();
    assert!(
        inspect("old.amembundle", &zipped(&members))
            .unwrap_err()
            .to_string()
            .contains("semantic content digest")
    );
}

#[test]
fn active_catalog_text_and_local_semantic_links_have_distinct_authority() {
    use aionema_runtime::store::archive::{ArchiveValue, semantic_links, semantic_projection};
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("life.db");
    let (mut db, map) = setup(&path);
    let src = inspect_file(&fixture("full.amembundle")).unwrap();
    let plan = transfer::review(&path, &src, &map, &Tick).unwrap();
    let impact = transfer::apply(&path, &src, &map, &plan.impact.receipt, &Tick)
        .unwrap()
        .impact;
    let state = db.snapshot().unwrap();
    let scope = room(false);
    let catalog = state.catalog(&scope);
    let view =
        rusqlite::Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    let item = catalog
        .iter()
        .find(|row| row.label == "Imported chat summary")
        .unwrap();
    let doc = semantic_projection(&view, item).unwrap().unwrap();
    assert_eq!(doc.category, "paragraph");
    assert_eq!(doc.body, "A tide lantern marks the end of the watch.");
    assert_eq!(doc.evidence, item.evidence);
    assert_eq!(doc.participants.len(), 1);
    assert!(!doc.participants[0].contains("watch-keeper"));
    assert_eq!(doc.valid_from_ms, None);
    assert!(doc.body.to_lowercase().contains("tide lantern"));
    assert!(!doc.title.to_lowercase().contains("tide lantern"));
    let find = |db: &Ledger, scope: &Scope| {
        db.memory_catalog(scope, "\"tide lantern\"", false, 64)
            .unwrap()
            .into_iter()
            .filter(|v| v.record.title == "Imported chat summary")
            .collect::<Vec<_>>()
    };
    let records = find(&db, &scope);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].record.body, doc.body);
    assert_eq!(
        records[0].imported.as_ref().unwrap().participants,
        doc.participants
    );
    assert_eq!(records[0].record.valid, None);
    assert!(find(&db, &room(true)).is_empty());
    db.rebuild_memory_index(state.birth().life_id).unwrap();
    assert_eq!(find(&db, &scope), records);
    let fact = catalog.iter().find(|r| r.label == "meeting gate").unwrap();
    let claim = semantic_projection(&view, fact).unwrap().unwrap();
    assert_eq!(claim.body, "west gate");
    assert_eq!(claim.valid_from_ms, None);
    assert!(claim.source_time_ms.is_some());
    let mut forged = item.clone();
    forged.detail = "not in the source".into();
    assert!(semantic_projection(&view, &forged).unwrap().is_none());
    forged = item.clone();
    forged.scope = room(true);
    assert!(semantic_projection(&view, &forged).unwrap().is_none());
    let auxiliary = impact
        .results
        .iter()
        .find(|r| r.category == "extracted-triple")
        .unwrap();
    assert_eq!(auxiliary.decision, Decision::Archive);
    let event = auxiliary.event.as_ref().unwrap();
    assert!(catalog.iter().all(|row| &row.evidence[0] != event));
    let graph = semantic_links(&view, &scope, |_| true).unwrap();
    assert_eq!(graph.len(), 6);
    let triple = graph.iter().find(|edge| &edge.event == event).unwrap();
    assert_eq!(
        triple.value,
        ArchiveValue::Triple {
            subject: "Tide lantern".into(),
            predicate: "ends".into(),
            object: "Night watch".into(),
        }
    );
    assert_eq!(triple.evidence, [event.clone(), doc.event.clone()]);
    assert!(
        semantic_links(&view, &room(true), |_| true)
            .unwrap()
            .is_empty()
    );
    assert!(
        semantic_links(&view, &scope, |id| id != doc.event)
            .unwrap()
            .is_empty()
    );
    assert!(
        semantic_links(&view, &scope, |id| id != event)
            .unwrap()
            .iter()
            .all(|edge| &edge.event != event)
    );
    db.erase_evidence(state.birth().life_id, &scope, &doc.event, &Tick)
        .unwrap();
    assert!(semantic_projection(&view, item).unwrap().is_none());
    assert!(find(&db, &scope).is_empty());
    assert!(semantic_links(&view, &scope, |_| true).unwrap().is_empty());
}

/// Only integer timestamps are used, so compact sorted JSON matches the
/// exporter's canonical representation without a separate float encoder.
fn semantic_fixture(change: impl FnOnce(&mut Value, &mut Value)) -> Vec<u8> {
    use aionema_migration::sha;
    let mut knowledge = json!({
        "format":"lpmm_openie", "format_version":1,
        "docs":[{"id":"one","title":"Shift notes","passage":"A blue lamp in the courtyard.",
            "extracted_entities":["lamp"],"extracted_triples":[["lamp","in","courtyard"]],
            "a_memorix":{"source":"chat_summary:stream-observatory","metadata":{
                "chat_id":"stream-observatory","chat_type":"group","person_ids":["a"],
                "embedding":[1,2,3], "secret":"not-imported"
            }}
        }]
    });
    let mut state = json!({"schema":"a-memorix-semantic-state","schema_version":1, "tables":{
        "paragraphs":[{"hash":"one","content":"A blue lamp in the courtyard.","event_time":123}],
        "entities":[], "relations":[], "deleted_relations":[], "paragraph_entities":[],
        "paragraph_relations":[], "external_memory_refs":[],
        "episodes":[
            {"episode_id":"watch","title":"The watch","summary":"An evening watch.","evidence_ids_json":"[\"one\"]"},
            {"episode_id":"arrival","parent_episode_id":"watch","title":"Arrival","summary":"The team arrived.",
             "event_time_start":123,"event_time_end":130,"participants_json":"[{\"person_id\":\"a\"}]"}
        ],
        "episode_paragraphs":[],
        "fact_claims":[{"claim_id":"old","fact_key":"gate","value_text":"West","status":"superseded",
            "polarity":"positive","valid_from":111,"valid_to":123}],
        "fact_evidence":[{"claim_id":"old","evidence_type":"paragraph","evidence_id":"one","stance":"support"}],
        "fact_transitions":[], "person_profile_snapshots":[], "person_profile_overrides":[],
        "person_profile_alias_overrides":[]
    }});
    change(&mut knowledge, &mut state);
    let digest = sha(&serde_json::to_vec(&json!({"knowledge":knowledge,"state":state})).unwrap());
    let manifest = json!({"format":"a-memorix-memory-bundle","format_version":1,"content_level":"full",
        "components":["knowledge.json","state.json"], "package":{"id":"fixture","version":"1"},
        "content_digest":digest});
    let mut files: Vec<(String, Vec<u8>)> = [
        ("manifest.json", manifest),
        ("knowledge.json", knowledge),
        ("state.json", state),
    ]
    .into_iter()
    .map(|(name, data)| (name.into(), serde_json::to_vec(&data).unwrap()))
    .collect();
    let sums: BTreeMap<_, _> = files
        .iter()
        .map(|(name, data)| (name.clone(), sha(data)))
        .collect();
    files.push((
        "checksums.json".into(),
        serde_json::to_vec(&json!({"algorithm":"sha256","files":sums})).unwrap(),
    ));
    zipped(&files)
}

#[test]
fn explicit_hierarchy_time_and_participants_survive_without_promoting_old_claims() {
    let source = inspect("fixture.amembundle", &semantic_fixture(|_, _| {})).unwrap();
    let find = |name| {
        &source
            .entries
            .iter()
            .find(|r| r.item.key == name)
            .unwrap()
            .item
    };
    assert_eq!(find("paragraph/one").title, "Shift notes");
    assert_eq!(find("paragraph/one").source_time_ms, Some(123_000));
    assert_eq!(find("episode/arrival").parents, ["episode/watch"]);
    assert_eq!(find("claim/old").status, Status::Inactive);
    assert_eq!(find("claim/old").metadata["valid_to"], 123);
    assert_eq!(source.coverage().catalog_candidates, 3);
    let detail = source.report(true).to_string();
    assert!(!detail.contains("not-imported") && !detail.contains("embedding"));
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("life.db");
    let (db, mut map) = setup(&path);
    map.routes.remove("chat/stream-notebook");
    let reviewed = transfer::review(&path, &source, &map, &Tick).unwrap();
    assert!(
        reviewed
            .impact
            .results
            .iter()
            .all(|r| r.key != "claim/old" || r.decision == Decision::Archive)
    );
    transfer::apply(&path, &source, &map, &reviewed.impact.receipt, &Tick).unwrap();
    let view =
        rusqlite::Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    let catalog = db.snapshot().unwrap().catalog(&room(false));
    assert!(catalog.iter().all(|r| r.detail != "West"));
    let lookup = |title| {
        let row = catalog.iter().find(|r| r.label == title).unwrap();
        aionema_runtime::store::archive::semantic_projection(&view, row)
            .unwrap()
            .unwrap()
    };
    let child = lookup("Arrival");
    assert_eq!(child.episode_parents, [lookup("The watch").event]);
    assert!(child.evidence.contains(&lookup("Shift notes").event));
    assert_eq!(child.participants, lookup("Shift notes").participants);
    assert_eq!(child.valid_from_ms, Some(123_000));
    assert_eq!(child.valid_until_ms, Some(130_000));
    assert_eq!(lookup("The watch").valid_from_ms, None);
}

#[test]
fn missing_dependencies_and_conflicts_are_visible_before_placement() {
    let absent = semantic_fixture(|_, s| {
        s["tables"]["episodes"][1]["parent_episode_id"] = json!("not-exported")
    });
    let source = inspect("fixture.amembundle", &absent).unwrap();
    assert_eq!(source.report(false)["coverage"]["missing_parents"], 1);
    let child = source
        .entries
        .iter()
        .find(|r| r.item.key == "episode/arrival")
        .unwrap();
    assert_eq!(child.unresolved, ["episode/not-exported"]);
    assert!(
        source
            .source
            .notes
            .iter()
            .any(|n| n.code == "missing_parent" && n.subject == "episode/arrival")
    );
    let conflict = semantic_fixture(|_, s| {
        s["tables"]["paragraphs"][0]["metadata"] =
            json!({"chat_id":"stream-observatory","chat_type":"private"});
    });
    assert!(inspect("fixture.amembundle", &conflict).is_err());
    let conflict =
        semantic_fixture(|k, _| k["docs"][0]["a_memorix"]["time_meta"] = json!({"event_time":45}));
    assert!(inspect("fixture.amembundle", &conflict).is_err());
    for bytes in [
        semantic_fixture(|k, _| k["format_version"] = json!(2)),
        semantic_fixture(|_, s| s["schema_version"] = json!(2)),
    ] {
        assert!(inspect("fixture.amembundle", &bytes).is_err());
    }
}

#[test]
fn previous_pending_chat_history_is_upgraded_once_without_attesting_receipt() {
    let source = inspect_file(&fixture("instance-v149.zip")).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("life.db");
    let (mut db, mut map) = setup(&path);
    let row = source
        .entries
        .iter()
        .find(|r| r.item.key == "instance/mai_messages/2")
        .unwrap();
    map.routes = BTreeMap::from([(row.origins[0].key.clone(), route(false))]);
    map.only = Some(BTreeSet::from([row.item.key.clone()]));
    let mut prepared = transfer::prepare(&source, &map).unwrap();
    let item = &mut prepared.batch.items[0].item;
    item.status = serde_json::from_value(serde_json::json!("pending_review")).unwrap();
    item.metadata
        .as_object_mut()
        .unwrap()
        .remove("imported_history");
    let plan = db.preview_import(&prepared.batch).unwrap();
    db.apply_import(&prepared.batch, &prepared.images, &plan.receipt, &Tick)
        .unwrap();
    assert_eq!(db.import_pending_chat_history(&Tick).unwrap(), 1);
    assert_eq!(db.import_pending_chat_history(&Tick).unwrap(), 0);
    let history = db.archive_history(&room(false), 0, 10).unwrap();
    assert_eq!(history.len(), 1);
    assert!(history[0].item.metadata["received_at"].is_null());
    assert!(history[0].review.is_none());
    assert!(
        db.snapshot()
            .unwrap()
            .catalog(&room(false))
            .iter()
            .any(|x| x.detail.contains("quiet-orbit"))
    );
    db.export_life_archive().unwrap();
}

#[test]
fn historical_messages_are_searchable_without_an_original_receipt() {
    let source = inspect_file(&fixture("instance-v149.zip")).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("life.db");
    let (db, mut map) = setup(&path);
    let chat = source
        .entries
        .iter()
        .find(|r| r.item.key == "instance/mai_messages/1")
        .unwrap()
        .origins[0]
        .key
        .clone();
    map.routes = BTreeMap::from([(chat, route(false))]);
    map.only = Some(BTreeSet::from([
        "instance/mai_messages/1".into(),
        "instance/mai_messages/2".into(),
    ]));
    let proposal = transfer::review(&path, &source, &map, &Tick).unwrap();
    let applied = transfer::apply(&path, &source, &map, &proposal.impact.receipt, &Tick).unwrap();
    assert!(
        applied
            .impact
            .results
            .iter()
            .all(|r| r.decision == Decision::Add)
    );
    let state = db.snapshot().unwrap();
    let rows = state.catalog(&room(false));
    assert_eq!(rows.len(), 2);
    let view =
        rusqlite::Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    let row = rows
        .iter()
        .find(|r| r.detail.contains("quiet-orbit"))
        .unwrap();
    let imported = aionema_runtime::store::archive::semantic_projection(&view, row)
        .unwrap()
        .unwrap();
    assert_eq!(imported.valid_from_ms, None);
    assert!(imported.body.contains("quiet-orbit"));
    let other_id = rows[1].evidence[0].clone();
    let mut forged = rows[0].clone();
    forged.evidence[0] = other_id;
    assert!(
        aionema_runtime::store::archive::semantic_projection(&view, &forged)
            .unwrap()
            .is_none()
    );
}

#[test]
fn opposing_evidence_prevents_an_old_claim_from_entering_the_live_catalog() {
    let archive = semantic_fixture(|_, s| {
        let claim = &mut s["tables"]["fact_claims"][0];
        claim["status"] = json!("active");
        claim["valid_from"] = Value::Null;
        claim["valid_to"] = Value::Null;
        s["tables"]["fact_evidence"][0]["stance"] = json!("against");
    });
    let src = inspect("fixture.amembundle", &archive).unwrap();
    let claim = src
        .entries
        .iter()
        .find(|row| row.item.key == "claim/old")
        .unwrap();
    assert_eq!(claim.item.status, Status::Frozen);
    assert_eq!(claim.item.text, "West");
    assert_eq!(claim.item.parents, ["paragraph/one"]);
}

#[test]
fn cli_plan_and_apply_use_the_same_chat_and_shared_knowledge_selection() {
    let source = fixture("instance-v149.zip");
    let file = source.to_str().unwrap();
    let listing = cli(&["inspect", file]);
    let origin = |key: &str| {
        let row = listing["objects"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["key"] == key)
            .unwrap();
        assert_eq!(row["status"], "active");
        assert_eq!(row["origins"].as_array().unwrap().len(), 1);
        row["origins"][0]["key"].as_str().unwrap().to_owned()
    };
    let chat = origin("instance/mai_messages/1");
    assert_eq!(origin("instance/jargons/2"), "persona-library");
    assert_eq!(origin("instance/person_info/1"), "persona-library");
    assert_eq!(origin("instance/person_info/2"), "persona-library");
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("life.db");
    let profile = tmp.path().join("birth.json");
    std::fs::write(&profile, serde_json::to_vec(&birth()).unwrap()).unwrap();
    let init = cli(&["init", path.to_str().unwrap(), profile.to_str().unwrap()]);
    let map = Mapping {
        namespace: "legacy test".into(),
        life: serde_json::from_value(init["life"].clone()).unwrap(),
        routes: BTreeMap::from([
            (chat, route(false)),
            ("persona-library".into(), route(false)),
        ]),
        exclude: BTreeSet::new(),
        birth_persona: None,
        only: Some(BTreeSet::from([
            "instance/jargons/1".into(),
            "instance/jargons/2".into(),
            "instance/expressions/1".into(),
            "instance/person_info/1".into(),
            "instance/person_info/2".into(),
        ])),
    };
    let mapping = tmp.path().join("mapping.json");
    std::fs::write(&mapping, serde_json::to_vec(&map).unwrap()).unwrap();
    let path = path.to_str().unwrap();
    let mapping = mapping.to_str().unwrap();
    let plan = cli(&["plan", path, file, mapping]);
    let applied = cli(&[
        "apply",
        path,
        file,
        mapping,
        plan["impact"]["receipt"].as_str().unwrap(),
    ]);
    assert_eq!(applied["impact"]["results"], plan["impact"]["results"]);
    let db = Ledger::open_read_only(Path::new(path)).unwrap();
    let state = db.snapshot().unwrap();
    let catalog = state.catalog(&room(false));
    assert_eq!(catalog.len(), 6); // Includes the local term's source message.
    assert!(
        catalog
            .iter()
            .any(|entry| entry.label == "two-room word" && entry.detail == "a mixed origin")
    );
    assert!(
        catalog
            .iter()
            .any(|entry| entry.kind == Kind::Expression && entry.detail == "Raise a lantern.")
    );
    let people = catalog
        .iter()
        .filter(|entry| entry.kind == Kind::Person)
        .collect::<Vec<_>>();
    assert_eq!(people.len(), 2);
    assert_ne!(people[0].speaker, people[1].speaker);
    assert!(state.catalog(&room(true)).is_empty());
    assert_eq!(db.archive_history(&room(false), 0, 100).unwrap().len(), 1);
    let repeat = cli(&["plan", path, file, mapping]);
    assert!(
        repeat["impact"]["results"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["decision"] == "duplicate")
    );
}

#[test]
fn exchange_import_uses_per_entry_counts_and_replay_does_not_increment_them() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life.db");
    let (mut db, mut map) = setup(&path);
    for export in [
        json!({"type":"maibot.expression.export","version":1,"count":3,"expressions":[
            {"situation":"Welcome","style":"Come aboard","count":21},
            {"situation":"Farewell","style":"Safe travels"},
            {"situation":"Thanks","style":"Much obliged","count":-7}
        ]}),
        json!({"type":"maibot.jargon.export","version":2,"count":2,"jargons":[
            {"content":"Gust","meaning":"Sudden wind","is_jargon":true,"is_complete":true,"count":"41"},
            {"content":"Old chart","meaning":"Wrong meaning","is_jargon":false,"is_complete":true,"count":500}
        ]}),
    ] {
        let source = inspect("export.json", &serde_json::to_vec(&export).unwrap())
            .unwrap()
            .for_chat_import();
        let origin = source.entries[0].origins[0].key.clone();
        map.routes = BTreeMap::from([(origin, route(false))]);
        let prepared = transfer::prepare(&source, &map).unwrap();
        let plan = db.preview_import(&prepared.batch).unwrap();
        db.apply_import(&prepared.batch, &prepared.images, &plan.receipt, &Tick)
            .unwrap();
        let repeat = db.preview_import(&prepared.batch).unwrap();
        assert!(
            repeat
                .results
                .iter()
                .all(|row| row.decision == Decision::Duplicate)
        );
        db.apply_import(&prepared.batch, &prepared.images, &repeat.receipt, &Tick)
            .unwrap();
    }
    let snapshot = db.snapshot().unwrap();
    let catalog = snapshot.catalog(&room(false));
    assert_eq!(catalog.len(), 4);
    for (label, count) in [
        ("Welcome", 21),
        ("Farewell", 1),
        ("Thanks", 1),
        ("Gust", 41),
    ] {
        let entry = catalog.iter().find(|row| row.label == label).unwrap();
        let usage = entry.language.unwrap();
        assert_eq!(usage.count, count);
        assert!(usage.interpreted_at.is_none());
    }
    db.export_life_archive().unwrap();
}
