use super::*;
use std::time::Instant;

fn request(policy: &Value, room: &str, limit: u32) -> Value {
    json!({"action":"preview","life":policy["life"],"version":policy["version"],
           "token":policy["token"],"room":room,"limit":limit})
}

fn preview(h: &Host, input: &Value) -> Value {
    let response = state(h.post(REBUILD, input.clone()));
    assert_eq!(response["life"], input["life"]);
    response["preview"].clone()
}

fn start(input: &Value, plan: &Value) -> Value {
    let mut command = input.clone();
    command["action"] = json!("start");
    command["receipt"] = plan["receipt"].clone();
    command["confirm"] = json!(true);
    command
}

fn control(life: &Value, job: &Value, action: &str) -> Value {
    json!({"life":life,"action":action,"id":job["id"],"version":job["version"],"confirm":true})
}

fn wait_for(h: &Host, status: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let job = state(h.get(REBUILD))["job"].clone();
        if job["status"] == status {
            return job;
        }
        assert_eq!(job["status"], "running", "{job}");
        assert!(Instant::now() < deadline, "waiting for {status}: {job}");
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn rebuild_previews_one_room_and_restores_historical_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let gallery = room(&h, "gallery", false);
    let other = room(&h, "other gallery", false);
    let direct = room(&h, "private gallery", true);
    let models = Models::install(&h, &gallery);
    models.bind_image_embedding(&h, "image-vectors");
    h.send(&gallery, "older", "Older caption", Some(UNRELATED_PNG));
    h.send(&gallery, "board", "Historical schedule", Some(PNG));
    models.next_choice(json!({"choice":"silence","meaning":{"privacy":"hold"}}));
    h.send(
        &gallery,
        "held",
        "Confidential worksheet",
        Some(RELATED_PNG),
    );
    h.send(&other, "elsewhere", "Different gallery", Some(RELATED_PNG));
    h.send(&direct, "private", "Private caption", Some(UNRELATED_PNG));

    let mut grant = change(&state(h.get(POLICY)), true);
    grant["image_semantic"] = json!(true);
    grant["vision_output_tokens"] = json!(747);
    let policy = state(h.post(POLICY, grant));
    let input = request(&policy, &gallery, 1);
    assert_eq!(
        state(h.get(REBUILD)),
        json!({"life":policy["life"],"job":null,"stats":policy["stats"]})
    );
    assert_eq!(pictures(&h, &gallery, ""), json!([]));
    let before = models.counts();
    assert_eq!((before.1, before.2), (0, 0));
    assert!(
        h.post(REBUILD, request(&policy, &direct, 1))
            .status()
            .is_client_error()
    );
    let mut wrong_token = input.clone();
    wrong_token["token"] = json!("wrong");
    assert_eq!(h.post(REBUILD, wrong_token).status(), 409);

    let plan = preview(&h, &input);
    let expected = json!({
        "room":gallery,"limit":1,"eligible":2,"selected":1,
        "describe":1,"text":1,"image":1,"calls":3,"remaining":100,
        "vision":"vision","embedding":"vectors","image_embedding":"image-vectors",
        "models":{"vision":"vision","embedding":"vectors","image_embedding":"image-vectors"}
    });
    for (field, value) in expected.as_object().unwrap() {
        assert_eq!(&plan[field], value, "{field}");
    }
    assert!(!plan["receipt"].as_str().unwrap().is_empty());
    let command = start(&input, &plan);
    let mut wrong_receipt = command.clone();
    wrong_receipt["receipt"] = json!("wrong");
    assert_eq!(h.post(REBUILD, wrong_receipt).status(), 409);
    let mut unconfirmed = command.clone();
    unconfirmed["confirm"] = json!(false);
    assert_eq!(h.post(REBUILD, unconfirmed).status(), 403);
    assert_eq!(models.counts(), before);
    assert!(models.image_embeddings().is_empty());
    assert_eq!(state(h.get(POLICY))["stats"]["today"], 0);

    models.aligned();
    state(h.post(REBUILD, command.clone()));
    let job = wait_for(&h, "completed");
    assert_eq!(job["total"], 1);
    assert_eq!(job["done"], 1);
    assert_eq!(job["failed"], 0);
    assert_eq!(job["used"], 3);
    assert_eq!(models.counts(), (before.0, 1, 1));
    assert_eq!(models.calls.lock().unwrap().images, [PNG]);
    assert_eq!(
        models
            .calls
            .lock()
            .unwrap()
            .vision_prompts
            .last()
            .unwrap()
            .2,
        747
    );
    assert_eq!(
        models.image_embeddings(),
        [("image-vectors".to_owned(), PNG.to_owned())]
    );
    let stats = state(h.get(POLICY))["stats"].clone();
    assert_eq!(state(h.get(REBUILD))["stats"], stats);
    assert_eq!(stats["today"], 3);
    assert_eq!(stats["indexed"], 1);
    assert_eq!(stats["image_indexed"], 1);
    let settled = preview(&h, &request(&state(h.get(POLICY)), &gallery, 1));
    assert_eq!(settled["eligible"], 2);
    assert_eq!(settled["selected"], 0);
    assert_eq!(settled["calls"], 0);
    assert!(h.post(REBUILD, command).status().is_client_error());
    assert_eq!(state(h.get(POLICY))["stats"], stats);
    assert_eq!(models.counts(), (before.0, 1, 1));

    let original = format!("chat/{gallery}/board");
    let rows = pictures(&h, &gallery, "q=north");
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["event"], original);
    assert_eq!(rows[0]["caption"], "Historical schedule");
    assert_eq!(pictures(&h, &gallery, ""), rows);
    assert_eq!(pictures(&h, &other, ""), json!([]));

    for i in 0..13 {
        h.send(&gallery, &format!("filler{i}"), &format!("Zzz{i}"), None);
    }
    models.aligned();
    let recalled = h.send(&gallery, "recall", QUERY, None);
    assert_eq!(recalled["decision"]["reply"], "NORTH-417");
    let chat = models.last_chat();
    assert_eq!(chat["pictures"], rows);
    assert!(
        chat["history"]
            .as_array()
            .unwrap()
            .iter()
            .all(|line| line["event"] != original)
    );
    let response = state(h.get(&format!(
        "/api/rooms/{gallery}/reply-sources?event=chat/{gallery}/recall"
    )));
    assert!(
        response["sources"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["event"] == original && row["text"] == "Historical schedule")
    );
}

