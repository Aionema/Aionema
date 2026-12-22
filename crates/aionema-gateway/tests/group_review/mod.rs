//! A real bridge, a blocked loopback planner, and scripted choices by call
//! number. All requests use synthetic local accounts.
use super::{bindings::Endpoint, *};
use std::io::ErrorKind;
use std::net::TcpStream;
use std::time::Instant;

fn room(host: &Host, topic: &str, direct: bool) -> String {
    let source=host.post("/api/rooms",json!({
        "platform":"bridge","account":"sky","conversation":"orbital","topic":topic,"direct":direct
    })).error_for_status().unwrap().json::<Value>().unwrap();
    source["id"].as_str().unwrap().into()
}

fn message(room: &str, id: &str, speaker: &str, text: &str) -> Value {
    json!({"id":id,"room":room,"speaker":speaker,"display":"Sky","text":text,"addressed":true})
}

fn silent() -> Value {
    json!({"choice":"silence"})
}
fn answer() -> Value {
    json!({"choice":"reply","text":"A synthetic receipt"})
}

// Keep independent sockets open while the provider holds the first call.
// Waiting for a read timeout here checks that no later request can complete
// under the in-flight model, including a retry of the same event.
fn submit(h: &Host, body: &Value) -> TcpStream {
    let address = h.url.strip_prefix("http://").unwrap().trim_end_matches('/');
    let mut socket = TcpStream::connect(address).unwrap();
    let data = body.to_string();
    write!(socket,"POST /gateway/messages HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {BRIDGE}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",data.len()).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_millis(65)))
        .unwrap();
    let wait = socket
        .peek(&mut [0])
        .expect_err("request completed before release");
    assert!(matches!(
        wait.kind(),
        ErrorKind::WouldBlock | ErrorKind::TimedOut
    ));
    socket
}

fn result(mut socket: TcpStream) -> Value {
    socket
        .set_read_timeout(Some(Duration::from_secs(8)))
        .unwrap();
    let mut response = String::new();
    socket.read_to_string(&mut response).unwrap();
    let (headers, body) = response.split_once("\r\n\r\n").unwrap();
    assert!(headers.starts_with("HTTP/1.1 200 "), "{response}");
    serde_json::from_str(body).unwrap()
}

fn backlog(
    h: &Host,
    room: &str,
    requests: &[Value],
    choices: Vec<Value>,
) -> (Endpoint, Vec<Value>) {
    let planner = console_planner(h, room, choices);
    let outcomes = queued(h, room, requests, &planner);
    (planner, outcomes)
}

pub(super) fn queued(h: &Host, room: &str, requests: &[Value], planner: &Endpoint) -> Vec<Value> {
    planner.set_hold(true);
    let anchor = submit(h, &message(room, "anchor", "outer", "Opening"));
    let deadline = Instant::now() + Duration::from_secs(4);
    while planner.count() == 0 {
        assert!(Instant::now() < deadline, "first message was not admitted");
        std::thread::sleep(Duration::from_millis(5));
    }
    let first = input_at(planner, 0);
    assert_eq!(first["question"]["text"], "Opening");
    assert!(first["chat"]["memory_tools"].is_array());
    let sockets = requests
        .iter()
        .map(|message| submit(h, message))
        .collect::<Vec<_>>();
    assert_eq!(planner.count(), 1);
    planner.set_hold(false);
    assert!(result(anchor)["action"].is_null());
    let outcomes = sockets.into_iter().map(result).collect::<Vec<_>>();
    for (outcome, request) in outcomes.iter().zip(requests) {
        assert_eq!(
            outcome["event"],
            format!(
                "chat/{}/{}",
                request["room"].as_str().unwrap(),
                request["id"].as_str().unwrap()
            )
        );
    }
    outcomes
}

