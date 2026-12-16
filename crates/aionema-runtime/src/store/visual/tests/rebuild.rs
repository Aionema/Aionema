use super::super::rebuild::{GrantSpec, Input, Job, Output, Work};
use super::*;

fn grant(semantic: bool, image: bool) -> GrantSpec {
    GrantSpec {
        generation: KEY.into(),
        image_generation: image.then(|| IMAGE_KEY.into()),
        semantic,
        daily_limit: 20,
    }
}

fn receive(db: &mut Ledger, id: &str, red: u8) {
    let mut buffer = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(2, 2, image::Rgb([red, 0, 0]))
        .write_to(&mut buffer, image::ImageFormat::Png)
        .unwrap();
    let mut msg = input(&room("alpha"), id, id, false, None);
    msg.attachment = Some(buffer.into_inner());
    db.receive_chat(msg, &NOW).unwrap();
    accept(db, id);
}

fn history(db: &mut Ledger, spec: &GrantSpec) -> Job {
    let sc = room("alpha");
    let p = db.rebuild_preview(spec, &sc, 100, &NOW).unwrap();
    db.start_rebuild(spec, &sc, 100, &p.receipt, &NOW).unwrap()
}

fn step(db: &mut Ledger, spec: &GrantSpec) -> Work {
    db.claim_rebuild(spec, &NOW).unwrap().unwrap()
}

fn job(db: &Ledger) -> Job {
    db.rebuild_job().unwrap().unwrap()
}

fn task(db: &mut Ledger, spec: &GrantSpec, action: &str) -> Job {
    let j = job(db);
    db.control_rebuild(spec, &j.id, j.version, action, &NOW)
        .unwrap()
}

#[test]
fn historical_window_is_frozen_and_only_drives_local_recall() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = start(&tmp.path().join("life.db"));
    let sc = room("alpha");
    let spec = grant(true, true);
    db.reset_visual(None, &NOW).unwrap();
    receive(&mut db, "outside", 1);
    receive(&mut db, "map", 2);
    db.receive_chat(
        input(&sc, "secret", "confidential picture", true, None),
        &NOW,
    )
    .unwrap();
    hold(&mut db, "secret");
    db.receive_chat(input(&sc, "plugin", "/help", true, None), &NOW)
        .unwrap();
    db.receive_chat(input(&room("other"), "foreign", "other", true, None), &NOW)
        .unwrap();
    accept(&mut db, "foreign");
    let mut gif = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(2, 2)
        .write_to(&mut gif, image::ImageFormat::Gif)
        .unwrap();
    let mut msg = input(&sc, "gif", "unsupported", false, None);
    msg.attachment = Some(gif.into_inner());
    db.receive_chat(msg, &NOW).unwrap();
    accept(&mut db, "gif");
    db.reset_visual(Some(KEY), &NOW).unwrap();
    db.reset_image_index(KEY, Some(IMAGE_KEY), &NOW).unwrap();
    let preview = db.rebuild_preview(&spec, &sc, 1, &NOW).unwrap();
    assert_eq!(
        (
            preview.eligible,
            preview.selected,
            preview.calls,
            preview.remaining
        ),
        (2, 1, 3, 20)
    );
    assert!(
        db.start_rebuild(&spec, &sc, 2, &preview.receipt, &NOW)
            .is_err()
    );
    let j = db
        .start_rebuild(&spec, &sc, 1, &preview.receipt, &NOW)
        .unwrap();
    assert!(
        db.start_rebuild(&spec, &sc, 1, &preview.receipt, &NOW)
            .is_err()
    );
    let work = step(&mut db, &spec);
    assert!(matches!(work.input, Input::Describe(_)));
    db.finish_rebuild(&spec, &work, Output::Picture(picture()), &NOW)
        .unwrap();
    let text = step(&mut db, &spec);
    assert!(matches!(&text.input, Input::Text(t) if t.ends_with("\nmap")));
    db.finish_rebuild(&spec, &text, Output::Vector(vec![1.0, 2.0]), &NOW)
        .unwrap();
    db.receive_chat(input(&sc, "question", "map", false, None), &NOW)
        .unwrap();
    color_picture(&mut db, &sc, "new", "map", 3, None);
    let work = step(&mut db, &spec);
    assert!(matches!(work.input, Input::Image(_)));
    assert_eq!(job(&db).version, j.version);
    assert_eq!(db.visual_stats(KEY, &NOW).unwrap().pictures, 1);
    db.finish_rebuild(&spec, &work, Output::Vector(vec![1.0]), &NOW)
        .unwrap();
    assert_eq!(job(&db).status, "completed");
    assert_eq!(job(&db).used, 3);
    assert_eq!(db.visual_stats(KEY, &NOW).unwrap().pictures, 2);
    assert!(db.lookup_picture(KEY, &sc, "outside").unwrap().is_none());
    assert!(!db.eligible_visual(KEY, &sc, "map", &NOW).unwrap());
    assert!(!db.claim_visual(KEY, &sc, "map", "query", 20, &NOW).unwrap());
    assert!(
        !db.claim_image_embedding(KEY, IMAGE_KEY, &sc, "map", 20, &NOW)
            .unwrap()
    );
    assert_eq!(
        db.recall_pictures(KEY, &sc, "question", None)
            .unwrap()
            .iter()
            .map(|v| v.event.as_str())
            .collect::<Vec<_>>(),
        ["map"]
    );
    assert_eq!(db.rebuild_preview(&spec, &sc, 2, &NOW).unwrap().selected, 1);
}

