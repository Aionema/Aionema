//! Synthetic originals exercise both media intake and local archive restoration.
use super::*;
use image::ImageEncoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};

pub(super) fn png(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::new();
    PngEncoder::new_with_quality(
        &mut out,
        CompressionType::Uncompressed,
        FilterType::NoFilter,
    )
    .write_image(
        &vec![42; (width * height * 4) as usize],
        width,
        height,
        image::ExtendedColorType::Rgba8,
    )
    .unwrap();
    out
}

pub(super) fn picture(id: &str, digest: Option<&str>, sticker: bool) -> Placed {
    let mut row = batch().items.remove(0);
    row.item.key = id.into();
    row.item.category = if sticker {
        "legacy-emoji"
    } else {
        "legacy-image"
    }
    .into();
    row.item.metadata = json!({});
    row.item.status = Status::Active;
    row.item.projection = Some(if sticker { Kind::Sticker } else { Kind::Memory });
    row.item.image = digest.map(str::to_owned);
    row.item.text = if digest.is_some() {
        String::new()
    } else {
        "Archived description".into()
    };
    row
}

#[test]
fn streamed_originals_are_scoped_deduplicated_and_restorable() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life");
    let mut db = open(&path);
    let bytes = png(120, 5000);
    let hash = sha(&bytes);
    assert!(bytes.len() > chat::MAX_MEDIA);
    assert!(chat::inspect(&bytes).is_err());
    let tall = png(1, 9000);
    assert!(chat::inspect(&tall).is_err());
    assert_eq!(validate_image(&tall).unwrap().digest, sha(&tall));
    assert!(validate_image(&bytes[..100]).is_err());
    let mut batch = batch();
    batch.items.extend([
        picture("photo", Some(&hash), false),
        picture("emoji", Some(&hash), true),
        picture("caption", None, false),
        picture("old-emoji", None, true),
    ]);
    let receipt = db.preview_import(&batch).unwrap().receipt;
    let mut progress = Vec::new();
    let mut reads = 0;
    let impact = db
        .apply_import_streamed(
            &batch,
            &mut |h| {
                assert_eq!(h, hash);
                reads += 1;
                Ok(bytes.clone())
            },
            &receipt,
            None,
            &Timestamp(10),
            &mut |n, total| progress.push((n, total)),
        )
        .unwrap();
    assert_eq!(reads, 1);
    assert_eq!(progress, (0..=5).map(|n| (n, 5)).collect::<Vec<_>>());
    assert!(
        db.apply_import_streamed(
            &batch,
            &mut |_| panic!("replay requested the same media"),
            &receipt,
            None,
            &Timestamp(11),
            &mut |_, _| {}
        )
        .unwrap()
        .replayed
    );
    drop(db);
    let db = Ledger::open(&path).unwrap();
    let room = scope("first");
    let s = db.snapshot().unwrap();
    assert!(s.event(impact.results[0].event.as_ref().unwrap()).is_none());
    let visual = recall::VisualDependencies::new(&s);
    for row in &impact.results[1..] {
        assert!(visual.visual_input(row.event.as_ref().unwrap()));
    }
    assert!(db.memory_records(&room).unwrap().is_empty());
    let items = s.catalog(&room);
    assert_eq!(items.len(), 4);
    for (record, result) in batch.items[1..].iter().zip(&impact.results[1..]) {
        let item = items
            .iter()
            .find(|r| r.evidence.first() == result.event.as_ref())
            .unwrap();
        assert_eq!(Some(item.kind), record.item.projection);
        assert_eq!(
            item.media.as_ref().map(|m| &m.digest),
            record.item.image.as_ref()
        );
    }
    for row in &impact.results[1..3] {
        let event = row.event.as_deref().unwrap();
        assert_eq!(
            db.archived_original(&room, event).unwrap().unwrap().1,
            bytes
        );
    }
    assert!(db.chat_media(&scope("second"), &hash).unwrap().is_none());
    assert_eq!(db.chat_media(&room, &hash).unwrap().unwrap().1, bytes);
    let restored = dir.path().join("restored");
    let (_, archive) = db.export_life_archive().unwrap().validated().unwrap();
    archive.restore(&restored).unwrap();
    assert_eq!(
        Ledger::open(&restored)
            .unwrap()
            .chat_media(&room, &hash)
            .unwrap()
            .unwrap()
            .1,
        bytes
    );
}

