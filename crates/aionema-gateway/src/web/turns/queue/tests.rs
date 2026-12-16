//! Deterministic FIFO tests with local synthetic grants. No timers are used
//! to infer scheduling order or to trigger a batch.
use super::*;
use std::future::ready;
use tokio::time::timeout;

fn synthetic(room: &str, origin: Origin) -> Job {
    Job {
        room: Some(room.into()),
        origin,
        idle: false,
        slot: None,
        arrival: ready(Ok(sources::Arrival::Immediate)).boxed(),
        arrived: tokio::time::Instant::now(),
        receive: Some(Box::new(|_, _| unreachable!())),
        reply: oneshot::channel().0,
    }
}

#[test]
fn idle_and_authority_boundaries_stop_the_adjacent_prefix() {
    let console = || Origin::Console("owner".into(), "first".into());
    let mut queue = Queue::default();
    let mut first = synthetic("north", console());
    queue.waiting.push_back(synthetic("north", console()));
    queue.waiting.push_back(synthetic("south", console()));
    queue.waiting.push_back(synthetic("north", console()));
    assert_eq!(queue.prefix(&first), 2);
    first.idle = true;
    assert_eq!(queue.prefix(&first), 1);
    first.idle = false;
    for origin in [
        Origin::Bridge,
        Origin::Console("owner".into(), "new".into()),
        Origin::Console("someone".into(), "first".into()),
        Origin::Platform(uuid::Uuid::new_v4()),
    ] {
        first.origin = origin;
        assert_eq!(queue.prefix(&first), 1);
    }
    queue.waiting.clear();
    for _ in 0..20 {
        queue.waiting.push_back(synthetic("north", Origin::Bridge));
    }
    assert_eq!(queue.prefix(&synthetic("north", Origin::Bridge)), 16);
    let id = uuid::Uuid::new_v4();
    queue
        .waiting
        .push_front(synthetic("north", Origin::Platform(id)));
    assert_eq!(queue.prefix(&synthetic("north", Origin::Platform(id))), 2);
    assert_eq!(queue.prefix(&first), 1);
}

fn fixture() -> (tempfile::TempDir, App) {
    let dir = tempfile::tempdir().unwrap();
    let mut settings = config::Settings::open(&config::Settings::path(dir.path())).unwrap();
    settings.bootstrap(None).unwrap();
    settings
        .with_plugin_host(|c| create_initial_life(dir.path(), "Fixture", c))
        .unwrap();
    let app = App::new(dir.path().into(), None).unwrap();
    (dir, app)
}

#[tokio::test]
async fn serial_slots_precede_later_controls_and_abandoned_waiters_never_observe() {
    let (_dir, app) = fixture();
    let lock = app.serial.clone().lock_owned().await;
    let log = Arc::new(Mutex::new(Vec::new()));
    let ticket = |id| {
        let log = log.clone();
        run(
            app.clone(),
            Some(room_id(&crate::default_scope())),
            Origin::Bridge,
            move |_, prior| {
                assert!(matches!(
                    prior,
                    sources::Arrival::Registered(Access {
                        mode: Mode::Active,
                        ..
                    })
                ));
                log.lock().unwrap().push(id);
                Ok(Step::Complete(Json(json!(id))))
            },
        )
    };
    let a = ticket(1);
    let (control, immediate) = start(app.serial.clone().lock_owned());
    assert!(!immediate);
    drop(ticket(2));
    let b = ticket(3);
    drop(lock);
    let guard = timeout(Duration::from_secs(5), control).await.unwrap();
    assert_eq!(*log.lock().unwrap(), [1]);
    drop(guard);
    // Poll the response futures in reverse. The callback order is unchanged.
    assert_eq!(
        timeout(Duration::from_secs(5), b).await.unwrap().unwrap().0,
        3
    );
    assert_eq!(a.await.unwrap().0, 1);
    assert_eq!(*log.lock().unwrap(), [1, 3]);
}

#[tokio::test]
async fn waiting_grant_cannot_be_replaced_by_a_newer_authorization() {
    let (_dir, app) = fixture();
    let mut db = app.ledger().unwrap();
    let scope = Scope {
        platform: "bridge".into(),
        ..crate::default_scope()
    };
    let grant = |can_send| Grant {
        scope: scope.clone(),
        can_send,
    };
    db.grant_chat_scope(grant(false), &WallClock).unwrap();
    let lock = app.serial.clone().lock_owned().await;
    let room = Some(room_id(&scope));
    let target = scope.clone();
    let response = run(app.clone(), room, Origin::Bridge, move |app, prior| {
        let access = app.ledger()?.snapshot()?.source_access(&target)?;
        Ok(sources::skip(access, prior).expect("a queued item cannot borrow the later grant"))
    });
    // Pause publication of the real grant read. The live authorization
    // can still change outside the serial turn while the job is queued.
    let (observed, captured) = oneshot::channel();
    let (release, paused) = oneshot::channel();
    {
        let mut queue = app.inbox.lock().unwrap();
        let entry = queue.waiting.front_mut().unwrap();
        let read = std::mem::replace(&mut entry.arrival, ready(Err(HostError::Forbidden)).boxed());
        entry.arrival = async move {
            let prior = read.await?;
            observed
                .send(matches!(
                    prior,
                    sources::Arrival::Registered(Access {
                        mode: Mode::ReceiveOnly,
                        ..
                    })
                ))
                .unwrap();
            paused.await.unwrap();
            Ok(prior)
        }
        .boxed();
    }
    drop(lock);
    assert!(
        timeout(Duration::from_secs(5), captured)
            .await
            .unwrap()
            .unwrap()
    );
    db.grant_chat_scope(grant(true), &WallClock).unwrap();
    release.send(()).unwrap();
    let result = timeout(Duration::from_secs(5), response)
        .await
        .unwrap()
        .unwrap()
        .0;
    assert_eq!(result["reason"], "source_changed");
}
