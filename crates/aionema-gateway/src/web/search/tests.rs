//! Temporary Lives and loopback-only peers. Unit tests cannot contact providers.
use super::*;
use std::cell::Cell;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::thread;
use std::time::{Duration, Instant};

const KEY: &str = "fixture-search-key";
const QUERY: &str = "public orbital data";

thread_local! {
    static PORT: Cell<Option<u16>> = const { Cell::new(None) };
}

pub(super) fn loopback(endpoint: reqwest::Url) -> reqwest::Url {
    let port = PORT.get().expect("search requires a loopback fixture");
    format!("http://127.0.0.1:{port}{}", endpoint.path())
        .parse()
        .unwrap()
}

fn binding(provider: Provider) -> Binding {
    Binding {
        key: KEY.into(),
        generation: Uuid::new_v4().to_string(),
        policy: Policy {
            provider,
            max_results: 2,
            max_rounds: 2,
            daily_limit: 2,
        },
    }
}

fn fixture() -> (tempfile::TempDir, App, LifeId) {
    let dir = tempfile::tempdir().unwrap();
    let mut settings = Settings::open(&Settings::path(dir.path())).unwrap();
    settings.bootstrap(None).unwrap();
    settings
        .with_plugin_host(|c| create_initial_life(dir.path(), "Iris", c))
        .unwrap();
    let app = App::new(dir.path().into(), None).unwrap();
    let life = app.ledger().unwrap().snapshot().unwrap().birth().life_id;
    (dir, app, life)
}

fn set(app: &App, life: LifeId, policy: Option<Binding>) {
    app.settings()
        .unwrap()
        .with_plugin_host(|c| {
            let mut task = Task::read(c, life, None)?;
            task.version += 1;
            task.binding = policy;
            task.persist(c, life)
        })
        .unwrap()
}

fn service(app: &App, scope: &Scope) -> Option<Arc<dyn SearchService>> {
    app.settings()
        .unwrap()
        .with_plugin_host(|c| resolve(app, c, &app.ledger()?.snapshot()?, scope))
        .unwrap()
}

fn used(app: &App, life: LifeId) -> u16 {
    app.settings()
        .unwrap()
        .with_plugin_host(|c| Ok(Task::read(c, life, None)?.used))
        .unwrap()
}

fn listen() -> TcpListener {
    let socket = TcpListener::bind("127.0.0.1:0").unwrap();
    socket.set_nonblocking(true).unwrap();
    PORT.set(Some(socket.local_addr().unwrap().port()));
    socket
}

fn exchange(listener: &TcpListener, status: &str, reply: Value) -> (String, Value) {
    let end = Instant::now() + Duration::from_secs(6);
    let mut connection = loop {
        match listener.accept() {
            Ok((socket, _)) => break socket,
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < end => {
                thread::sleep(Duration::from_millis(4))
            }
            Err(e) => panic!("missing loopback request: {e}"),
        }
    };
    connection.set_nonblocking(false).unwrap();
    connection
        .set_read_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    let mut reader = BufReader::new(&connection);
    let mut head = String::new();
    let mut size = 0;
    for line in reader.by_ref().lines() {
        let line = line.unwrap();
        if line.is_empty() {
            break;
        }
        if let Some((header, n)) = line.split_once(':') {
            if header.eq_ignore_ascii_case("content-length") {
                size = n.trim().parse().unwrap();
            }
        }
        head.push_str(&line);
        head.push('\n');
    }
    let mut bytes = vec![0; size];
    reader.read_exact(&mut bytes).unwrap();
    let data = serde_json::from_slice(&bytes).unwrap();
    let result = reply.to_string();
    write!(connection,"HTTP/1.1 {status}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{result}",result.len()).unwrap();
    (head, data)
}

fn results() -> Value {
    json!({"results":[{"title":"Orbit","url":"https://science.example/orbit","content":"Tavily excerpt","snippet":"Public excerpt","summary":"Short summary",
        "raw_content":"untrusted page","extra":"hidden"}]})
}

