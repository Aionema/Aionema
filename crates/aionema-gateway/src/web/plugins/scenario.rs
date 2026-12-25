//! Offline native and MaiBot lifecycles through the console's real router and simulated delivery.
//! Only the public catalog and pinned files are supplied by first-party fixtures.
use super::*;
use aionema_runtime::Stage;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::{net::TcpListener, sync::oneshot, task::JoinHandle};

const NATIVE: &str = "/api/plugins?source=registry&q=demo.starlight";
const SEARCH: &str = "/api/plugins?source=maibot&q=Orbit";
const MANAGE: &str = "/api/plugins/manage";

#[derive(Default)]
pub(super) struct Fixtures {
    refreshes: AtomicUsize,
    reads: AtomicUsize,
}

impl Fixtures {
    pub(super) fn native_catalog(&self) -> registry::Snapshot {
        match self.refreshes.fetch_add(1, Ordering::SeqCst) {
            0 => registry::starlight_catalog(false),
            1 => registry::starlight_catalog(true),
            _ => panic!("unexpected registry request"),
        }
    }

    pub(super) fn catalog(&self) -> catalog::Snapshot {
        match self.refreshes.fetch_add(1, Ordering::SeqCst) {
            0 => catalog::orbit_catalog(false),
            1 => catalog::orbit_catalog(true),
            _ => panic!("unexpected catalog request"),
        }
    }

    pub(super) fn fetch(
        &self,
        request: market::Fetch,
        python: Option<&Path>,
    ) -> Result<package::Package, HostError> {
        let index = self.reads.fetch_add(1, Ordering::SeqCst);
        assert!(index < 2, "confirmation and rollback must use local bytes");
        let item = match request {
            market::Fetch::Mai(item) => item,
            market::Fetch::Published(release, revision) => {
                let updated = index == 1;
                assert_eq!(revision, if updated { "b" } else { "a" }.repeat(40));
                return registry::read_starlight(&release, updated);
            }
        };
        let board = catalog::orbit_catalog(index == 1);
        let expected = &board.items[0];
        assert_eq!(item.repository, expected.repository);
        assert_eq!(item.commit, expected.commit);
        let python = python.expect("Orbit requires a local Python 3.10+ interpreter");
        compat::inspect_release(&item, python, |name, limit| {
            let bytes = match name {
                "_manifest.json" => serde_json::to_vec(&expected.manifest)?,
                "plugin.py" => catalog::ORBIT.as_bytes().to_vec(),
                _ => panic!("unexpected file request"),
            };
            assert!(bytes.len() <= limit);
            Ok(bytes)
        })
    }
}

struct Console {
    client: reqwest::Client,
    url: String,
    cookie: String,
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl Console {
    async fn start(dir: &Path, token: Option<&str>, source: Arc<Fixtures>) -> Self {
        let mut app = App::new(dir.into(), None).unwrap();
        app.local_simulation = true;
        Arc::get_mut(&mut app.plugins).unwrap().fixtures = Some(source);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (shutdown, stop) = oneshot::channel();
        let task = tokio::spawn(async move {
            axum::serve(listener, router(app))
                .with_graceful_shutdown(async {
                    let _ = stop.await;
                })
                .await
                .unwrap();
        });
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(30))
            .pool_max_idle_per_host(0)
            .build()
            .unwrap();
        let login = client
            .post(format!("{url}/api/login"))
            .header("x-aionema-request", "console")
            .json(&match token {
                Some(token) => json!({"token":token,"new_password":"Plugin-Mock#12"}),
                None => json!({"password":"Plugin-Mock#12"}),
            })
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        let cookie = login.headers()["set-cookie"]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        Self {
            client,
            url,
            cookie,
            shutdown,
            task,
        }
    }

    async fn stop(self) {
        self.shutdown.send(()).unwrap();
        self.task.await.unwrap();
    }

