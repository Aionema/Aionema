//! End-to-end evidence for group admission and an explicitly requested reply.
//! Every model disposition comes from a script in call order.
use super::*;
mod across;

fn get(r: Response) -> Value {
    let code = r.status();
    let value = r.json::<Value>().unwrap();
    assert!(code.is_success(), "{code} {value}");
    value
}
fn add(h: &Host, name: &str, direct: bool) -> String {
    get(h.post(
        "/api/rooms",
        json!({"platform":"bridge","account":"sky","conversation":name,"direct":direct}),
    ))["id"]
        .as_str()
        .unwrap()
        .into()
}
pub(super) fn sample(h: &Host, min: u8, max: u8, low: u8, high: u8, wait: u16) {
    let endpoint = "/api/learning-settings";
    let mut row = get(h.get(endpoint));
    row["settings"]["group_planning"] = json!({"min_messages":min,"max_messages":max,"min_probability":low,"max_probability":high,
        "wait_ms":wait,"recent_messages":3,"preview_chars":384});
    get(h.post(
        endpoint,
        json!({"version":row["version"],"settings":row["settings"]}),
    ));
}
fn mode(h: &Host, room: &str, s: &str) {
    let path = format!("/api/rooms/{room}/participation");
    let mut v = get(h.get(&path));
    v["policy"]["group_mode"] = json!(s);
    get(h.post(
        &path,
        json!({"action":"configure","life":v["life"],"version":v["version"],"policy":v["policy"]}),
    ));
}
fn event(h: &Host, room: &str, id: &str, text: &str, addressed: bool) -> Value {
    h.bridge("/gateway/messages",json!({"id":id,"text":text,"room":room,"addressed":addressed,"speaker":"001","display":"Pat"}))
}
fn record(h: &Host, room: &str, id: &Value) -> Value {
    get(h.get(&format!("/api/rooms/{room}/participation")))["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| &r["event"] == id)
        .unwrap()
        .clone()
}
fn bind(h: &Host, room: &str, steps: Vec<Value>) -> bindings::Endpoint {
    let model = bindings::Endpoint::scripted("attention", vec![], steps);
    model.install(h, "attention");
    bindings::activate_initial(h, room, "attention");
    model
}
fn mention(h: &Host) {
    let mut p = get(h.get("/api/persona"));
    p["profile"]["aliases"] = json!(["小星", "Nova"]);
    get(h.post(
        "/api/persona",
        json!({"life":p["life"],"version":p["version"],"profile":p["profile"]}),
    ));
}

#[test]
fn sampled_group_greeting_distinguishes_invalid_writer_silence_and_an_uncited_reply() {
    let dir = tempfile::tempdir().unwrap();
    let sends = platforms::with_onebot(dir.path(), |h| {
        let room = get(h.post(
            "/api/rooms",
            json!({"platform":"onebot","account":"42","conversation":"77"}),
        ));
        let group = room["id"].as_str().unwrap();
        h.fixed_group_planning(1);
        let planner = bind(h, group, vec![json!({"choice":"reply","text":"draft"}); 5]);
        let writer = bindings::Endpoint::scripted(
            "scribe",
            vec![],
            vec![
                json!({"choice":"reply","text":"Ready"}),
                json!({"choice":"reply","text":"unsafe","tool":1,"memory_citations":[]}),
                json!({"choice":"silence","text":null,"memory_citations":[]}),
                json!({"choice":"reply","text":"你好！","memory_citations":[]}),
                json!("malformed response"),
                json!({"choice":"reply","text":"x".repeat(16385)}),
            ],
        );
        writer.install_protocol(h, "scribe", "openai");
        chat_roles::set(h, "replyer", "scribe");
        let greet = |id| {
            let msg = platforms::qq(
                id,
                json!([{"type":"at","data":{"qq":"42"}},{"type":"text","data":{"text":"你好"}}]),
            );
            let result = get(platforms::signed_qq(h, msg));
            let event = result["event"].as_str().unwrap();
            get(h.get(&format!("/api/rooms/{group}/turn-trace?event={event}")))
        };
        let report = greet(1);
        assert_eq!(report["steps"][1]["role"], "replyer");
        assert_eq!(report["steps"][1]["status"], "discarded");
        assert_eq!(report["steps"][1]["reason"], "reply_fields");
        assert_eq!(report["steps"][1]["usage"]["total"], 16);
        assert_eq!(report["steps"][2]["status"], "stopped");
        assert!(!report.to_string().contains("unsafe"));

        let quiet = greet(2);
        assert_eq!(quiet["steps"][1]["status"], "completed");
        assert_eq!(quiet["steps"][2]["status"], "silence");
        let sent = greet(3);
        assert_eq!(sent["steps"][2]["status"], "reply");
        let format = &writer.request(3)["text"]["format"];
        assert_eq!(format["strict"], true);
        assert_eq!(format["schema"]["additionalProperties"], false);
        assert_eq!(writer.request(0)["text"]["format"], *format);
        assert_eq!(greet(4)["steps"][1]["reason"], "reply_json");
        assert_eq!(greet(5)["steps"][1]["reason"], "reply_length");
        assert_eq!((planner.count(), writer.count()), (5, 6));
    });
    assert_eq!(sends, 1);
}

#[test]
fn no_tokens_for_unselected_text_but_real_mentions_and_direct_chats_keep_their_turn() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let group = add(&h, "music", false);
    let private = add(&h, "private", true);
    let planner = bind(
        &h,
        &group,
        vec![
            json!({"choice":"silence"}),
            json!({"choice":"reply","text":"Here."}),
        ],
    );
    sample(&h, 1, 1, 0, 0, 0);
    let text = "后来呢？";
    let ignored = event(&h, &group, "ignored", text, false);
    assert!(ignored["action"].is_null());
    assert_eq!(planner.count(), 0);
    let r = record(&h, &group, &ignored["event"]);
    assert_eq!(r["sampling"]["probability"], 0);
    assert_eq!(r["sampling"]["selected"], false);
    let trace = get(h.get(&format!(
        "/api/rooms/{group}/turn-trace?event=chat/{group}/ignored"
    )));
    assert_eq!(trace["steps"][0]["sampling"], r["sampling"]);
    assert_eq!(trace["steps"][0]["status"], "gated");
    assert_eq!(trace["steps"].as_array().unwrap().len(), 1);
    assert!(h.catalog(&group).is_empty());
    assert!(
        get(h.get(&format!("/api/rooms/{group}/messages")))["messages"]
            .to_string()
            .contains(text)
    );
    let heard = event(&h, &group, "heard", text, true);
    assert_eq!(planner.count(), 1);
    assert!(heard["action"].is_null());
    assert_eq!(
        record(&h, &group, &heard["event"])["sampling"]["priority"],
        true
    );
    let dm = event(&h, &private, "dm", text, false);
    assert_eq!(dm["action"]["text"], "Here.");
    assert_eq!(planner.count(), 2);
    assert!(event(&h, &group, "ignored", text, false)["action"].is_null());
    assert_eq!(planner.count(), 2);
}