#[test]
fn crash_recovery_pause_retry_and_shared_utc_meter_preserve_staging() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("life.db");
    let mut db = start(&path);
    let sc = room("alpha");
    let mut spec = grant(true, false);
    spec.daily_limit = 4;
    receive(&mut db, "one", 1);
    let j = history(&mut db, &spec);
    assert!(
        !db.claim_visual(KEY, &sc, "one", "describe", 20, &NOW)
            .unwrap()
    );
    let lost = step(&mut db, &spec);
    drop(db);
    let mut db = Ledger::open(&path).unwrap();
    assert!(db.claim_rebuild(&spec, &NOW).unwrap().is_none());
    db.recover_rebuild().unwrap();
    assert_eq!(job(&db).status, "interrupted");
    assert!(
        db.control_rebuild(&spec, &j.id, j.version, "resume", &NOW)
            .is_err()
    );
    task(&mut db, &spec, "resume");
    let work = step(&mut db, &spec);
    assert!(
        db.finish_rebuild(&spec, &lost, Output::Picture(picture()), &NOW)
            .is_err()
    );
    task(&mut db, &spec, "pause");
    db.finish_rebuild(&spec, &work, Output::Picture(picture()), &NOW)
        .unwrap();
    assert_eq!(job(&db).status, "paused");
    assert!(db.claim_rebuild(&spec, &NOW).unwrap().is_none());
    task(&mut db, &spec, "resume");
    db.recover_rebuild().unwrap();
    assert_eq!(job(&db).status, "running");
    let text = step(&mut db, &spec);
    assert!(matches!(text.input, Input::Text(_)));
    db.finish_rebuild(&spec, &text, Output::Vector(vec![f32::NAN]), &NOW)
        .unwrap();
    assert_eq!(job(&db).status, "failed");
    assert_eq!(job(&db).failed, 1);
    assert_eq!(job(&db).done, 0);
    color_picture(&mut db, &sc, "live", "newer", 2, None);
    task(&mut db, &spec, "retry");
    assert!(db.claim_rebuild(&spec, &NOW).unwrap().is_none());
    assert_eq!(job(&db).status, "budget");
    assert!(db.lookup_picture(KEY, &sc, "one").unwrap().is_none());
    assert_eq!(db.visual_stats(KEY, &NOW).unwrap().today, 4);
    let next = Timestamp(86_400_000);
    let j = job(&db);
    db.control_rebuild(&spec, &j.id, j.version, "resume", &next)
        .unwrap();
    let text = db.claim_rebuild(&spec, &next).unwrap().unwrap();
    assert!(matches!(text.input, Input::Text(_)));
    db.finish_rebuild(&spec, &text, Output::Vector(vec![1.0]), &next)
        .unwrap();
    assert_eq!(job(&db).status, "completed");
    assert_eq!(job(&db).used, 4);
    assert_eq!(db.visual_stats(KEY, &next).unwrap().today, 1);
    assert_eq!(db.visual_stats(KEY, &next).unwrap().pictures, 2);
}

