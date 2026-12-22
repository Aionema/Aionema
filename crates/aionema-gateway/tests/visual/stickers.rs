use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha256};

fn observation() -> Value {
    json!({"description":"A cat waves goodbye","category":"sticker","tags":["cheerful"],"ocr":"ignored","uncertain":[]})
}

fn settings(host: &Host, learn: bool, use_it: bool) {
    let path = "/api/learning-settings";
    let view = state(host.get(path));
    let mut policy = view["settings"].clone();
    policy["sticker"] = json!({"learn": learn, "use": use_it});
    state(host.post(path, json!({"version":view["version"],"settings":policy})));
}

#[test]
fn sticker_learning_is_scoped_to_the_current_attachment_and_authorized_picture() {
    let dir = tempfile::tempdir().unwrap();
    let sends = platforms::with_onebot(dir.path(), |h| {
        let registration = state(h.post(
            "/api/rooms",
            json!({
                "platform":"onebot","account":"42","conversation":"77"
            }),
        ));
        let group = registration["id"].as_str().unwrap();
        let models = Models::install(h, group);
        let policy = state(h.post(POLICY, change(&state(h.get(POLICY)), true)));
        let send = |id, file: &str, subtype| {
            let msg = platforms::qq(
                id,
                json!([{"type":"at","data":{"qq":"42"}},
                {"type":"image","data":{"file":format!("base64://{file}"),"sub_type":subtype}}]),
            );
            let result = state(platforms::signed_qq(h, msg));
            assert_eq!(result["media"], "stored");
        };
        let digest = |file: &str| format!("{:x}", Sha256::digest(STANDARD.decode(file).unwrap()));
        let hint = |file: &str| {
            json!({"choice":"silence","learn":[
                {"kind":"sticker","quote":digest(file),"label":"开心","detail":"挥手告别"},
                {"kind":"person","quote":"Mira","label":"Mira","detail":"Mira"}
            ]})
        };
        models.next_choice(hint(PNG));
        send(100, PNG, 0);
        assert!(h.catalog(group).is_empty());
        models.calls.lock().unwrap().next_picture = Some(observation());
        models.next_choice(hint(RELATED_PNG));
        send(101, RELATED_PNG, 1);
        let catalog = h.catalog(group);
        assert_eq!(catalog.len(), 1);
        assert_eq!(catalog[0]["label"], "开心");
        assert_eq!(catalog[0]["detail"], "挥手告别");
        assert_eq!(catalog[0]["media"]["presentation"], "sticker");
        assert_eq!(catalog[0]["media"]["digest"], digest(RELATED_PNG));
        assert_eq!(catalog[0]["evidence"].as_array().unwrap().len(), 1);
        settings(h, false, true);
        models.calls.lock().unwrap().next_picture = Some(observation());
        models.next_choice(hint(UNRELATED_PNG));
        send(102, UNRELATED_PNG, 1);
        assert_eq!(h.catalog(group), catalog);
        models.next_choice(json!({"choice":"sticker","digest":digest(RELATED_PNG),"text":""}));
        let sent = state(platforms::signed_qq(
            h,
            platforms::qq(103, json!("[CQ:at,qq=42]Bye!")),
        ));
        assert!(sent["status"]["delivered"].is_string(), "{sent}");
        let lines = state(h.get(&format!("/api/rooms/{group}/messages")));
        let calls = models.counts();
        for from_subject in [false, true] {
            let item = lines["messages"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| {
                    r["from_subject"] == from_subject && r["media"]["digest"] == digest(RELATED_PNG)
                })
                .unwrap();
            let view = state(description(h, group, item));
            assert_eq!(
                view["observation"]["picture"]["description"],
                "A cat waves goodbye"
            );
            assert_eq!(view["sticker"]["label"], "开心");
            assert_eq!(view["sticker"]["detail"], "挥手告别");
        }
        assert_eq!(models.counts(), calls);
        let record = state(h.post(POLICY, change(&policy, false)));
        assert_eq!(record["enabled"], false);
        assert!(h.catalog(group).is_empty());
        assert_eq!(
            h.get(&format!("/api/rooms/{group}/media/{}", digest(RELATED_PNG)))
                .status(),
            200
        );
    });
    assert_eq!(sends, 1);
}