#[test]
fn official_requests_keep_authentication_out_of_the_bounded_payload() {
    for (provider, url, payload, excerpt) in [
        (
            Provider::Tavily,
            "https://api.tavily.com/search",
            json!({"query":QUERY,"max_results":2,"search_depth":"basic","include_answer":false,"include_raw_content":false,"include_images":false}),
            "Tavily excerpt",
        ),
        (
            Provider::Keenable,
            "https://api.keenable.ai/v1/search",
            json!({"query":QUERY,"max_results":2,"snippet_max_length":512,"exclude_domains":["example.invalid"]}),
            "Public excerpt",
        ),
        (
            Provider::DeepSeek,
            "https://api.deepseek.com/v1/tools/search",
            json!({"query":QUERY,"count":2,"need_content":false}),
            "Short summary",
        ),
    ] {
        assert_eq!(provider.url(), url);
        let listener = listen();
        thread::scope(|s| {
            let server = s.spawn(|| exchange(&listener, "200 OK", results()));
            let hits = transport::search(&binding(provider), QUERY).unwrap();
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].snippet, excerpt);
            let (head, body) = server.join().unwrap();
            assert!(head.starts_with(&format!(
                "POST {} ",
                reqwest::Url::parse(url).unwrap().path()
            )));
            let auth = if provider == Provider::Keenable {
                "x-api-key: fixture-search-key"
            } else {
                "authorization: bearer fixture-search-key"
            };
            assert!(head.to_ascii_lowercase().contains(auth));
            assert_eq!(head.matches(KEY).count(), 1);
            assert_eq!(body, payload);
        });
    }
}