#[test]
fn three_adjacent_messages_share_one_review_and_only_the_focused_request_receives_the_reply() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    host.fixed_group_planning(3);
    let group = room(&host, "north", false);
    crate::persona::set_prompt_templates(
        &host,
        &group,
        json!({"group_review":"Synthetic short review."}),
    );
    let mut middle = message(&group, "two", "second-member", "同一句");
    middle["reply_to"] = json!({"event":format!("chat/{group}/one"),"from_subject":false});
    let mut last = message(&group, "three", "first-member", "Third line");
    last["attachment"] = json!(PNG);
    let requests = [
        message(&group, "one", "first-member", "同一句"),
        middle,
        last,
    ];
    let (planner, responses) = backlog(
        &host,
        &group,
        &requests,
        vec![silent(), json!({"choice":"focus","messages":[2]}), answer()],
    );
    assert_eq!(planner.count(), 3);
    assert_eq!(
        planner.request(1)["messages"][0]["content"],
        "Synthetic short review."
    );
    assert!(
        !planner
            .request(2)
            .to_string()
            .contains("Synthetic short review.")
    );
    let review = input_at(&planner, 1);
    assert_eq!(review["name"], "Iris");
    assert_eq!(review["recent"][0]["text"], "Opening");
    assert_eq!(review["recent"][0]["n"], -1);
    let lines = review["messages"].as_array().unwrap();
    assert_eq!(lines.len(), 3);
    for (i, line) in lines.iter().enumerate() {
        assert_eq!(line["n"], i + 1);
        assert_eq!(line["text"], requests[i]["text"]);
        assert_eq!(line["display"], "Sky");
    }
    assert_eq!(lines[0]["by"], lines[2]["by"]);
    assert_ne!(lines[0]["by"], lines[1]["by"]);
    assert_eq!(lines[1]["reply_to"], 1);
    assert_eq!(lines[2]["media"], true);
    let wire = review.to_string();
    for forbidden in [
        "first-member",
        "second-member",
        group.as_str(),
        PNG,
        "memory_tools",
        "recollections",
        "question",
        "history",
    ] {
        assert!(!wire.contains(forbidden), "{forbidden}");
    }
    let full = input_at(&planner, 2);
    assert_eq!(full["question"]["id"], responses[1]["event"]);
    assert_eq!(full["question"]["speaker"], "second-member");
    assert_eq!(full["chat"]["referenced"]["event"], responses[0]["event"]);
    assert_eq!(full["related"][0]["id"], responses[2]["event"]);
    assert!(full["related"][0]["kind"]["media"].is_null());
    for (i, reply) in responses.iter().enumerate() {
        if i == 1 {
            assert_eq!(reply["action"]["question"], reply["event"]);
            assert_eq!(reply["action"]["text"], "A synthetic receipt");
            assert_eq!(reply["status"], "uncertain");
        } else {
            assert!(reply["action"].is_null() && reply["status"].is_null());
        }
    }
    let receipt = host.bridge(
        "/gateway/receipts",
        json!({"room":group,"id":"two","receipt":"only-two"}),
    );
    assert_eq!(receipt["status"]["delivered"], "only-two");
    for request in requests {
        assert!(host.bridge("/gateway/messages", request)["action"].is_null());
    }
    assert_eq!(planner.count(), 3);
}

#[test]
fn silence_and_invalid_reviews_are_terminal_and_do_not_block_the_next_room() {
    for review in [
        silent(),
        json!({"choice":"focus","messages":[9]}),
        Value::String("invalid fixture".into()),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let host = Host::start(dir.path());
        host.fixed_group_planning(2);
        let group = room(&host, "north", false);
        let other = room(&host, "south", false);
        let requests = [
            message(&group, "a", "one", "A"),
            message(&group, "b", "two", "B"),
            message(&other, "c", "one", "C"),
        ];
        let (planner, replies) =
            backlog(&host, &group, &requests, vec![silent(), review, answer()]);
        assert_eq!(planner.count(), 3);
        assert_eq!(
            input_at(&planner, 1)["messages"].as_array().unwrap().len(),
            2
        );
        assert_eq!(input_at(&planner, 2)["question"]["id"], replies[2]["event"]);
        assert_eq!(replies[2]["action"]["question"], replies[2]["event"]);
        for i in 0..2 {
            assert!(replies[i]["action"].is_null());
            assert!(host.bridge("/gateway/messages", requests[i].clone())["action"].is_null());
        }
        assert_eq!(planner.count(), 3);
    }
}

#[test]
fn private_chats_other_topics_commands_and_retries_do_not_combine() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    host.fixed_group_planning(8);
    let group = room(&host, "alpha", false);
    let other = room(&host, "beta", false);
    let private = room(&host, "direct", true);
    let initial = message(&group, "retry", "one", "Same");
    let requests = [
        initial.clone(),
        initial,
        message(&other, "elsewhere", "two", "Same"),
        message(&group, "before", "one", "Same"),
        message(&group, "command", "two", "/source"),
        message(&group, "after", "one", "Same"),
        message(&private, "p1", "one", "Same"),
        message(&private, "p2", "two", "Same"),
    ];
    let (planner, replies) = backlog(
        &host,
        &group,
        &requests,
        vec![
            silent(),
            answer(),
            silent(),
            silent(),
            silent(),
            silent(),
            silent(),
        ],
    );
    assert_eq!(planner.count(), 7);
    for (call, index) in [0, 2, 3, 5, 6, 7].into_iter().enumerate() {
        assert_eq!(
            input_at(&planner, call + 1)["question"]["id"],
            replies[index]["event"]
        );
    }
    assert!(replies[0]["action"].is_object());
    assert!(replies[1]["action"].is_null());
    assert!(
        replies[4]["action"]["text"]
            .as_str()
            .unwrap()
            .contains("https://")
    );
}

