//! Constructed documents only. No corpus, weights or live accounts.
use super::*;
use std::io::Cursor;
use tempfile::tempdir;
use zip::{ZipWriter, write::SimpleFileOptions};

fn shard(raw: &[u8], dataset: &str, root: &Path) -> Value {
    let mut entry = catalog()["plan"]["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["dataset"] == dataset)
        .unwrap()
        .clone();
    let path = root.join(dataset).join(entry["path"].as_str().unwrap());
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, raw).unwrap();
    let license = b"synthetic fixture only";
    fs::write(root.join(dataset).join("LICENSE"), license).unwrap();
    entry["sha256"] = sha(raw).into();
    entry["license_sha256"] = sha(license).into();
    entry["reviewed_by"] = "local-reviewer".into();
    for field in [
        "original_rights",
        "derived_training",
        "distribution_reviewed",
        "holdout_disjoint",
    ] {
        entry[field] = true.into();
    }
    entry
}

fn prepare_doc(root: &Path, entries: Vec<Value>) -> Result<Value> {
    let plan = root.join("plan.json");
    fs::write(
        &plan,
        serde_json::to_vec(&json!({"schema":1,"files":entries}))?,
    )?;
    prepare(&plan, &root.join("out"))
}

fn archive(member: &str, content: Value) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(vec![]));
    zip.start_file(member, SimpleFileOptions::default())
        .unwrap();
    serde_json::to_writer(&mut zip, &content).unwrap();
    zip.finish().unwrap().into_inner()
}

#[test]
fn official_shaped_training_shards_preserve_only_past_evidence() {
    let t = tempdir().unwrap();
    let root = t.path();
    let cross = archive(
        "train.json",
        json!({"D1":{"goal":["future-goal"],"messages":[
            {"role":"usr","content":"去雨港","user_state":[[1,"地点","目的地","雨港"]]},
            {"role":"sys","content":"已经找到住处。","sys_state":{"relaxed":"private-relaxation"}},
            {"role":"usr","content":"之前想去哪？"},
            {"role":"sys","content":"future-answer"}
        ]}}),
    );
    let kd = json!([{"name":"hidden-entity","messages":[
        {"message":"青舟在哪里？","attrs":[{"name":"青舟","attrname":"地点","attrvalue":"secret-kb"}]},
        {"message":"还没确定。"},
        {"message":"青舟在哪里提过？","attrs":[{"name":"青舟"},{"name":"hidden-entity"}]},{"message":"future-response"}
    ]}]);
    let meeting = json!({"meeting_transcripts":[
        {"speaker":"private-name","content":"Left option."},{"speaker":"person","content":"One constraint."},
        {"speaker":"private-name","content":"Right option."}],
        "specific_query_list":[{"query":"What are the options?","answer":"hidden-answer","relevant_text_span":[["0","0"],[2,2]]},
        {"query":"What was the mood?","relevant_text_span":[]}],
        "general_query_list":[{"query":"hidden-general"}]});
    let entries = vec![
        shard(&cross, "crosswoz", root),
        shard(&serde_json::to_vec(&kd).unwrap(), "kdconv", root),
        shard(&serde_json::to_vec(&meeting).unwrap(), "qmsum", root),
    ];
    let report = prepare_doc(root, entries).unwrap();
    let groups = read_groups(&root.join("out")).unwrap();
    assert_eq!(groups.len(), 4);
    assert_eq!(audit(&root.join("out")).unwrap(), report);
    let bytes = serde_json::to_string(&groups).unwrap();
    for hidden in [
        "future-goal",
        "private-relaxation",
        "future-answer",
        "future-response",
        "hidden-entity",
        "secret-kb",
        "private-name",
        "hidden-answer",
        "hidden-general",
    ] {
        assert!(!bytes.contains(hidden));
    }
    assert_eq!(groups[0].events[0].entities, ["雨港"]);
    assert_eq!(groups[1].events[0].entities, ["青舟"]);
    assert_eq!(groups[1].query_entities, ["青舟"]);
    assert!(groups[0].query_entities.is_empty());
    assert_eq!(groups[1].events.len(), 2);
    assert_eq!(groups[2].split, groups[3].split);
    assert_eq!(groups[2].supervision.slots.len(), 2);
    let label = &groups[2].supervision.labels[&groups[2].events[2].id];
    assert_eq!(label.values(), [Some(1.), None, None, None]);
    assert!(groups[3].supervision.labels.is_empty());
    assert_eq!(groups[3].supervision.outcome, "unknown");
}