    async fn get(&self, path: &str) -> Value {
        self.client
            .get(format!("{}{path}", self.url))
            .header("cookie", &self.cookie)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    async fn post(&self, path: &str, body: &Value, status: u16) -> Value {
        let result = self
            .client
            .post(format!("{}{path}", self.url))
            .header("cookie", &self.cookie)
            .header("x-aionema-request", "console")
            .json(body)
            .send()
            .await
            .unwrap();
        assert_eq!(result.status().as_u16(), status, "{path}");
        if status == 204 {
            Value::Null
        } else {
            result.json().await.unwrap()
        }
    }

    async fn item(&self, native: bool) -> Value {
        let page = self.get(if native { NATIVE } else { SEARCH }).await;
        if native {
            assert_eq!(page["total"], 1);
            assert_eq!(page["items"][0]["id"], "demo.starlight");
            assert_eq!(page["items"][0]["channel"], "registry");
            return page["items"][0].clone();
        }
        assert_eq!(page["total"], 1);
        assert_eq!(page["items"][0]["id"], "Orbit");
        assert_eq!(page["items"][0]["channel"], "maibot");
        page["items"][0].clone()
    }

    async fn manage(&self, item: &Value, action: &str) -> Value {
        let mut body =
            json!({"key":item["key"],"version_token":item["version_token"],"action":action});
        let native = item["channel"] == "registry";
        let change = matches!(action, "update" | "rollback");
        if change {
            let review = self.post("/api/plugins/review", &body, 200).await;
            if native {
                assert_eq!(review["to"]["publisher"], "Aionema");
                assert_eq!(
                    review["to"]["version"],
                    if action == "update" {
                        "0.2.0-alpha.1"
                    } else {
                        "0.1.0-alpha.1"
                    }
                );
                assert_eq!(review["storage"]["can_keep"], true);
                assert_eq!(
                    review["changes"]["settings"]["changed"][0]["after"]["default"],
                    if action == "update" { 2 } else { 1 }
                );
            } else {
                let (version, sdk, commit) = if action == "update" {
                    ("2.0.0", "2.24.0", "d".repeat(40))
                } else {
                    ("1.0.0", "2.20.0", "c".repeat(40))
                };
                assert_eq!(review["from"]["version"], item["installed_version"]);
                assert_eq!(review["from"]["commit"], item["upstream_commit"]);
                assert_eq!(review["to"]["version"], version);
                assert_eq!(review["to"]["maibot"]["sdk"], sdk);
                assert_eq!(review["to"]["commit"], commit);
            }
            assert_eq!(
                review["changes"]["permissions"],
                json!({"added":[],"removed":[]})
            );
            assert_eq!(
                self.item(native).await["version_token"],
                item["version_token"]
            );
            body["review_id"] = review["review_id"].clone();
        }
        body["confirm"] = json!(true);
        if change || action == "remove" {
            body["data_policy"] = json!(if native && change { "keep" } else { "clear" });
        }
        self.post(MANAGE, &body, 204).await;
        if change {
            self.post(MANAGE, &body, 409).await;
        }
        self.item(native).await
    }

    async fn stars(&self, room: &str, id: &str, expected: Option<u32>) {
        let response = self
            .post(
                &format!("/api/rooms/{room}/messages"),
                &json!({"id":id,"text":"/demo.starlight:starlight Vega"}),
                200,
            )
            .await;
        if let Some(n) = expected {
            assert_eq!(response["decision"]["reply"], format!("你好，Vega！ ✦ {n}"));
            assert!(
                response["delivery"]["delivered"]
                    .as_str()
                    .unwrap()
                    .starts_with("console/")
            );
        } else {
            assert!(response["decision"].is_null());
            assert!(response["delivery"]["delivered"].is_null());
        }
    }
    async fn command(&self, room: &str, id: &str, sdk: Option<&str>) {
        let result = self
            .post(
                &format!("/api/rooms/{room}/messages"),
                &json!({"id":id, "text":"/target"}),
                200,
            )
            .await;
        if let Some(sdk) = sdk {
            assert_eq!(result["decision"]["reply"], sdk);
            assert!(
                result["delivery"]["delivered"]
                    .as_str()
                    .unwrap()
                    .starts_with("console/")
            );
        } else {
            assert!(result["decision"].is_null());
            assert!(result["delivery"]["delivered"].is_null());
        }
    }
}

#[tokio::test]
async fn native_and_maibot_install_update_and_rollback_over_http() {
    // App::new reads platform and model paths. If configured, run this test in
    // a clean child without changing the environment of any concurrent tests.
    let inherited: Vec<_> = std::env::vars_os()
        .map(|(key, _)| key)
        .filter(|key| key.to_string_lossy().starts_with("AIONEMA_"))
        .collect();
    if !inherited.is_empty() {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        for key in inherited {
            child.env_remove(key);
        }
        assert!(
            child
                .arg("web::plugins::scenario::")
                .status()
                .unwrap()
                .success()
        );
        return;
    }
    native_lifecycle().await;
    orbit_lifecycle().await;
}

async fn orbit_lifecycle() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let token = config::Settings::open(&config::Settings::path(path))
        .unwrap()
        .bootstrap(None)
        .unwrap()
        .unwrap();
    let source = Arc::new(Fixtures::default());
    let host = Console::start(path, Some(&token), source.clone()).await;
    assert_eq!(host.get("/api/state").await["setup_required"], true);
    host.post("/api/setup/life", &json!({"name":"Orbit fixture"}), 204)
        .await;
    let state = host.get("/api/state").await;
    let room = state["rooms"][0]["id"].as_str().unwrap();
    assert_eq!(state["local_simulation"], true);
    let empty = host.get(SEARCH).await;
    assert_eq!(empty["total"], 0);
    assert_eq!(empty["python"], true, "Orbit requires Python 3.10+");
    host.post("/api/plugins/refresh", &json!({}), 204).await;
    let listing = host.item(false).await;
    assert_eq!(listing["status"], "candidate");
    assert_eq!(listing["catalog_version"], "1.0.0");
    let installed = host.manage(&listing, "install").await;
    assert_eq!(installed["status"], "inspected");
    assert_eq!(installed["enabled"], false);
    host.command(room, "before-grant", None).await;
    let first = host.manage(&installed, "enable").await;
    assert_eq!(first["enabled"], true);
    host.command(room, "first", Some("2.20.0")).await;