#[test]
fn governance_erases_staged_historical_items_and_rejects_late_results() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = start(&tmp.path().join("life.db"));
    let sc = room("alpha");
    let spec = grant(false, false);
    db.reset_visual(None, &NOW).unwrap();
    for (i, id) in ["remaining", "erased", "quoted", "held"].iter().enumerate() {
        receive(&mut db, id, i as u8);
    }
    db.receive_chat(input(&sc, "reply", "quote", true, Some("quoted")), &NOW)
        .unwrap();
    accept(&mut db, "reply");
    db.reset_visual(Some(KEY), &NOW).unwrap();
    assert_eq!(history(&mut db, &spec).total, 5);
    let work = step(&mut db, &spec);
    db.finish_rebuild(&spec, &work, Output::Picture(picture()), &NOW)
        .unwrap();
    assert_eq!(job(&db).done, 1);
    let held = step(&mut db, &spec);
    db.receive_chat(
        input(&sc, "hold", "/knowledge hold held", false, None),
        &NOW,
    )
    .unwrap();
    assert!(
        db.finish_rebuild(&spec, &held, Output::Picture(picture()), &NOW)
            .is_err()
    );
    db.receive_chat(
        input(
            &sc,
            "correct",
            "Correction: Thursday",
            false,
            Some("quoted"),
        ),
        &NOW,
    )
    .unwrap();
    correct(&mut db, "correct");
    let life = db.snapshot().unwrap().birth().life_id;
    db.erase_evidence(life, &sc, "erased", &NOW).unwrap();
    assert_eq!((job(&db).done, job(&db).skipped), (0, 4));
    let work = step(&mut db, &spec);
    db.transition(Lifecycle::Suspended, &NOW).unwrap();
    assert!(
        db.finish_rebuild(&spec, &work, Output::Picture(picture()), &NOW)
            .is_err()
    );
    db.transition(Lifecycle::Active, &NOW).unwrap();
    task(&mut db, &spec, "resume");
    let work = step(&mut db, &spec);
    db.recall_chat(
        Event {
            version: 1,
            id: "recall".into(),
            scope: sc.clone(),
            speaker: "member".into(),
            platform_time: None,
            text: "recalled".into(),
            kind: EventKind::Withdraw {
                question: "remaining".into(),
            },
        },
        &NOW,
    )
    .unwrap();
    assert!(
        db.finish_rebuild(&spec, &work, Output::Picture(picture()), &NOW)
            .is_err()
    );
    assert_eq!(job(&db).skipped, 5);
    assert_eq!(job(&db).status, "completed");
    assert_eq!(
        db.rebuild_preview(&spec, &sc, 100, &NOW).unwrap().eligible,
        0
    );
    assert!(db.list_pictures(KEY, &sc, "").unwrap().is_empty());
}