#[test]
fn redirects_malformed_hits_and_reflected_credentials_are_rejected() {
    let b = binding(Provider::DeepSeek);
    let socket = listen();
    let redirect = format!(
        "307 Temporary Redirect\r\nLocation: http://{}/again",
        socket.local_addr().unwrap()
    );
    thread::scope(|s| {
        s.spawn(|| exchange(&socket, &redirect, json!({"error":KEY})));
        assert_eq!(transport::search(&b, QUERY).unwrap_err(), "provider");
    });
    for bad in [
        json!({"error":KEY}),
        json!({"results":[{"title":"localhost","url":"http://localhost"}]}),
        json!({"results":[{"title":"echo","url":"https://science.example","snippet":KEY}]}),
    ] {
        assert_eq!(transport::parse(&b, &bad).unwrap_err(), "response");
    }
    assert!(
        transport::parse(&b, &json!({"results":[]}))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn quota_is_atomic_and_revocation_and_rebinding_invalidate_pinned_searches() {
    let (_dir, app, life) = fixture();
    let scope = default_scope();
    assert!(service(&app, &scope).is_none());
    set(&app, life, Some(binding(Provider::Keenable)));
    let old = service(&app, &scope).unwrap();
    for input in [
        "https://example.com",
        "www.example.com",
        "someone@example.com",
        "alpha\nbeta",
    ] {
        assert!(old.search(input).is_err());
    }
    assert_eq!(used(&app, life), 0);
    let mut ledger = app.ledger().unwrap();
    for can_send in [false, true] {
        ledger
            .grant_chat_scope(
                Grant {
                    scope: scope.clone(),
                    can_send,
                },
                &WallClock,
            )
            .unwrap();
        assert_eq!(service(&app, &scope).is_some(), can_send);
        assert!(!old.current());
    }
    let active = service(&app, &scope).unwrap();
    let reservations = thread::scope(|s| {
        let workers: Vec<_> = (0..6)
            .map(|_| {
                s.spawn(|| {
                    app.settings()
                        .unwrap()
                        .with_plugin_host(|c| Task::read(c, life, Some(1))?.reserve(c, life))
                        .is_ok()
                })
            })
            .collect();
        workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .filter(|granted| *granted)
            .count()
    });
    assert_eq!(reservations, 2);
    assert!(active.current());
    assert!(active.search(QUERY).is_err());
    assert!(service(&app, &scope).is_none());
    set(&app, life, None);
    set(&app, life, Some(binding(Provider::Tavily)));
    assert!(!active.current());
    assert_eq!(used(&app, life), 2);
    app.settings()
        .unwrap()
        .with_plugin_host(|c| {
            let mut yesterday = Task::read(c, life, None)?;
            yesterday.day -= 1;
            yesterday.persist(c, life)
        })
        .unwrap();
    assert_eq!(used(&app, life), 0);
    assert_eq!(service(&app, &scope).unwrap().provider(), "tavily");
}

fn answer(choice: Value) -> Value {
    json!({"model":"fixture","choices":[{"finish_reason":"stop","message":{"role":"assistant","content":choice.to_string()}}],
        "usage":{"prompt_tokens":16,"completion_tokens":4,"total_tokens":20}})
}

const TURN: &str = "synthetic-turn";

fn operator() -> EditorIdentity {
    EditorIdentity {
        operator: "deployer".into(),
        login: "search-test".into(),
        expected_branch: None,
    }
}

fn round_limit(app: &App, limit: u8) {
    let mut db = app.ledger().unwrap();
    let mut row = db
        .snapshot()
        .unwrap()
        .learning_settings(&default_scope())
        .unwrap();
    row.settings.planning_round_limit = limit;
    db.set_learning_settings(
        &operator(),
        &default_scope(),
        row.version,
        row.settings,
        &WallClock,
    )
    .unwrap();
}

fn ready(
    app: &App,
    life: LifeId,
    scope: &Scope,
    socket: &TcpListener,
    writer: bool,
    rounds: u8,
) -> Ledger {
    let mut db = app.ledger().unwrap();
    db.grant_chat_scope(
        Grant {
            scope: scope.clone(),
            can_send: true,
        },
        &WallClock,
    )
    .unwrap();
    let mut settings = app.settings().unwrap();
    let mut register = |name: &str| {
        settings
            .save_profile(
                name,
                json!({
                    "provider":"openai_compatible", "model":name,
                    "base_url":format!("http://{}/v1",socket.local_addr().unwrap()),
                    "max_output_tokens":768
                }),
                Some(format!("{name}-model-key")),
            )
            .unwrap();
        settings
            .with_plugin_host(|c| Ok(Settings::registry(c)?[name].clone()))
            .unwrap()
    };
    let planner = register("planner");
    db.select_room_model(scope, 0, Some(planner), "deployer", &WallClock)
        .unwrap();
    if writer {
        let pin = register("writer");
        db.set_replyer(&operator(), life, 0, 1, Some(pin), &WallClock)
            .unwrap();
    }
    if rounds > 0 {
        let mut b = binding(Provider::DeepSeek);
        b.policy.max_rounds = rounds;
        b.policy.daily_limit = 8;
        set(app, life, Some(b));
    }
    db.receive_chat(
        ChatInput {
            interaction: None,
            platform_fingerprint: None,
            reply_to: None,
            platform_media: None,
            id: TURN.into(),
            scope: scope.clone(),
            speaker: "fixture-speaker".into(),
            display: "Lee".into(),
            text: "fixture question".into(),
            addressed: true,
            platform_time: None,
            attachment: None,
        },
        &WallClock,
    )
    .unwrap();
    db
}

fn view(body: &Value) -> Value {
    serde_json::from_str(body["messages"][1]["content"].as_str().unwrap()).unwrap()
}

fn run_turn(
    app: &App,
    db: &mut Ledger,
    scope: &Scope,
    socket: &TcpListener,
    replies: Vec<Value>,
) -> (Snapshot, Vec<Value>, Value) {
    let (state, calls) = thread::scope(|s| {
        let remote = s.spawn(|| {
            replies
                .into_iter()
                .map(|reply| {
                    let (head, body) = exchange(socket, "200 OK", reply);
                    if head.starts_with("POST /v1/chat/completions ") {
                        assert!(!head.contains(KEY) && !body.to_string().contains(KEY));
                    } else {
                        assert!(head.starts_with("POST /v1/tools/search "));
                        assert!(!head.contains("model-key"));
                    }
                    body
                })
                .collect::<Vec<_>>()
        });
        let state = plan_chat(app, db, scope, TURN).unwrap();
        (state, remote.join().unwrap())
    });
    assert_eq!(
        socket.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    let report = db
        .turn_trace(&operator(), scope, TURN, None, &WallClock)
        .unwrap()
        .unwrap();
    let usage = participation::usage_by_source(&state, WallClock.now())
        .0
        .overview()
        .unwrap();
    let n = calls.iter().filter(|v| v.get("messages").is_some()).count();
    assert_eq!(usage["planning"], n);
    assert_eq!(usage["known_tokens"], n * 20);
    assert_eq!(usage["unmetered"], 0);
    assert_eq!(
        report["steps"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|x| x["signal"] == "STOP")
            .count(),
        1,
        "{report}"
    );
    assert!(!report.to_string().contains(QUERY));
    (state, calls, report)
}

#[test]
fn group_and_direct_plans_can_refine_search_and_stop_after_the_writer() {
    for (audience, rounds, writer) in [
        (Audience::Group, 2, false),
        (Audience::Direct, 2, true),
        (Audience::Group, 5, true),
    ] {
        let (_dir, app, life) = fixture();
        let scope = Scope {
            audience,
            ..default_scope()
        };
        let socket = listen();
        let mut db = ready(&app, life, &scope, &socket, writer, rounds);
        let mut replies = vec![];
        for i in 1..=rounds {
            replies.push(answer(
                json!({"choice":"search","query":format!("{QUERY} {i}")}),
            ));
            replies.push(if i == 1 {
                json!({"results":[]})
            } else {
                results()
            });
        }
        replies.push(answer(
            json!({"choice":"reply","text":"Draft based on the retrieved results."}),
        ));
        if writer {
            replies.push(answer(json!({"choice":"reply","text":"Final answer."})));
        }
        let (state, calls, report) = run_turn(&app, &mut db, &scope, &socket, replies);
        assert_eq!(used(&app, life), u16::from(rounds));
        assert!(calls[0].to_string().contains("public search terms"));
        for i in 1..=usize::from(rounds) {
            let service = &calls[2 * i - 1];
            assert_eq!(
                service,
                &json!({"query":format!("{QUERY} {i}"),"count":2,"need_content":false})
            );
            let followup = &calls[2 * i];
            assert_eq!(followup["model"], "planner");
            let input = view(followup);
            let trail = &input["chat"]["tool_result"];
            assert_eq!(trail["operation"], "web.search");
            assert_eq!(trail["remaining"], usize::from(rounds) - i);
            assert_eq!(trail["rounds"].as_array().unwrap().len(), i);
            assert_eq!(trail["rounds"][0]["status"], "empty");
            assert!(trail.get("generation").is_none());
            let step = &report["steps"][i * 2 - 1];
            assert_eq!(step["role"], "search", "{report}");
            assert_eq!(step["result"]["round"], i, "{report}");
            assert_eq!(step["result"]["hits"], usize::from(i > 1));
            if i > 1 {
                assert_eq!(
                    trail["rounds"][i - 1]["results"][0]["snippet"],
                    "Short summary"
                );
            }
        }
        let text = if writer {
            let last = calls.last().unwrap();
            assert_eq!(last["model"], "writer");
            assert_eq!(
                view(last)["reply_draft"],
                "Draft based on the retrieved results."
            );
            assert_eq!(
                view(last)["chat"]["tool_result"]["rounds"]
                    .as_array()
                    .unwrap()
                    .len(),
                usize::from(rounds)
            );
            assert_eq!(
                report["steps"][2 * usize::from(rounds) + 1]["role"],
                "replyer"
            );
            "Final answer."
        } else {
            "Draft based on the retrieved results."
        };
        assert_eq!(state.queued_action(TURN).unwrap().text, text);
    }
}

#[test]
fn single_round_batch_runs_one_full_plan_for_the_addressed_message() {
    let (_dir, app, life) = fixture();
    round_limit(&app, 1);
    let scope = default_scope();
    let socket = listen();
    let mut db = ready(&app, life, &scope, &socket, false, 0);
    db.receive_chat(
        ChatInput {
            interaction: None,
            platform_fingerprint: None,
            reply_to: None,
            platform_media: None,
            id: "following".into(),
            scope: scope.clone(),
            speaker: "later-speaker".into(),
            display: "Pat".into(),
            text: "unreviewed followup".into(),
            addressed: false,
            platform_time: None,
            attachment: None,
        },
        &WallClock,
    )
    .unwrap();
    let batch = [TURN.to_owned(), "following".to_owned()];
    let (version, model) = chat_roles::resolve(&app, &mut db, &scope).unwrap();
    // A caller cannot turn an unsampled backlog into a one-round decision.
    let mut model = model.unwrap();
    assert!(
        db.review_group(&scope, &batch, version, true, &WallClock, &mut model)
            .is_err()
    );
    group_planning::review(&app, &mut db, &scope, &batch).unwrap();
    let selected = db.snapshot().unwrap();
    assert!(selected.needs_plan(TURN));
    assert!(!selected.needs_plan("following"));
    let (state, calls, _) = run_turn(
        &app,
        &mut db,
        &scope,
        &socket,
        vec![answer(json!({"choice":"reply","text":"One decision."}))],
    );
    assert_eq!(calls.len(), 1);
    assert!(!view(&calls[0]).to_string().contains("unreviewed followup"));
    assert_eq!(state.queued_action(TURN).unwrap().text, "One decision.");
}

#[test]
fn a_planner_at_its_ceiling_cannot_charge_a_search_or_another_generation() {
    for (audience, limit) in [(Audience::Group, 1u8), (Audience::Direct, 3)] {
        let (_dir, app, life) = fixture();
        round_limit(&app, limit);
        let scope = Scope {
            audience,
            ..default_scope()
        };
        let socket = listen();
        let mut db = ready(&app, life, &scope, &socket, true, 5);
        let mut replies = Vec::new();
        for i in 1..=limit {
            replies.push(answer(
                json!({"choice":"search","query":format!("{QUERY} {i}")}),
            ));
            if i < limit {
                replies.push(results());
            }
        }
        let (state, calls, report) = run_turn(&app, &mut db, &scope, &socket, replies);
        assert_eq!(calls.len(), usize::from(limit) * 2 - 1);
        for i in 1..limit {
            assert_eq!(
                view(&calls[usize::from(i) * 2])["chat"]["tool_result"]["remaining"],
                limit - i - 1
            );
        }
        assert_eq!(used(&app, life), u16::from(limit - 1));
        assert!(!state.needs_plan(TURN) && !state.queued_reply(TURN));
        let steps = report["steps"].as_array().unwrap();
        assert_eq!(
            steps.iter().filter(|s| s["role"] == "search").count(),
            usize::from(limit - 1)
        );
        let stop = steps.last().unwrap();
        assert_eq!(stop["reason"], "planning_round_limit", "{report}");
        assert_eq!(stop["planning_rounds"], limit);
        assert_eq!(stop["planning_round_limit"], limit);
        assert_eq!(stop["signal"], "STOP");
        round_limit(&app, 8);
        let restored = db
            .turn_trace(&operator(), &scope, TURN, None, &WallClock)
            .unwrap()
            .unwrap();
        assert_eq!(restored["steps"], report["steps"]);
    }
}

#[test]
fn required_address_retries_respect_explicit_stop_and_the_last_round_can_still_write() {
    use aionema_runtime::store::participation::GroupMode;
    for (limit, first, next, reason) in [
        (1, "silence", None, "planning_round_limit"),
        (2, "STOP", None, "silence"),
        (2, "silence", Some("stop"), "silence"),
        (2, "silence", Some("silence"), "planning_round_limit"),
        (2, "search", Some("STOP"), "silence"),
        (2, "search", Some("silence"), "planning_round_limit"),
        (2, "silence", Some("reply"), "reply"),
        (2, "search", Some("reply"), "reply"),
        (1, "reply", None, "reply"),
    ] {
        let (_dir, app, life) = fixture();
        round_limit(&app, limit);
        let scope = default_scope();
        let socket = listen();
        let mut row = app
            .ledger()
            .unwrap()
            .snapshot()
            .unwrap()
            .participation()
            .unwrap();
        row.policy.group_mode = GroupMode::Required;
        app.ledger()
            .unwrap()
            .set_participation(&operator(), life, row.version, row.policy, &WallClock)
            .unwrap();
        let mut db = ready(&app, life, &scope, &socket, true, 5);
        let mut replies = vec![];
        for choice in [Some(first), next].into_iter().flatten() {
            match choice {
                "search" => {
                    replies.push(answer(json!({"choice":"search","query":QUERY})));
                    replies.push(results());
                }
                "reply" => {
                    replies.push(answer(json!({"choice":"reply","text":"Planner draft"})));
                    replies.push(answer(json!({"choice":"reply","text":"Writer final"})));
                }
                _ => replies.push(answer(json!({"choice":choice}))),
            }
        }
        let (state, calls, report) = run_turn(&app, &mut db, &scope, &socket, replies);
        let stop = report["steps"].as_array().unwrap().last().unwrap();
        assert!(
            stop["reason"] == reason || stop["status"] == reason,
            "{report}"
        );
        assert_eq!(
            calls.iter().filter(|c| c["model"] == "planner").count(),
            1 + usize::from(next.is_some())
        );
        assert_eq!(used(&app, life), u16::from(first == "search"));
        assert_eq!(
            state.queued_action(TURN).map(|a| a.text.as_str()),
            (reason == "reply").then_some("Writer final")
        );
    }
}

#[test]
fn unavailable_search_can_end_quietly_and_invalid_continuations_never_trigger_another_network_call()
{
    let ask = answer(json!({"choice":"search","query":QUERY}));
    for (rounds, followup, reason) in [
        (0, None, "unavailable"),
        (
            1,
            Some(json!({"choice":"search","query":"different"})),
            "budget",
        ),
        (
            2,
            Some(json!({"choice":"search","query":"  PUBLIC   orbital DATA "})),
            "repeated",
        ),
        (
            2,
            Some(json!({"choice":"memory","operation":"memory.search","arguments":{}})),
            "repeated",
        ),
        (2, Some(json!({"choice":"STOP"})), "silence"),
    ] {
        let (_dir, app, life) = fixture();
        let scope = default_scope();
        let socket = listen();
        let mut db = ready(&app, life, &scope, &socket, true, rounds);
        let mut replies = vec![ask.clone()];
        if let Some(action) = followup {
            replies.push(json!({"error":"incomplete response"}));
            replies.push(answer(action));
        }
        let (state, calls, report) = run_turn(&app, &mut db, &scope, &socket, replies);
        assert_eq!(used(&app, life), u16::from(rounds > 0));
        assert!(state.queued_action(TURN).is_none());
        if rounds > 0 {
            let trail = &view(&calls[2])["chat"]["tool_result"];
            assert_eq!(trail["rounds"][0]["status"], "unavailable");
            assert!(trail["rounds"][0]["results"].as_array().unwrap().is_empty());
        }
        let last = report["steps"].as_array().unwrap().last().unwrap();
        assert!(
            last["reason"] == reason || last["status"] == reason,
            "{report}"
        );
    }
}

#[test]
fn changing_the_source_while_search_runs_discards_results_before_replanning() {
    let (_dir, app, life) = fixture();
    let scope = default_scope();
    let socket = listen();
    let mut db = ready(&app, life, &scope, &socket, false, 2);
    let other = app.clone();
    thread::scope(|threads| {
        let during = threads.spawn(|| {
            exchange(
                &socket,
                "200 OK",
                answer(json!({"choice":"search","query":QUERY})),
            );
            let end = Instant::now() + Duration::from_secs(6);
            while used(&other, life) == 0 {
                assert!(Instant::now() < end);
                thread::sleep(Duration::from_millis(3));
            }
            other
                .ledger()
                .unwrap()
                .grant_chat_scope(
                    Grant {
                        scope: scope.clone(),
                        can_send: false,
                    },
                    &WallClock,
                )
                .unwrap();
            exchange(&socket, "200 OK", results());
        });
        let state = plan_chat(&app, &mut db, &scope, TURN).unwrap();
        during.join().unwrap();
        assert!(state.queued_action(TURN).is_none());
        assert_eq!(used(&app, life), 1);
        assert_eq!(
            state
                .trace()
                .iter()
                .filter(|r| r.event == TURN && r.stage == aionema_runtime::Stage::ModelRequested)
                .count(),
            1
        );
    });
}