    host.post("/api/plugins/refresh", &json!({}), 204).await;
    let offer = host.item(false).await;
    assert_eq!(offer["enabled"], true);
    assert_eq!(offer["update_version"], "2.0.0");
    let updated = host.manage(&offer, "update").await;
    assert_eq!(updated["enabled"], false);
    assert_eq!(updated["installed_version"], "2.0.0");
    assert_eq!(updated["rollback_version"], "1.0.0");
    host.command(room, "before-new-grant", None).await;
    let second = host.manage(&updated, "enable").await;
    host.command(room, "second", Some("2.24.0")).await;

    let restored = host.manage(&second, "rollback").await;
    assert_eq!(restored["enabled"], false);
    assert_eq!(restored["installed_version"], "1.0.0");
    assert_eq!(restored["upstream_commit"], first["upstream_commit"]);
    assert!(restored["rollback_version"].is_null());
    host.command(room, "before-restore-grant", None).await;
    let active = host.manage(&restored, "enable").await;
    host.command(room, "restored", Some("2.20.0")).await;
    host.stop().await;

    let host = Console::start(path, None, source.clone()).await;
    assert_eq!(host.get("/api/state").await["life"], state["life"]);
    let reopened = host.item(false).await;
    assert_eq!(reopened["version_token"], active["version_token"]);
    assert_eq!(reopened["enabled"], true);
    assert_eq!(reopened["health"]["state"], "healthy");
    assert_eq!(reopened["health"]["calls"], 1);
    host.command(room, "reopened", Some("2.20.0")).await;
    let disabled = host.manage(&reopened, "disable").await;
    assert_eq!(disabled["enabled"], false);
    host.command(room, "disabled", None).await;
    let removed = host.manage(&disabled, "remove").await;
    assert_eq!(removed["installed"], false);
    let diagnostics = host
        .post(
            "/api/plugins/history",
            &json!({
                "key":removed["key"],"version_token":removed["version_token"]
            }),
            200,
        )
        .await;
    assert_eq!(diagnostics["lost"], 0);
    let rows = diagnostics["entries"].as_array().unwrap();
    let versions = rows
        .iter()
        .filter(|e| e["mode"] == "live")
        .map(|e| {
            assert_eq!(e["kind"], "command");
            assert_eq!(e["status"], "ok");
            e["version"].as_str().unwrap()
        })
        .collect::<Vec<_>>();
    assert_eq!(versions, ["1.0.0", "1.0.0", "2.0.0", "1.0.0"]);
    assert!(!diagnostics.to_string().contains("/target"));
    assert_eq!(
        host.get(&format!("{SEARCH}&view=installed")).await["total"],
        0
    );
    host.command(room, "removed", None).await;
    host.stop().await;