#[test]
fn failed_stream_rolls_back_prior_blobs_sources_and_review_rows() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = open(&dir.path().join("life"));
    let first = png(1, 1);
    let digest = sha(&first);
    let mut batch = batch();
    batch.items.extend([
        picture("one", Some(&digest), false),
        picture("two", Some(&sha(&png(2, 1))), true),
    ]);
    let revision = db.head_revision().unwrap();
    let receipt = db.preview_import(&batch).unwrap().receipt;
    assert!(matches!(
        db.apply_import_streamed(
            &batch,
            &mut |_| Ok(first.clone()),
            &receipt,
            None,
            &Timestamp(10),
            &mut |n, total| assert!(n < total)
        ),
        Err(StoreError::Stale)
    ));
    assert_eq!(db.head_revision().unwrap(), revision);
    let room = scope("first");
    assert!(db.chat_media(&room, &digest).unwrap().is_none());
    assert!(db.archived_events(&room).unwrap().is_empty());
    assert!(db.archive_reviews(&room).unwrap().is_empty());
    assert_eq!(db.preview_import(&batch).unwrap().receipt, receipt);
}

#[test]
fn activation_and_first_search_preserve_multiple_pages_of_verified_imports() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("life");
    let profile = BirthProfile {
        name: "Synthetic".into(),
        source: "offline archive".into(),
        grants: ["first", "second"]
            .map(|name| Grant {
                scope: scope(name),
                can_send: true,
            })
            .to_vec(),
    };
    let mut db = Ledger::create(&path, profile, &Timestamp(0), Gate::Relevant).unwrap();
    let mut batch = batch();
    let template = batch.items[0].clone();
    for n in 100..360 {
        let mut entry = template.clone();
        entry.item.key = format!("message/{n}");
        entry.item.text = format!("Celestial map {n}");
        entry.item.metadata["row_id"] = json!(n);
        entry.item.metadata["receipt_evidence"] = json!("received");
        entry.item.metadata["received_at"] = json!(n);
        entry.item.status = Status::Active;
        if n == 359 {
            entry.scope = scope("second");
            entry.item.text = "Private lunar calendar".into();
        }
        batch.items.push(entry);
    }
    let outcome = apply(&mut db, &batch);
    db.transition(Lifecycle::Active, &Timestamp(11)).unwrap();
    drop(db);
    let db = Ledger::open(&path).unwrap();
    let room = scope("first");
    let retained = db.memory_records(&room).unwrap();
    assert_eq!(retained.len(), 259);
    assert_eq!(
        db.memory_catalog(&room, "Celestial", false, 32)
            .unwrap()
            .len(),
        32
    );
    assert!(
        db.memory_catalog(&room, "observatory", false, 32)
            .unwrap()
            .is_empty()
    );
    assert!(
        db.memory_catalog(&room, "lunar", false, 32)
            .unwrap()
            .is_empty()
    );
    assert_eq!(db.memory_records(&scope("second")).unwrap().len(), 1);
    assert_eq!(db.archive_reviews(&room).unwrap().len(), 1);
    assert_eq!(db.head_revision().unwrap(), 3);
    assert_eq!(db.snapshot().unwrap().birth().life_id, outcome.life);
    let count: i64 = db
        .connection
        .query_row("SELECT count(*) FROM lm_fts_records", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 259);
}