#[test]
fn explicit_name_call_and_a_quotation_of_the_same_text_have_opposite_outcomes() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let group = add(&h, "music", false);
    mention(&h);
    let planner = bind(
        &h,
        &group,
        vec![
            json!({"choice":"reply","text":"Not a call"}),
            json!({"choice":"silence","mention":"Nova"}),
            json!({"choice":"reply","text":"Here."}),
            json!({"choice":"reply","text":"platform"}),
            json!({"choice":"reply","text":"hallucinated","mention":"absent"}),
        ],
    );
    sample(&h, 1, 1, 0, 0, 0);
    mode(&h, &group, "required_only");
    let a = event(&h, &group, "reference", "Nova", false);
    assert!(a["action"].is_null());
    assert_eq!(planner.count(), 1);
    let b = event(&h, &group, "address", "Nova", false);
    assert_eq!(b["action"]["text"], "Here.");
    assert_eq!(planner.count(), 3);
    assert_eq!(
        input_at(&planner, 1)["chat"]["aliases"],
        json!(["小星", "Nova"])
    );
    assert_eq!(input_at(&planner, 1)["chat"]["group_mode"], "required_only");
    assert_eq!(record(&h, &group, &b["event"])["mention_kind"], "name");
    assert_eq!(
        event(&h, &group, "tag", "…", true)["action"]["text"],
        "platform"
    );
    assert!(event(&h, &group, "invented", "Nova", false)["action"].is_null());
    assert_eq!(planner.count(), 5);
}