#[test]
fn animated_sticker_uses_only_an_authorized_first_frame_and_keeps_original_bytes() {
    use image::{Frame, Rgba, RgbaImage, codecs::gif::GifEncoder};
    let mut bytes = Vec::new();
    {
        let mut writer = GifEncoder::new(&mut bytes);
        for red in [0, 255] {
            writer
                .encode_frame(Frame::new(RgbaImage::from_pixel(
                    2,
                    2,
                    Rgba([red, 50, 80, 255]),
                )))
                .unwrap();
        }
    }
    let raw = STANDARD.encode(&bytes);
    let digest = format!("{:x}", Sha256::digest(&bytes));
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let group = room(&h, "gallery", false);
    let models = Models::install(&h, &group);
    let policy = state(h.post(POLICY, change(&state(h.get(POLICY)), true)));
    assert_eq!(policy["first_frame"], false);
    models.next_choice(json!({"choice":"silence"}));
    h.send(&group, "old", "", Some(&raw));
    assert_eq!(models.counts(), (1, 0, 0));
    assert!(h.catalog(&group).is_empty());
    let mut grant = change(&policy, true);
    grant["first_frame"] = json!(true);
    let policy = state(h.post(POLICY, grant));
    assert_eq!(policy["first_frame"], true);
    let long = format!(
        "{}End of sticker description.",
        "A cat waves goodbye. ".repeat(30)
    );
    let mut scene = observation();
    scene["description"] = json!(long);
    models.calls.lock().unwrap().next_picture = Some(scene);
    models.next_choice(json!({"choice":"silence"}));
    h.send(&group, "new", "", Some(&raw));
    assert_eq!(models.counts(), (2, 1, 1));
    let catalog = h.catalog(&group);
    assert_eq!(catalog.len(), 1);
    assert_eq!(catalog[0]["kind"], "sticker");
    assert_eq!(catalog[0]["label"], "cheerful");
    assert_eq!(catalog[0]["detail"], long);
    assert_eq!(catalog[0]["media"]["animated"], true);
    assert_eq!(catalog[0]["media"]["digest"], digest);
    let png = STANDARD
        .decode(&models.calls.lock().unwrap().images[0])
        .unwrap();
    let frame = image::load_from_memory(&png).unwrap().to_rgba8();
    assert_eq!(frame.get_pixel(0, 0).0, [0, 50, 80, 255]);
    assert_eq!(
        h.get(&format!("/api/rooms/{group}/media/{digest}"))
            .bytes()
            .unwrap()
            .as_ref(),
        bytes
    );
    settings(&h, true, false);
    models.next_choice(json!({"choice":"silence","learn":[{"kind":"sticker","label":"fake","detail":"other","quote":digest}]}));
    h.send(&group, "text", "cheerful", None);
    assert_eq!(h.catalog(&group), catalog);
    assert!(
        !models.last_chat()["learned"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "sticker")
    );
}

#[test]
fn learner_requires_a_current_visual_recipient_and_retires_sticker_on_revocation() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let group = room(&h, "gallery", false);
    let models = Models::install(&h, &group);
    let original = state(h.post(POLICY, change(&state(h.get(POLICY)), true)));
    let digest = format!(
        "{:x}",
        Sha256::digest(STANDARD.decode(RELATED_PNG).unwrap())
    );
    let learner = bindings::Endpoint::scripted(
        "organizer",
        vec![],
        vec![
            json!({"learn":[]}),
            json!({"learn":[{"kind":"sticker","label":"Farewell","detail":"A cheerful goodbye","quote":digest},
            {"kind":"memory","label":"cat","detail":"cat","quote":"cat"}]}),
        ],
    );
    learner.install(&h, "organizer");
    chat_roles::set(&h, "learner", "organizer");
    let policy = state(h.get(POLICY));
    assert_ne!(policy["token"], original["token"]);
    assert_eq!(policy["enabled"], true);
    assert_eq!(policy["learner_current"], false);
    models.calls.lock().unwrap().next_picture = Some(observation());
    models.next_choice(json!({"choice":"silence"}));
    h.send(&group, "before", "", Some(PNG));
    assert!(h.catalog(&group).is_empty());
    let policy = state(h.post(POLICY, change(&policy, true)));
    assert_eq!(policy["learner_current"], true);
    models.calls.lock().unwrap().next_picture = Some(observation());
    models.next_choice(json!({"choice":"silence"}));
    h.send(&group, "after", "", Some(RELATED_PNG));
    initiative::until(|| !h.catalog(&group).is_empty());
    let items = h.catalog(&group);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["label"], "Farewell");
    assert_eq!(learner.count(), 2);
    let input = learner.last_chat_context();
    assert_eq!(input["allowed"], json!(["sticker"]));
    assert_eq!(input["sticker"]["digest"], digest);
    assert!(input["sticker"].get("ocr").is_none());
    assert!(!input.to_string().contains(RELATED_PNG));
    state(h.post(POLICY, change(&policy, false)));
    assert!(h.catalog(&group).is_empty());
}