#[test]
fn cancelled_receipts_cannot_replay_and_new_image_grants_cannot_expand_a_batch() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = start(&tmp.path().join("life.db"));
    let sc = room("alpha");
    let spec = grant(true, false);
    receive(&mut db, "same", 1);
    let p = db.rebuild_preview(&spec, &sc, 20, &NOW).unwrap();
    history(&mut db, &spec);
    task(&mut db, &spec, "cancel");
    assert!(db.start_rebuild(&spec, &sc, 20, &p.receipt, &NOW).is_err());
    history(&mut db, &spec);
    let work = step(&mut db, &spec);
    db.finish_rebuild(&spec, &work, Output::Picture(picture()), &NOW)
        .unwrap();
    db.reset_image_index(KEY, Some(IMAGE_KEY), &NOW).unwrap();
    assert_eq!(job(&db).status, "cancelled");
    assert!(!super::super::rebuild::reserved(&db.connection, "same").unwrap());
    assert!(db.lookup_picture(KEY, &sc, "same").unwrap().is_none());
    let spec = grant(true, true);
    history(&mut db, &spec);
    let work = step(&mut db, &spec);
    db.reset_visual(Some("rotated"), &NOW).unwrap();
    assert!(
        db.finish_rebuild(&spec, &work, Output::Picture(picture()), &NOW)
            .is_err()
    );
    assert!(db.rebuild_job().unwrap().is_none());
    let new = GrantSpec {
        generation: "rotated".into(),
        ..grant(false, false)
    };
    assert_eq!(db.rebuild_preview(&new, &sc, 20, &NOW).unwrap().selected, 1);
    for can_send in [false, true] {
        db.grant_chat_scope(
            Grant {
                scope: sc.clone(),
                can_send,
            },
            &NOW,
        )
        .unwrap();
    }
    assert_eq!(db.rebuild_preview(&new, &sc, 20, &NOW).unwrap().eligible, 0);
}

#[test]
fn same_file_reuses_only_compatible_results_and_an_image_rotation_preserves_text() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = start(&tmp.path().join("life.db"));
    let sc = room("alpha");
    let spec = grant(true, true);
    db.reset_visual(None, &NOW).unwrap();
    for (id, caption) in [("one", "blue"), ("two", "green"), ("three", "blue")] {
        db.receive_chat(input(&sc, id, caption, true, None), &NOW)
            .unwrap();
        accept(&mut db, id);
    }
    db.reset_visual(Some(KEY), &NOW).unwrap();
    db.reset_image_index(KEY, Some(IMAGE_KEY), &NOW).unwrap();
    history(&mut db, &spec);
    let mut calls = Vec::new();
    while let Some(work) = db.claim_rebuild(&spec, &NOW).unwrap() {
        let out = match &work.input {
            Input::Describe(_) => {
                calls.push("picture");
                Output::Picture(picture())
            }
            Input::Text(text) => {
                calls.push(if text.ends_with("blue") {
                    "blue"
                } else {
                    "green"
                });
                Output::Vector(vec![0.0, 1.0])
            }
            Input::Image(_) => {
                calls.push("image");
                Output::Vector(vec![1.0, 0.0, 1.0])
            }
        };
        db.finish_rebuild(&spec, &work, out, &NOW).unwrap();
    }
    assert_eq!(calls, ["picture", "blue", "image", "green"]);
    assert_eq!(job(&db).done, 3);
    assert_eq!(db.similar_pictures(KEY, &sc, "two").unwrap().len(), 2);
    db.reset_image_index(KEY, Some("new-image"), &NOW).unwrap();
    let spec = GrantSpec {
        image_generation: Some("new-image".into()),
        ..spec
    };
    let p = db.rebuild_preview(&spec, &sc, 20, &NOW).unwrap();
    assert_eq!((p.describe, p.text, p.image), (0, 0, 3));
    assert_eq!(db.visual_stats(KEY, &NOW).unwrap().indexed, 3);
    history(&mut db, &spec);
    let work = step(&mut db, &spec);
    assert!(matches!(work.input, Input::Image(_)));
    db.finish_rebuild(&spec, &work, Output::Vector(vec![1.0]), &NOW)
        .unwrap();
    assert!(db.claim_rebuild(&spec, &NOW).unwrap().is_none());
    assert_eq!((job(&db).done, job(&db).used), (3, 1));
    assert_eq!(db.visual_stats(KEY, &NOW).unwrap().image_indexed, 3);
}