    assert_eq!(source.refreshes.load(Ordering::SeqCst), 2);
    assert_eq!(source.reads.load(Ordering::SeqCst), 2);
    let snap = Ledger::open_read_only(life_path(path))
        .unwrap()
        .snapshot()
        .unwrap();
    assert_eq!(
        snap.trace()
            .iter()
            .filter(|r| r.stage == Stage::PluginRequested)
            .count(),
        4
    );
    assert!(
        !snap
            .trace()
            .iter()
            .any(|r| r.stage == Stage::ModelRequested)
    );
    dir.close().unwrap();
}

async fn native_lifecycle() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let token = config::Settings::open(&config::Settings::path(path))
        .unwrap()
        .bootstrap(None)
        .unwrap()
        .unwrap();
    let source = Arc::new(Fixtures::default());
    let host = Console::start(path, Some(&token), source.clone()).await;
    host.post("/api/setup/life", &json!({"name":"Starlight fixture"}), 204)
        .await;
    let state = host.get("/api/state").await;
    let room = state["rooms"][0]["id"].as_str().unwrap();
    assert_eq!(host.get(NATIVE).await["total"], 0);
    host.post("/api/plugins/registry", &json!({}), 204).await;
    let listing = host.item(true).await;
    let install = host.manage(&listing, "install").await;
    assert_eq!(install["enabled"], false);
    host.stars(room, "before-grant", None).await;
    let enabled = host.manage(&install, "enable").await;
    assert_eq!(enabled["enabled"], true);
    host.stars(room, "first", Some(1)).await;
    host.post("/api/plugins/registry", &json!({}), 204).await;
    let offer = host.item(true).await;
    assert_eq!(offer["update_version"], "0.2.0-alpha.1");
    assert_eq!(offer["health"]["calls"], 1);
    let next = host.manage(&offer, "update").await;
    assert_eq!(next["enabled"], false);
    assert_eq!(next["installed_version"], "0.2.0-alpha.1");
    host.stars(room, "before-update-grant", None).await;
    let enabled = host.manage(&next, "enable").await;
    host.stars(room, "updated", Some(3)).await;
    let previous = host.manage(&enabled, "rollback").await;
    assert_eq!(previous["enabled"], false);
    assert_eq!(previous["installed_version"], "0.1.0-alpha.1");
    host.stars(room, "before-restore-grant", None).await;
    let restored = host.manage(&previous, "enable").await;
    host.stars(room, "restored", Some(4)).await;
    host.stop().await;
    let host = Console::start(path, None, source.clone()).await;
    assert_eq!(host.get("/api/state").await["life"], state["life"]);
    let reopened = host.item(true).await;
    assert_eq!(reopened["version_token"], restored["version_token"]);
    host.stars(room, "post-restart", Some(5)).await;
    let disabled = host.manage(&reopened, "disable").await;
    host.stars(room, "after-disable", None).await;
    let removed = host.manage(&disabled, "remove").await;
    assert!(!removed["installed"].as_bool().unwrap());
    assert_eq!(removed["restorable"], json!([]));
    host.stars(room, "after-removal", None).await;
    host.stop().await;
    assert_eq!(source.reads.load(Ordering::SeqCst), 2);
    assert_eq!(source.refreshes.load(Ordering::SeqCst), 2);
    let db = Ledger::open_read_only(life_path(path)).unwrap();
    assert!(db.plugin_storage_summary().unwrap().is_empty());
    assert_eq!(
        db.snapshot()
            .unwrap()
            .trace()
            .iter()
            .filter(|v| v.stage == Stage::PluginRequested)
            .count(),
        4
    );
    drop(db);
    dir.close().unwrap();
}