#[test]
fn quarantine_and_checksums_precede_any_output() {
    let t = tempdir().unwrap();
    let raw = br#"[{"messages":[{"message":"topic"},{"message":"where?"}]}]"#;
    let valid = shard(raw, "kdconv", t.path());
    for (field, changes) in [
        ("dataset", json!("ChMap-Data")),
        ("dataset", json!("PerLTQA")),
        ("dataset", json!("LongMemEval")),
        ("split", json!("test")),
        ("path", json!("data/film/valid.json")),
        ("path", json!("../train.json")),
        ("revision", json!("main")),
        ("license", json!("CC-BY-NC-4.0")),
        ("holdout_disjoint", json!(false)),
        ("original_rights", json!(false)),
        ("sha256", json!("a".repeat(64))),
        ("license_sha256", json!("a".repeat(64))),
    ] {
        let mut row = valid.clone();
        row[field] = changes;
        assert!(prepare_doc(t.path(), vec![row]).is_err());
        assert!(!t.path().join("out").exists());
    }
    assert!(prepare_doc(t.path(), vec![valid.clone(), valid]).is_err());
    let wrong = shard(&archive("test.json", json!({})), "crosswoz", t.path());
    assert!(prepare_doc(t.path(), vec![wrong]).is_err());
    let invalid=shard(br#"{"meeting_transcripts":[{"speaker":"a","content":"one"}],"specific_query_list":[{"query":"q","relevant_text_span":[[0,1]]}]}"#,"qmsum",t.path());
    assert!(prepare_doc(t.path(), vec![invalid]).is_err());
    assert!(!t.path().join("out").exists());
}

fn synthetic(n: usize) -> Vec<Group> {
    let mut batch = Batch::default();
    timeline::generate(n, &mut batch).unwrap();
    partition::assign(&mut batch.groups, false).unwrap();
    batch.groups
}

#[test]
fn opposite_priorities_preserve_candidates_and_component_splits() {
    let mut groups = synthetic(40);
    let mut partitions = BTreeSet::new();
    for family in groups.chunks_exact(3) {
        let (a, b, negative) = (&family[0], &family[1], &family[2]);
        for g in family {
            validate(g).unwrap();
        }
        partitions.insert(a.split.clone());
        assert_eq!(a.split, b.split);
        assert_eq!(a.split, negative.split);
        assert_eq!(negative.supervision.outcome, "no_recall");
        assert_eq!(a.pair_id, b.pair_id);
        assert_eq!(a.query, b.query);
        assert_ne!(a.events[0].text, b.events[0].text);
        for event in a.events.iter().filter(|e| e.goal.is_some()) {
            assert_eq!(event.goal, a.events[0].goal);
            assert!(event.text.contains(event.goal.as_ref().unwrap()));
        }
        assert!(
            a.events.iter().any(|e| e.candidate
                && e.goal.is_some()
                && a.supervision.labels[&e.id].u == Some(0.))
        );
        assert_eq!(
            serde_json::to_value(&a.events[1..]).unwrap(),
            serde_json::to_value(&b.events[1..]).unwrap()
        );
        for id in a.supervision.slots.iter().flatten() {
            assert_ne!(a.supervision.labels[id].p, b.supervision.labels[id].p);
        }
    }
    assert_eq!(partitions.len(), 4);
    for i in 0..60 {
        assert_eq!(groups[i].split, groups[i + 60].split);
    }
    groups.reverse();
    partition::assign(&mut groups, true).unwrap();
    groups[0].split = if groups[0].split == "train" {
        "dev"
    } else {
        "train"
    }
    .into();
    assert!(partition::assign(&mut groups, true).is_err());
    groups.remove(1);
    assert!(partition::assign(&mut groups, false).is_err());
}

#[test]
fn near_duplicate_text_joins_separate_conversations() {
    let mut groups = synthetic(2);
    let mut a = groups.remove(2);
    let mut b = groups.remove(4);
    b.events = a.events.clone();
    for event in &mut b.events {
        event.id = format!("alias-{}", event.id);
        event.source_ref = format!("other/{}", event.id);
        event.text = event.text.to_uppercase() + "!";
    }
    b.events[0].text.push('x');
    a.split = "train".into();
    b.split = "sealed".into();
    let mut rows = vec![a, b];
    assert!(partition::assign(&mut rows, true).is_err());
    partition::assign(&mut rows, false).unwrap();
    assert_eq!(rows[0].split, rows[1].split);
}

#[test]
fn references_permissions_and_revisions_are_checked_again_on_load() {
    let sample = synthetic(1).remove(0);
    for failure in [
        |g: &mut Group| g.watermark = g.events.last().unwrap().at,
        |g: &mut Group| g.permission = "other".into(),
        |g: &mut Group| g.events[1].candidate = true,
        |g: &mut Group| g.relations[0].evidence_refs = vec!["missing".into()],
        |g: &mut Group| g.supervision.slots[0] = vec![g.events[0].id.clone()],
        |g: &mut Group| g.supervision.labels.values_mut().next().unwrap().m = Some(0.5),
        |g: &mut Group| g.events[1].source_ref = "different/room".into(),
    ] {
        let mut broken = sample.clone();
        failure(&mut broken);
        assert!(validate(&broken).is_err());
    }
    let dir = tempdir().unwrap();
    let out = dir.path().join("set");
    generate(2, &out).unwrap();
    assert!(generate(2, &out).is_err());
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(out.join("groups.jsonl"))
        .unwrap();
    writeln!(file, "{}", serde_json::to_string(&sample).unwrap()).unwrap();
    assert!(read_groups(&out).is_err());
}

#[test]
fn blind_votes_require_independent_review_and_arbitration_without_guessing_p() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("source");
    let out = dir.path().join("output");
    generate(10, &root).unwrap();
    let forms = dir.path().join("forms");
    let count = blind(&root, "alpha", &forms).unwrap();
    assert_eq!(count["tasks"], 27);
    let text = fs::read_to_string(&forms).unwrap();
    assert!(!text.contains("supervision"));
    assert!(!text.contains("split"));
    let mut a: Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    let event = a["prefix"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["candidate"] == true)
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    a["ballot"] =
        json!({"outcome":"answerable","slots":[[event]],"labels":{(event.clone()):[1,0.5,null,1]}});
    let mut b = a.clone();
    b["reviewer"] = "beta".into();
    b["ballot"]["labels"][&event][3] = 0.into();
    let mut c = a.clone();
    c["reviewer"] = "gamma".into();
    c["role"] = "arbitration".into();
    let votes = dir.path().join("votes.jsonl");
    let submit = |rows: &[&Value]| {
        fs::write(
            &votes,
            rows.iter()
                .map(|r| r.to_string())
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .unwrap();
        review(&root, &votes, &out)
    };
    assert!(submit(&[&a]).is_err());
    assert!(submit(&[&a, &a]).is_err());
    assert!(submit(&[&a, &b]).is_err());
    assert!(submit(&[&a, &b, &c]).is_err());
    c["reason"] = "The personal priority is disputed.".into();
    let result = submit(&[&a, &b, &c]).unwrap();
    assert_eq!(audit(&out).unwrap(), result);
    assert_eq!(result["review"]["disputed"]["count"], 1);
    let final_groups = read_groups(&out).unwrap();
    let label = &final_groups[0].supervision.labels[&event];
    assert_eq!(label.values(), [Some(1.), Some(0.5), None, None]);
    assert_eq!(label.origins[0].as_deref(), Some("arbitration"));
    fs::write(out.join("reviews.jsonl"), []).unwrap();
    assert!(read_groups(&out).is_err());
}

#[test]
fn forged_revisions_and_changed_shared_events_are_rejected() {
    let mut groups = synthetic(1);
    let mut row = groups[0].clone();
    row.relations.retain(|e| e.kind != "revises");
    assert!(validate(&row).is_err());
    groups[2].events[0].text = "an incompatible revision".into();
    assert!(partition::assign(&mut groups, true).is_err());
}

#[test]
fn package_isolation_report_is_bound_to_the_actual_split() {
    let t = tempdir().unwrap();
    let root = t.path().join("package");
    generate(2, &root).unwrap();
    let path = root.join("manifest.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    manifest["quality"]["isolation"]["components"] = 0.into();
    fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    assert!(read_groups(&root).is_err());
}