#[test]
fn a_limit_of_one_keeps_every_waiting_turn_on_the_full_planner() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let group = room(&host, "solo", false);
    host.fixed_group_planning(1);
    let requests = [
        message(&group, "a", "one", "Same"),
        message(&group, "b", "two", "Same"),
    ];
    let (planner, replies) = backlog(&host, &group, &requests, vec![silent(), silent(), answer()]);
    assert_eq!(planner.count(), 3);
    for (i, response) in replies.iter().enumerate() {
        assert_eq!(
            input_at(&planner, i + 1)["question"]["id"],
            response["event"]
        );
    }
    assert!(replies[0]["action"].is_null() && replies[1]["action"].is_object());
}

#[test]
fn the_next_prefix_keeps_its_order_and_a_single_tail_needs_no_review() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::start(dir.path());
    let group = room(&host, "capped", false);
    host.fixed_group_planning(2);
    let requests =
        ["first", "second", "third", "fourth", "last"].map(|id| message(&group, id, "one", id));
    let (planner, replies) = backlog(
        &host,
        &group,
        &requests,
        vec![silent(), silent(), silent(), answer()],
    );
    assert_eq!(planner.count(), 4);
    for (i, pair) in [["first", "second"], ["third", "fourth"]]
        .into_iter()
        .enumerate()
    {
        let short = input_at(&planner, i + 1);
        let rows = short["messages"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["text"], pair[0]);
        assert_eq!(rows[1]["text"], pair[1]);
    }
    assert!(replies[..4].iter().all(|v| v["action"].is_null()));
    assert_eq!(replies[4]["action"]["question"], replies[4]["event"]);
    assert_eq!(input_at(&planner, 3)["question"]["id"], replies[4]["event"]);
}

#[test]
fn ordinary_arrivals_fill_the_window_without_a_preexisting_queue_and_share_one_meter() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let group = room(&h, "window", false);
    let planner = console_planner(
        &h,
        &group,
        vec![json!({"choice":"focus","messages":[1]}), answer()],
    );
    attention::sample(&h, 2, 2, 100, 100, 800);
    let make = |id, text| {
        let mut v = message(&group, id, "one", text);
        v["addressed"] = json!(false);
        v
    };
    let a = submit(&h, &make("a", "One"));
    assert_eq!(planner.count(), 0);
    let b = h.bridge("/gateway/messages", make("b", "Two"));
    let a = result(a);
    assert_eq!(planner.count(), 2);
    assert_eq!(input_at(&planner, 0)["messages"][0]["text"], "One");
    assert_eq!(input_at(&planner, 1)["question"]["id"], a["event"]);
    assert_eq!(input_at(&planner, 1)["related"][0]["id"], b["event"]);
    assert_eq!(a["action"]["question"], a["event"]);
    assert!(b["action"].is_null());
    let log = h
        .get(&format!("/api/rooms/{group}/participation"))
        .json::<Value>()
        .unwrap();
    assert_eq!(log["today"]["planning"], 2);
    assert_eq!(log["today"]["known_tokens"], 32);
    assert_eq!(log["records"][0]["sampling"]["priority"], false);
    assert_eq!(log["records"][0]["sampling"]["size"], 2);
    assert_eq!(log["records"][0]["sampling"], log["records"][1]["sampling"]);
    assert_eq!(log["records"][0]["review"]["metered_here"], false);
    assert_eq!(log["records"][1]["review"]["metered_here"], true);
    assert_eq!(log["records"][1]["tokens"], 32);
}

#[test]
fn an_author_hold_on_the_previous_item_wins_over_focus_in_the_same_batch() {
    let dir = tempfile::tempdir().unwrap();
    let h = Host::start(dir.path());
    let group = room(&h, "private-words", false);
    h.fixed_group_planning(2);
    let choices = vec![
        silent(),
        json!({"choice":"focus","messages":[1],
        "holds":[{"message":2,"privacy":"hold_previous"}]}),
        silent(),
    ];
    let requests = [
        message(&group, "one", "one", "Confidential source"),
        message(&group, "two", "one", "Confidential request"),
    ];
    let (planner, outcomes) = backlog(&h, &group, &requests, choices);
    assert_eq!(planner.count(), 2);
    assert!(outcomes.iter().all(|v| v["action"].is_null()));
    h.bridge("/gateway/messages", message(&group, "three", "two", "Next"));
    assert_eq!(planner.count(), 3);
    assert!(!input_at(&planner, 2).to_string().contains("Confidential"));
}