#[test]
fn oversized_originals_preserve_only_event_bound_operator_access() {
    // Just over the live pixel budget. The import path reads no frame.
    let image = image::DynamicImage::new_luma8(4097, 4096);
    let encode = |format| {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image.write_to(&mut bytes, format).unwrap();
        bytes.into_inner()
    };
    let jpeg = encode(image::ImageFormat::Jpeg);
    let png = encode(image::ImageFormat::Png);
    assert!(validate_original(&self::png(3, 5)).is_err());
    for bytes in [&jpeg, &png] {
        assert!(validate_image(bytes).is_err());
        assert_eq!(validate_original(bytes).unwrap().digest, sha(bytes));
        assert!(validate_original(&bytes[..bytes.len() - 1]).is_err());
    }
    let aux = self::png(3, 5);
    let mut paired =
        b"\xff\xd8\xff\xe2\x00\x3eMPF\0II*\0\x08\0\0\0\x01\0\x02\xb0\x07\0\x20\0\0\0\x16\0\0\0"
            .to_vec();
    paired.resize(52, 0);
    paired.extend_from_slice(&(jpeg.len() as u32).to_le_bytes());
    paired.extend_from_slice(&(jpeg.len() as u32 + 54).to_le_bytes());
    paired.resize(66, 0);
    paired.extend_from_slice(&jpeg[2..]);
    paired.extend_from_slice(&jpeg);
    assert!(validate_original(&paired).is_ok());
    paired[56] ^= 1;
    assert!(validate_original(&paired).is_err());
    paired.truncate(jpeg.len() + 64);
    paired.extend_from_slice(&aux);
    assert!(validate_original(&paired).is_err());
    let mut broken = png.clone();
    let pixel = broken.len() / 2;
    broken[pixel] ^= 1;
    assert!(validate_original(&broken).is_err());

    let dir = tempfile::tempdir().unwrap();
    let mut db = open(&dir.path().join("life"));
    let room = scope("first");
    let mut source = batch();
    let mut row = picture("large-photo", Some(&sha(&jpeg)), false);
    row.item.metadata["resource_status"] = json!("original_only");
    row.item.text = "Private panorama".into();
    source.items.push(row.clone());
    row.item.key = "large-emoji".into();
    row.item.category = "legacy-emoji".into();
    row.item.image = Some(sha(&png));
    row.item.projection = Some(Kind::Sticker);
    source.items.push(row);
    assert!(db.preview_import(&source).is_err());
    source.items[2].item.projection = Some(Kind::Memory);
    let receipt = db.preview_import(&source).unwrap().receipt;
    let impact = db
        .apply_import_streamed(
            &source,
            &mut |h| {
                Ok(if h == sha(&jpeg) {
                    jpeg.clone()
                } else {
                    png.clone()
                })
            },
            &receipt,
            None,
            &Timestamp(10),
            &mut |_, _| {},
        )
        .unwrap();
    let event = impact.results[1].event.as_deref().unwrap();
    let emoji = impact.results[2].event.as_deref().unwrap();
    let pending = impact.results[0].event.as_deref().unwrap();
    assert!(db.archived_original(&room, pending).unwrap().is_none());
    assert!(db.archived_original(&room, &sha(&jpeg)).unwrap().is_none());
    assert!(
        db.archived_original(&scope("second"), event)
            .unwrap()
            .is_none()
    );
    assert!(db.archived_original(&scope("unknown"), event).is_err());
    assert!(db.memory_records(&room).unwrap().is_empty());
    assert!(
        db.snapshot()
            .unwrap()
            .catalog(&room)
            .iter()
            .all(|v| v.kind == Kind::Memory)
    );
    assert!(db.chat_media(&room, &sha(&jpeg)).unwrap().is_none());
    assert!(db.chat_media(&room, &sha(&png)).unwrap().is_none());
    assert_eq!(
        db.archived_original(&room, event).unwrap().unwrap(),
        ("image/jpeg".into(), jpeg.clone())
    );

    let path = dir.path().join("restored");
    let (_, archive) = db.export_life_archive().unwrap().validated().unwrap();
    archive.restore(&path).unwrap();
    let mut restored = Ledger::open(&path).unwrap();
    assert_eq!(
        restored.archived_original(&room, emoji).unwrap().unwrap(),
        ("image/png".into(), png)
    );
    let report = restored
        .erase_evidence(impact.life, &room, event, &Timestamp(11))
        .unwrap();
    assert_eq!(report.removed_media, 1);
    assert!(restored.archived_original(&room, event).unwrap().is_none());
    assert!(restored.archived_original(&room, emoji).unwrap().is_some());
    restored
        .set_source_access(
            &who("operator"),
            impact.life,
            0,
            &room,
            access::Mode::Disabled,
            &Timestamp(12),
        )
        .unwrap();
    assert!(restored.archived_original(&room, emoji).is_err());
}