#[test]
fn a_planner_suggestion_affects_only_the_next_batch_and_obeys_the_owner_bounds() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let room = add(&h, "one", false);
    let p = bind(
        &h,
        &room,
        vec![
            json!({"choice":"silence","meaning":{"next_attention":0}}),
            json!({"choice":"silence","meaning":{"next_attention":0}}),
            json!({"choice":"silence"}),
        ],
    );
    sample(&h, 1, 1, 0, 100, 0);
    event(&h, &room, "a", "Read me", true);
    let b = event(&h, &room, "b", "Read me", false);
    let decision = record(&h, &room, &b["event"]);
    assert_eq!(decision["sampling"]["suggested"], true);
    assert_eq!(decision["sampling"]["probability"], 0);
    assert_eq!(p.count(), 1);
    event(&h, &room, "c", "Read me", true);
    sample(&h, 1, 1, 100, 100, 0);
    let d = event(&h, &room, "d", "Read me", false);
    assert_eq!(p.count(), 3);
    assert_eq!(
        record(&h, &room, &d["event"])["sampling"]["probability"],
        100
    );
}

#[test]
fn at_most_one_retry_for_a_required_mention_and_never_a_canned_reply() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let group = add(&h, "music", false);
    let planner = bind(
        &h,
        &group,
        vec![json!({"choice":"silence"}), json!({"choice":"silence"})],
    );
    sample(&h, 1, 1, 0, 0, 0);
    mode(&h, &group, "required");
    let ignored = event(&h, &group, "direct", "…", true);
    assert!(ignored["action"].is_null());
    assert_eq!(planner.count(), 2);
    let log = get(h.get(&format!("/api/rooms/{group}/participation")));
    assert_eq!(log["today"]["planning"], 2);
    assert_eq!(log["today"]["known_tokens"], 32);
    assert_eq!(log["records"][0]["sampling"]["priority"], true);
    assert!(event(&h, &group, "direct", "…", true)["action"].is_null());
    assert_eq!(planner.count(), 2);
}

#[test]
fn a_partial_batch_starts_one_full_plan_when_its_deadline_passes() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let room = add(&h, "solo", false);
    let planner = bind(&h, &room, vec![json!({"choice":"silence"})]);
    sample(&h, 5, 5, 100, 100, 80);
    let start = std::time::Instant::now();
    let response = event(&h, &room, "solo", "One", false);
    assert!(start.elapsed() >= Duration::from_millis(80));
    assert_eq!(planner.count(), 1);
    assert_eq!(input_at(&planner, 0)["question"]["id"], response["event"]);
    let log = record(&h, &room, &response["event"]);
    assert_eq!(log["sampling"]["size"], 1);
    assert_eq!(log["sampling"]["probability"], 100);
    assert!(log["review"].is_null());
}

#[test]
fn a_room_can_fix_or_inherit_each_group_planning_limit() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let first = add(&h, "focused", false);
    let other = add(&h, "others", false);
    let direct = add(&h, "private", true);
    let planner = bind(
        &h,
        &first,
        vec![json!({"choice":"silence"}), json!({"choice":"silence"})],
    );
    sample(&h, 1, 1, 100, 100, 0);
    let save = |room: &str, values: Value| {
        let path = format!("/api/rooms/{room}/options");
        let row = get(h.get(&path));
        h.post(
            &path,
            json!({"life":row["life"],"version":row["version"],
            "source_version":row["source_version"],"options":{"group_planning":values}}),
        )
    };
    let params = json!({"max_probability":0,"min_messages":2,"max_messages":4,
        "wait_ms":0,"recent_messages":0,"preview_chars":64});
    assert!(!save(&direct, params.clone()).status().is_success());
    for wrong in [
        json!({"min_probability":100,"max_probability":20}),
        json!({"wait_ms":5001}),
        json!({"min_messages":0}),
        json!({"preview_chars":31}),
    ] {
        assert!(!save(&first, wrong).status().is_success());
    }
    let edited = get(save(&first, params));
    assert_eq!(edited["effective"]["group_planning"]["min_probability"], 0);
    assert_eq!(edited["defaults"]["group_planning"]["min_probability"], 100);
    let ignored = event(&h, &first, "a", "Same text", false);
    assert_eq!(
        record(&h, &first, &ignored["event"])["sampling"]["probability"],
        0
    );
    assert_eq!(planner.count(), 0);
    event(&h, &other, "b", "Same text", false);
    assert_eq!(planner.count(), 1);
    sample(&h, 2, 2, 100, 100, 0);
    let now = get(h.get(&format!("/api/rooms/{first}/options")));
    assert_eq!(now["effective"]["group_planning"]["min_probability"], 0);
    assert_eq!(now["defaults"]["group_planning"]["max_messages"], 2);
    assert_eq!(now["effective"]["group_planning"]["max_messages"], 4);
    let cleared = get(save(&first, json!({})));
    assert_eq!(cleared["effective"], cleared["defaults"]);
    event(&h, &first, "c", "Same text", false);
    assert_eq!(planner.count(), 2);
}
