use super::*;
use reqwest::{Method, blocking::RequestBuilder};

const EDIT_REASON: &str = "Read the destination and platform number again";

fn start(h: &Host, research: &str) -> String {
    state(h.post(
        &format!("{research}/start"),
        json!({"experiment":"correct-picture"}),
    ))["session"]["branch"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn branch_request(h: &Host, method: Method, path: &str, branch: &str) -> RequestBuilder {
    h.client
        .request(method, format!("{}{path}", h.url))
        .header("cookie", &h.cookie)
        .header("x-aionema-request", "console")
        .header("x-aionema-branch", branch)
}

fn view(h: &Host, path: &str, branch: &str) -> Response {
    branch_request(h, Method::GET, path, branch).send().unwrap()
}

fn edit(h: &Host, path: &str, branch: &str, event: &str, version: u64, ocr: &str) -> Response {
    branch_request(h, Method::PATCH, path, branch)
        .json(
            &json!({"event":event,"expected_version":version,"reason":EDIT_REASON,"picture":{
                "description":"A station departure board","ocr":ocr,"category":"photo",
                "tags":["station"],"uncertain":["departure time"]
            }}),
        )
        .send()
        .unwrap()
}

fn preview(h: &Host, pictures: &str, event: &str, version: u64) -> Value {
    state(h.post(
        &format!("{pictures}/preview"),
        json!({"event":event,"expected_version":version}),
    ))
}

fn apply(h: &Host, pictures: &str, branch: &str, event: &str, ticket: &Value) -> Response {
    branch_request(h, Method::POST, &format!("{pictures}/apply"), branch)
        .json(&json!({"event":event,"token":ticket["token"],"life_id":ticket["life_id"]}))
        .send()
        .unwrap()
}

#[test]
fn confirmed_picture_correction_updates_recall_and_preserves_independent_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let gallery = room(&h, "gallery", false);
    let other = room(&h, "independent gallery", false);
    let models = Models::install(&h, &gallery);
    models.bind_image_embedding(&h, "image-vectors");
    let mut grant = change(&state(h.get(POLICY)), true);
    grant["image_semantic"] = json!(true);
    let policy = state(h.post(POLICY, grant));

    h.send(&gallery, "catalog", "我的口头禅是到点收星", None);
    models.aligned();
    let original = h.send(&gallery, "board", "Posted schedule", Some(PNG));
    assert_eq!(original["decision"]["reply"], "NORTH-417");
    models.aligned();
    let recalled = h.send(&gallery, "old-recall", QUERY, None);
    assert_eq!(recalled["decision"]["reply"], "NORTH-417");
    assert!(
        models.last_chat()["history"]
            .to_string()
            .contains("NORTH-417")
    );
    h.send(&other, "copy", "Independent caption", Some(PNG));

    let event = format!("chat/{gallery}/board");
    let foreign = format!("chat/{other}/copy");
    let main = pictures(&h, &gallery, &format!("event={event}"));
    let independent = pictures(&h, &other, &format!("event={foreign}"));
    assert_eq!(main[0]["version"], 1);
    assert!(main[0]["source_revision"].as_i64().unwrap() > 0);
    assert_eq!(independent[0]["digest"], main[0]["digest"]);
    assert_eq!(independent[0]["picture"]["ocr"], "EAST-612");
    let media = format!(
        "/api/rooms/{gallery}/media/{}",
        main[0]["digest"].as_str().unwrap()
    );
    let original_bytes = h.get(&media).error_for_status().unwrap().bytes().unwrap();

    let research = format!("/api/rooms/{gallery}/research");
    let path = format!("{research}/pictures");
    let branch = start(&h, &research);
    let detail = format!("{path}?event={event}");
    assert_eq!(h.get(&detail).status(), 403);
    assert_eq!(
        view(
            &h,
            &format!("/api/rooms/{other}/research/pictures"),
            &branch
        )
        .status(),
        409
    );
    assert!(
        view(&h, &format!("{path}?event={foreign}"), &branch)
            .status()
            .is_client_error()
    );
    assert!(
        edit(&h, &path, &branch, &foreign, 1, CORRECTED_OCR)
            .status()
            .is_client_error()
    );
    assert_eq!(state(view(&h, &detail, &branch))["item"], main[0]);

    // Keep an independent daily login active while the researcher inspects
    // the original checkpoint. The research login cannot post to main.
    let daily = h.login(ADMIN);
    h.client
        .post(format!("{}/api/rooms/{gallery}/messages", h.url))
        .header("cookie", &daily)
        .header("x-aionema-request", "console")
        .json(&json!({"id":"later","text":"latearrival","attachment":RELATED_PNG}))
        .send()
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(
        pictures(&h, &gallery, "q=latearrival")
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        state(view(&h, &format!("{path}?q=latearrival"), &branch))["items"],
        json!([])
    );
    let before = models.counts();
    let embeddings = models.image_embeddings();
    assert_eq!(h.get(POLICY).status(), 409);
    let stats = state(
        h.client
            .get(format!("{}{POLICY}", h.url))
            .header("cookie", &daily)
            .send()
            .unwrap(),
    )["stats"]
        .clone();

    let edited = state(edit(&h, &path, &branch, &event, 1, CORRECTED_OCR));
    assert_eq!(
        edit(&h, &path, &branch, &event, 1, CORRECTED_OCR).status(),
        409
    );
    assert_eq!(edited["item"]["version"], 2);
    assert_eq!(
        edited["item"]["picture"],
        json!({
            "description":"A station departure board","ocr":CORRECTED_OCR,"category":"photo",
            "tags":["station"],"uncertain":["departure time"]
        })
    );
    assert_eq!(edited["edits"][0]["operator"], "deployer");
    assert_eq!(edited["edits"][0]["reason"], EDIT_REASON);
    assert_eq!(
        state(view(&h, &format!("{path}?q=south-208"), &branch))["items"],
        json!([edited["item"]])
    );
    assert_eq!(
        state(view(&h, &format!("{path}?q=north-417"), &branch))["items"],
        json!([])
    );
    assert_eq!(pictures(&h, &gallery, "q=south-208"), json!([]));
    assert_eq!(pictures(&h, &gallery, "q=north-417"), main);

    let simulated = state(h.post(
        &format!("{path}/context"),
        json!({"event":event,"expected_version":2,"text":"Read the board"}),
    ));
    assert_eq!(simulated["input"]["question"]["text"], "Read the board");
    assert_eq!(
        simulated["input"]["chat"]["pictures"],
        json!([edited["item"]])
    );
    assert!(!simulated["input"].to_string().contains("latearrival"));
    let ticket = preview(&h, &path, &event, 2);
    assert_eq!(ticket["before"], main[0]);
    assert_eq!(ticket["after"], edited["item"]);
    assert_eq!(pictures(&h, &gallery, "q=south-208"), json!([]));
    let applied = state(apply(&h, &path, &branch, &event, &ticket));
    assert_eq!(applied["life"], policy["life"]);
    assert_eq!(applied["item"], edited["item"]);
    assert_eq!(
        applied["item"]["source_revision"],
        main[0]["source_revision"]
    );
    assert_eq!(applied["item"]["caption"], main[0]["caption"]);
    assert_eq!(
        h.get(&media).error_for_status().unwrap().bytes().unwrap(),
        original_bytes
    );
    assert_eq!(view(&h, &detail, &branch).status(), 409);
    assert_eq!(models.counts(), before);
    assert_eq!(models.image_embeddings(), embeddings);

    let updated = state(h.get(POLICY));
    assert_eq!(
        updated["stats"]["indexed"].as_u64().unwrap() + 1,
        stats["indexed"].as_u64().unwrap()
    );
    assert_eq!(updated["stats"]["image_indexed"], stats["image_indexed"]);
    let similar = similar(&h, &gallery, &event);
    assert_eq!(similar[0]["event"], format!("chat/{gallery}/later"));
    assert_eq!(similar[0]["match_kind"], "visual_similarity");
    assert_eq!(similar[0]["similarity_milli"], 960);
    assert_eq!(pictures(&h, &gallery, "q=north-417"), json!([]));
    assert_eq!(
        pictures(&h, &gallery, "q=south-208"),
        json!([applied["item"]])
    );
    assert_eq!(pictures(&h, &other, ""), independent);
    let source = json!({"event":event,"from_subject":false,"media":{"digest":main[0]["digest"]}});
    let shown = state(description(&h, &gallery, &source));
    assert_eq!(shown["observation"]["version"], applied["item"]["version"]);
    assert_eq!(shown["observation"]["picture"]["ocr"], CORRECTED_OCR);
    assert_eq!(
        shown["observation"]["picture"]["description"],
        "A station departure board"
    );

    models.aligned();
    let stale = h.send(&gallery, "semantic-recall", QUERY, None);
    assert_eq!(stale["decision"]["reply"], "No visual evidence");
    assert!(
        !models.last_chat()["history"]
            .to_string()
            .contains("NORTH-417")
    );
    models.aligned();
    let current = h.send(&gallery, "keyword-recall", CORRECTED_OCR, None);
    assert_eq!(current["decision"]["reply"], CORRECTED_OCR);
    assert_eq!(models.last_chat()["pictures"], json!([applied["item"]]));

    let next = start(&h, &research);
    let reviewed = state(view(&h, &detail, &next));
    assert_eq!(reviewed["main"], applied["item"]);
    assert_eq!(reviewed["edits"], json!([]));
    let versions = reviewed["history"].as_array().unwrap();
    assert!(
        versions
            .iter()
            .any(|entry| entry["version"] == 1 && entry["picture"] == main[0]["picture"])
    );
    assert!(versions.iter().any(|entry| entry["version"] == 2
        && entry["picture"] == applied["item"]["picture"]
        && entry["reason"] == EDIT_REASON));

    assert_eq!(
        h.post(&format!("{research}/close"), json!({})).status(),
        204
    );
    h.send(&gallery, "same-file", "A later caption", Some(PNG));
    let copy = pictures(&h, &gallery, &format!("event=chat/{gallery}/same-file"));
    assert_eq!(copy[0]["version"], 1);
    assert_eq!(copy[0]["digest"], applied["item"]["digest"]);
    assert_eq!(copy[0]["picture"]["ocr"], "EAST-612");
    assert_eq!(
        pictures(&h, &gallery, "q=south-208"),
        json!([applied["item"]])
    );
}

#[test]
fn cancelled_closed_and_recalled_picture_repairs_cannot_be_applied() {
    let dir = tempfile::tempdir().unwrap();
    platforms::with_onebot(dir.path(), |h| {
        let group = state(h.post(
            "/api/rooms",
            json!({"platform":"onebot","account":"42","conversation":"77"}),
        ));
        let group = group["id"].as_str().unwrap();
        let planner = bindings::Endpoint::scripted(
            "planner",
            vec![],
            vec![
                json!({"choice":"silence","learn":[{"kind":"expression","label":"到点收星","detail":"到点收星","quote":"到点收星"}]}),
                json!({"choice":"silence"}),
            ],
        );
        let _models = Models::with_planner(h, group, Some(&planner));
        state(h.post(POLICY, change(&state(h.get(POLICY)), true)));
        state(platforms::signed_qq(
            h,
            platforms::qq(16, json!("[CQ:at,qq=42]我的口头禅是到点收星")),
        ));
        let incoming = state(platforms::signed_qq(
            h,
            platforms::qq(
                17,
                json!([
                    {"type":"at","data":{"qq":"42"}},
                    {"type":"text","data":{"text":"Read the posted schedule"}},
                    {"type":"image","data":{"file":"cached.image"}}
                ]),
            ),
        ));
        let event = incoming["event"].as_str().unwrap();
        let original = pictures(h, group, &format!("event={event}"));
        assert_eq!(original[0]["version"], 1);
        let media = format!(
            "/api/rooms/{group}/media/{}",
            original[0]["digest"].as_str().unwrap()
        );

        let research = format!("/api/rooms/{group}/research");
        let path = format!("{research}/pictures");
        let branch = start(h, &research);
        state(edit(h, &path, &branch, event, 1, CORRECTED_OCR));
        let cancelled = preview(h, &path, event, 2);
        assert_eq!(
            h.post(
                &format!("{research}/repair/cancel"),
                json!({"token":cancelled["token"]})
            )
            .status(),
            204
        );
        assert_eq!(apply(h, &path, &branch, event, &cancelled).status(), 409);

        let closed = preview(h, &path, event, 2);
        assert_eq!(
            h.post(&format!("{research}/close"), json!({})).status(),
            204
        );
        assert_eq!(apply(h, &path, &branch, event, &closed).status(), 409);
        assert_eq!(pictures(h, group, &format!("event={event}")), original);

        let reopened = start(h, &research);
        let unedited = state(view(h, &format!("{path}?event={event}"), &reopened));
        assert_eq!(unedited["item"], original[0]);
        assert_eq!(unedited["edits"], json!([]));
        state(edit(h, &path, &reopened, event, 1, CORRECTED_OCR));
        let approved = preview(h, &path, event, 2);
        assert_eq!(
            state(apply(h, &path, &reopened, event, &approved))["item"]["version"],
            2
        );

        let next = start(h, &research);
        state(edit(h, &path, &next, event, 2, "WEST-107"));
        let pending = preview(h, &path, event, 3);
        let recall = state(platforms::signed_qq(
            h,
            json!({
                "post_type":"notice","notice_type":"group_recall","self_id":42,
                "group_id":77,"user_id":9,"message_id":17,"time":102
            }),
        ));
        assert_eq!(recall["recalled"], true);
        assert_eq!(apply(h, &path, &next, event, &pending).status(), 409);
        assert!(
            view(h, &format!("{path}?event={event}"), &next)
                .status()
                .is_client_error()
        );
        assert_eq!(pictures(h, group, ""), json!([]));
        // A separate expression still belongs to this research session.
        // Leave it before querying the owner's global visual settings.
        assert_eq!(h.get(POLICY).status(), 409);
        assert_eq!(
            h.post(&format!("{research}/close"), json!({})).status(),
            204
        );
        assert_eq!(state(h.get(POLICY))["stats"]["indexed"], 0);
        assert_eq!(h.get(&media).status(), 404);
    });
}