#[test]
fn rebuild_budget_pause_survives_restart_and_shares_the_daily_limit() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let gallery = room(&h, "gallery", false);
    let models = Models::install(&h, &gallery);
    h.send(&gallery, "one", "First historical picture", Some(PNG));
    h.send(
        &gallery,
        "two",
        "Second historical picture",
        Some(RELATED_PNG),
    );
    let mut grant = change(&state(h.get(POLICY)), true);
    grant["semantic"] = json!(false);
    grant["daily_limit"] = json!(1);
    let policy = state(h.post(POLICY, grant));
    let input = request(&policy, &gallery, 2);
    let plan = preview(&h, &input);
    assert_eq!(plan["calls"], 2);
    assert_eq!(plan["remaining"], 1);
    state(h.post(REBUILD, start(&input, &plan)));
    let budget = wait_for(&h, "budget");
    assert_eq!(budget["used"], 1);
    assert_eq!(models.counts().1, 1);
    assert_eq!(state(h.get(POLICY))["stats"]["today"], 1);
    assert_eq!(pictures(&h, &gallery, ""), json!([]));

    drop(h);
    let h = Host::start(dir.path());
    let restored = state(h.get(REBUILD))["job"].clone();
    assert_eq!(restored["id"], budget["id"]);
    assert_eq!(restored["status"], "budget");
    let mut raise = change(&state(h.get(POLICY)), true);
    raise["semantic"] = json!(false);
    raise["daily_limit"] = json!(2);
    let policy = state(h.post(POLICY, raise));
    assert_eq!(policy["stats"]["today"], 1);
    state(h.post(REBUILD, control(&policy["life"], &restored, "resume")));
    let finished = wait_for(&h, "completed");
    assert_eq!(finished["done"], 2);
    assert_eq!(finished["used"], 2);
    assert_eq!(models.counts().1, 2);
    assert_eq!(state(h.get(POLICY))["stats"]["today"], 2);
    assert_eq!(pictures(&h, &gallery, "").as_array().unwrap().len(), 2);
}

#[test]
fn cancelling_rebuild_discards_an_in_flight_description() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let gallery = room(&h, "gallery", false);
    let models = Models::install(&h, &gallery);
    h.send(&gallery, "board", "Historical schedule", Some(PNG));
    let policy = state(h.post(POLICY, change(&state(h.get(POLICY)), true)));
    let input = request(&policy, &gallery, 1);
    let plan = preview(&h, &input);
    let command = start(&input, &plan);
    let (started, arrived) = mpsc::channel();
    let (resume, wait) = mpsc::channel();
    models.calls.lock().unwrap().pause = Some((started, wait));
    state(h.post(REBUILD, command.clone()));
    arrived.recv_timeout(Duration::from_secs(3)).unwrap();
    let running = wait_for(&h, "running");
    let cancelled = state(h.post(REBUILD, control(&policy["life"], &running, "cancel")));
    assert_eq!(cancelled["job"]["status"], "cancelled");
    resume.send(()).unwrap();
    // Let the loopback response reach the background worker after cancellation.
    assert_eq!(models.counts(), (1, 1, 0));
    thread::sleep(Duration::from_millis(250));
    assert_eq!(models.counts(), (1, 1, 0));
    assert_eq!(wait_for(&h, "cancelled")["used"], 1);
    assert_eq!(pictures(&h, &gallery, ""), json!([]));
    assert_eq!(state(h.get(POLICY))["stats"]["today"], 1);
    assert_eq!(preview(&h, &input)["selected"], 1);
    assert!(h.post(REBUILD, command).status().is_client_error());
    assert_eq!(wait_for(&h, "cancelled")["id"], running["id"]);
    assert_eq!(models.counts(), (1, 1, 0));
}
