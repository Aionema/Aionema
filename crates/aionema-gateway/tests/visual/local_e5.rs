//! Optional real encoder, disposable Life, synthetic loopback planner and no network embeddings.
use super::*;

const TASKS: &str = "/api/model-tasks";
const LIBRARY: &str = "/api/model-library";
const ETHOS: &str = "/api/personality";
const DEVICE: &str = "/api/local-compute";

fn switch_device(h: &Host, enabled: bool) -> Value {
    let current = state(h.get(DEVICE));
    state(h.post(
        DEVICE,
        json!({
            "life":current["life"],"version":current["version"],"enabled":enabled,"backend":"auto"
        }),
    ))
}

fn personality(h: &Host, enabled: bool) -> Value {
    let current = state(h.get(ETHOS));
    state(h.post(
        ETHOS,
        json!({
            "life":current["life"],"enabled":enabled,"version":current["version"],
            "model_version":current["model_version"],"download":false
        }),
    ))
}

fn embedding(tasks: &Value) -> &Value {
    tasks["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["task"] == "text_embedding")
        .unwrap()
}

fn grant(status: &Value, change: Value) -> Value {
    json!({"life":status["life"],"token":status["status"]["token"],"confirm":true,"change":change})
}

#[test]
#[ignore = "requires local AIONEMA_ETHOS_BUNDLE and AIONEMA_ETHOS_E5"]
fn local_e5_probe_passage_query_visual_and_retirement_use_the_existing_encoder() {
    let core = std::env::var("AIONEMA_ETHOS_BUNDLE").unwrap();
    let frontend = std::env::var("AIONEMA_ETHOS_E5").unwrap();
    let sample = "A bronze arch";
    let passage = {
        let local =
            aionema_life::ethos::e5::Bundle::open(Path::new(&core), Path::new(&frontend)).unwrap();
        let passage = local.encoder.encode_passage(sample).unwrap().embedding;
        let query = local.encoder.encode(sample).unwrap().embedding;
        assert_eq!(passage.len(), 384);
        assert_ne!(query, passage);
        passage
    };
    let dir = tempfile::tempdir().unwrap();
    let mut h = Host::with_env(
        dir.path(),
        &[
            ("AIONEMA_ETHOS_BUNDLE", core),
            ("AIONEMA_ETHOS_E5", frontend),
        ],
    );
    h.client = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(120))
        .build()
        .unwrap();
    let group = room(&h, "gallery", false);
    let direct = room(&h, "gallery", true);
    let path = format!("/api/rooms/{group}/text-memory");
    let other = format!("/api/rooms/{direct}/text-memory");
    let models = Models::install(&h, &group);
    assert!(state(h.get(TASKS))["local_e5"].is_null());
    h.send(&group, "old", sample, None);
    models.register(&h, "Ethos · E5 Small", "vectors");
    let start = personality(&h, true);
    assert_eq!(start["enabled"], true);
    let tasks = state(h.get(TASKS));
    let local = &tasks["local_e5"];
    assert_eq!(local["provider"], "local_e5");
    assert_eq!(local["model"], "intfloat/multilingual-e5-small");
    assert_eq!(local["dimensions"], 384);
    assert_eq!(local["personality_version"], start["version"]);
    assert_eq!(local["assigned"], false);
    assert_eq!(state(h.get(LIBRARY))["local_e5"], *local);
    let name = local["name"].as_str().unwrap();
    assert_ne!(name, "Ethos · E5 Small");
    assert!(
        !state(h.get("/api/model-tasks/chat"))
            .to_string()
            .contains(name)
    );
    let profile = tasks["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == name)
        .unwrap();
    assert_eq!(profile["tasks"], json!(["text_embedding"]));
    assert_eq!(h.post("/api/model-tasks/probe",json!({
        "life":tasks["life"],"task":"vision","version":0,"name":name,"generation":profile["generation"]
    })).status(),400);

    let remote = state(h.get(&path));
    let enable = |data: &Value| grant(data, json!({"action":"enable","daily_limit":30}));
    let previously = state(h.post(&path, enable(&remote)));
    assert_eq!(previously["status"]["enabled"], true);
    Models::bind(&h, "text_embedding", name);
    let bound = state(h.get(TASKS));
    let binding = embedding(&bound);
    assert_eq!(binding["binding"]["probe"]["dimensions"], 384);
    assert_eq!(state(h.get(LIBRARY))["local_e5"]["assigned"], true);
    let initial = state(h.get(&path));
    assert_eq!(initial["status"]["enabled"], false);
    assert_eq!(initial["service"]["provider"], "local_e5");
    assert!(initial["service"]["origin"].is_null());
    assert_eq!(h.post(&path, enable(&previously)).status(), 409);
    let enabled = state(h.post(&path, enable(&initial)));
    let preview = state(h.post(
        &path,
        grant(&enabled, json!({"action":"preview","limit":10})),
    ));
    let history = &preview["status"]["preview"];
    let count = history["count"].as_u64().unwrap();
    assert!(count > 0);
    let running = state(h.post(
        &path,
        grant(
            &enabled,
            json!({
                "action":"start","limit":10,"receipt":history["receipt"]
            }),
        ),
    ));
    for _ in 0..count {
        state(h.post(
            &format!("{path}/step"),
            json!({
                "life":running["life"],"token":running["status"]["token"],"confirm":true
            }),
        ));
    }
    let published = state(h.get(&path));
    assert_eq!(published["status"]["indexed"], count);
    assert_eq!(published["status"]["used"], count);
    {
        let db = rusqlite::Connection::open_with_flags(
            dir.path().join("life.db"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        let mut rows = db
            .prepare("SELECT vector FROM lm_dense_rows WHERE phase='live'")
            .unwrap();
        assert!(
            rows.query_map([], |r| r.get::<_, Vec<u8>>(0))
                .unwrap()
                .any(|row| {
                    let bytes = row.unwrap();
                    bytes.len() == 384 * 4
                        && bytes
                            .chunks_exact(4)
                            .zip(&passage)
                            .all(|(chunk, expected)| {
                                (f32::from_le_bytes(chunk.try_into().unwrap()) - expected).abs()
                                    < 1e-5
                            })
                })
        );
    }
    // Device selection affects execution, not the verified encoder or grants.
    assert_eq!(switch_device(&h, true)["enabled"], true);
    assert_eq!(state(h.get(DEVICE))["last"], Value::Null);
    Models::bind(&h, "text_embedding", name);
    let device = state(h.get(DEVICE));
    assert_eq!(device["last"]["requested"], true);
    assert!(
        device["last"]["gpu_ops"].as_u64().unwrap() > 0 || device["last"]["fallback"].is_string()
    );
    eprintln!("E5 device report {:?}", device["last"]);
    assert_eq!(switch_device(&h, false)["enabled"], false);
    assert_eq!(state(h.get(DEVICE))["last"], Value::Null);
    assert_eq!(state(h.get(&path))["status"]["indexed"], count);
    assert_eq!(
        state(h.get(TASKS))["local_e5"]["generation"],
        local["generation"]
    );
    h.send(&direct, "private", "Independent source", None);
    assert_eq!(state(h.get(&other))["status"]["enabled"], false);
    assert_eq!(state(h.get(&path))["status"]["used"], count);
    h.send(&group, "question", "Where is that arch?", None);
    assert!(state(h.get(&path))["status"]["used"].as_u64().unwrap() > count);
    let visual = state(h.get(POLICY));
    assert_eq!(visual["local_embedding"], true);
    state(h.post(POLICY, change(&visual, true)));
    h.send(&group, "image", "The schedule", Some(PNG));
    let end = std::time::Instant::now() + Duration::from_secs(30);
    while state(h.get(POLICY))["stats"]["indexed"] != 1 {
        assert!(std::time::Instant::now() < end);
        thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(models.counts().2, 0);
    personality(&h, false);
    let off = state(h.get(TASKS));
    assert!(off["local_e5"].is_null());
    assert_eq!(embedding(&off)["binding"]["valid"], false);
    assert_eq!(state(h.get(POLICY))["enabled"], false);
    let status = state(h.get(&path));
    assert!(status["service"].is_null());
    assert_eq!(status["status"]["enabled"], false);
    assert_eq!(status["status"]["indexed"], 0);
    h.send(&group, "after", "No fallback", None);
    assert_eq!(models.counts().2, 0);
    personality(&h, true);
    let next = state(h.get(TASKS));
    assert_ne!(next["local_e5"]["generation"], local["generation"]);
    assert_eq!(
        h.post(
            "/api/model-tasks/bind",
            json!({
                "life":next["life"],"task":"text_embedding","version":embedding(&next)["version"],
                "probe_id":embedding(&off)["last"]["id"]
            })
        )
        .status(),
        409
    );
    assert_eq!(models.counts().2, 0);
}
