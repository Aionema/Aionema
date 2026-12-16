//! Console-managed OneBot v11 sessions and Telegram long polling.
use super::{
    connections::{Kind, Link, Settings, valid_account},
    *,
};
use aionema_life::LifeId;
use futures_util::{StreamExt, stream::FuturesOrdered};
use rusqlite::{OptionalExtension, params};
use tokio::sync::{mpsc, watch};

type Cause = &'static str;

pub(super) fn error(code: Cause) -> HostError {
    HostError::Bad(match code {
        "auth" => "adapter.auth",
        "account" => "adapter.account",
        "protocol" => "adapter.protocol",
        "webhook" => "adapter.webhook",
        "polling" => "adapter.polling",
        "offline" => "adapter.offline",
        _ => "adapter.connection",
    })
}

#[derive(Clone, Serialize)]
pub(super) struct Identity {
    pub account: String,
    pub display_name: String,
    pub implementation: &'static str,
}

enum Feed {
    Onebot(mpsc::Receiver<Value>),
    Telegram(reqwest::Client),
}

pub(super) struct Session {
    pub link: Link,
    pub identity: Identity,
    feed: Feed,
}

fn name(v: &Value, secret: &str) -> String {
    let Some(s) = v.as_str().filter(|s| !s.chars().any(char::is_control)) else {
        return String::new();
    };
    if !secret.is_empty() && s.contains(secret) {
        return String::new();
    }
    s.chars().take(80).collect()
}

pub(super) async fn open(kind: Kind, c: &Settings) -> Result<Session, Cause> {
    let token = c.token.as_deref().unwrap_or("");
    let session = match kind {
        Kind::Onebot => {
            let (peer, feed) = socket::connect(&c.endpoint, token)
                .await
                .map_err(|_| "connection")?;
            let version = peer
                .request("get_version_info", json!({}))
                .await
                .map_err(|_| "protocol")?;
            let version = onebot_result(&version)?;
            let product = version["app_name"]
                .as_str()
                .or_else(|| version["app"].as_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            let protocol = version["protocol_version"].as_str().unwrap_or_default();
            if protocol.starts_with("12") {
                return Err("protocol");
            }
            let implementation = match c.client_type.as_str() {
                "snowluma" => "snowluma",
                "napcat" => "napcat",
                "auto" if product.contains("snowluma") => "snowluma",
                "auto" if product.contains("napcat") => "napcat",
                _ => "onebot_v11",
            };
            let info = peer
                .request("get_login_info", json!({}))
                .await
                .map_err(|_| "protocol")?;
            let user = onebot_result(&info)?;
            let account = number(&user["user_id"]).map_err(|_| "account")?;
            let driver = onebot::Onebot::websocket(
                peer,
                account.clone(),
                implementation == "snowluma",
                c.media_origins.clone(),
            );
            Session {
                link: Link::Qq(Arc::new(driver)),
                identity: Identity {
                    account,
                    display_name: name(&user["nickname"], token),
                    implementation,
                },
                feed: Feed::Onebot(feed),
            }
        }
        Kind::Telegram => {
            let (id, _) = token.split_once(':').ok_or("auth")?;
            let http = reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(8))
                .redirect(reqwest::redirect::Policy::none())
                .retry(reqwest::retry::never())
                .no_proxy()
                .build()
                .map_err(|_| "connection")?;
            let base = base(&c.endpoint).map_err(|_| "connection")?;
            let api = |method: &str| endpoint(&base, &[&format!("bot{token}"), method]);
            let user = telegram_result(&http, api("getMe"), json!({}), 12).await?;
            let account = number(&user["id"]).map_err(|_| "account")?;
            if account != id || user["is_bot"] != true {
                return Err("account");
            }
            // A probe never removes an existing webhook or advances the inbox.
            let wh = telegram_result(&http, api("getWebhookInfo"), json!({}), 12).await?;
            if wh["url"].as_str().ok_or("protocol")? != "" {
                return Err("webhook");
            }
            let username = name(&user["username"], token);
            let display_name = if username.is_empty() {
                name(&user["first_name"], token)
            } else {
                format!("@{username}")
            };
            let driver = telegram::Telegram::polling(
                base,
                token.into(),
                account.clone(),
                (!username.is_empty()).then_some(username),
            );
            Session {
                link: Link::Tg(Arc::new(driver)),
                identity: Identity {
                    account,
                    display_name,
                    implementation: "telegram",
                },
                feed: Feed::Telegram(http),
            }
        }
    };
    if !valid_account(&session.identity.account)
        || (!c.expected_account.is_empty() && session.identity.account != c.expected_account)
    {
        return Err("account");
    }
    Ok(session)
}

fn onebot_result(reply: &Value) -> Result<&Value, Cause> {
    if reply["status"] != "ok" || reply["retcode"] != 0 || !reply["data"].is_object() {
        return Err("protocol");
    }
    Ok(&reply["data"])
}

async fn telegram_result(
    client: &reqwest::Client,
    url: Url,
    params: Value,
    timeout: u64,
) -> Result<Value, Cause> {
    let mut res = client
        .post(url)
        .timeout(Duration::from_secs(timeout))
        .json(&params)
        .send()
        .await
        .map_err(|_| "connection")?;
    match res.status().as_u16() {
        401 | 403 => return Err("auth"),
        409 => return Err("polling"),
        200 => {}
        _ => return Err("connection"),
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(|_| "connection")? {
        if bytes.len() + chunk.len() > 4 * 1024 * 1024 {
            return Err("protocol");
        }
        bytes.extend_from_slice(&chunk);
    }
    let mut answer: Value = serde_json::from_slice(&bytes).map_err(|_| "protocol")?;
    if answer["ok"] != true || answer["result"].is_null() {
        return Err("protocol");
    }
    Ok(answer["result"].take())
}

async fn onebot_loop(
    app: &App,
    driver: Arc<onebot::Onebot>,
    mut rx: mpsc::Receiver<Value>,
) -> Cause {
    let mut events = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            Some(_)=events.join_next(), if !events.is_empty()=>{},
            next=rx.recv(),if events.len()<24=>{
                let Some(event)=next else {return "connection"};
                if !driver.ready(){return "connection"}
                if event["post_type"]=="meta_event" && event["meta_event_type"]=="heartbeat" && event["status"]["online"]==false {
                    return "offline"
                }
                if !matches!(event["post_type"].as_str(),Some("message"|"notice")){continue}
                events.spawn(incoming_qq(app.clone(),driver.clone(),event));
            }
        }
    }
}

async fn cursor(
    app: &App,
    life: LifeId,
    driver: &telegram::Telegram,
    c: &Settings,
    next: Option<i64>,
) -> Result<i64, HostError> {
    let origin = format!("{:x}", Sha256::digest(c.endpoint.as_bytes()));
    let account = driver.account.clone();
    let data = app.data.clone();
    blocking(move ||config::Settings::open(&config::Settings::path(&data))?.with_plugin_host(|db|{
        let now=config::now();
        if let Some(next)=next{
            db.execute("INSERT INTO telegram_cursors(life,account,origin,next_id,at)
                VALUES(?1,?2,?3,?4,?5) ON CONFLICT(life,account,origin) DO UPDATE SET
                next_id=CASE WHEN at < ?6 THEN excluded.next_id ELSE MAX(next_id, excluded.next_id) END,at=excluded.at",
                params![life.to_string(),account,origin,next,now,now-7*86400000])?;
        }
        Ok(db.query_row("SELECT next_id FROM telegram_cursors WHERE life=?1 AND account=?2 AND origin=?3 AND at>=?4",
            params![life.to_string(),account,origin,now-7*86400000],|r|r.get(0)).optional()?.unwrap_or(0))
    })).await
}

// Validate the full cursor sequence before queuing any side effects.
fn page(updates: Vec<Value>, offset: i64) -> Result<Vec<(i64, Value)>, Cause> {
    if updates.len() > 25 {
        return Err("protocol");
    }
    let mut page = Vec::with_capacity(updates.len());
    let mut floor = offset;
    for update in updates {
        let id = update["update_id"]
            .as_i64()
            .filter(|n| *n >= 0)
            .ok_or("protocol")?;
        if id < offset {
            continue;
        }
        if id < floor {
            return Err("protocol");
        }
        floor = id.checked_add(1).ok_or("protocol")?;
        page.push((floor, update));
    }
    Ok(page)
}

async fn poll(
    app: &App,
    life: LifeId,
    driver: Arc<telegram::Telegram>,
    c: &Settings,
    http: reqwest::Client,
) -> Result<(), Cause> {
    let mut offset = cursor(app, life, &driver, c, None)
        .await
        .map_err(|_| "polling")?;
    loop {
        let at = tokio::time::Instant::now();
        let data = telegram_result(
            &http,
            driver.method("getUpdates"),
            json!({
                "timeout":c.poll_timeout, "offset":offset,"limit":25,"allowed_updates":["message"]
            }),
            c.poll_timeout + 10,
        )
        .await?;
        let Value::Array(updates) = data else {
            return Err("protocol");
        };
        let page = page(updates, offset)?;
        let mut pending = FuturesOrdered::new();
        // Queue the complete bounded page before waiting on any response.
        // Burst timers can finish out of order. Acknowledge only a contiguous
        // successful prefix, leaving failed work available for redelivery.
        for (next, update) in page {
            let request = incoming_tg(app.clone(), driver.clone(), update);
            pending.push_back(async move { (next, request.await) });
        }
        while let Some((next, result)) = pending.next().await {
            let _ = result.map_err(|_| "polling")?;
            offset = cursor(app, life, &driver, c, Some(next))
                .await
                .map_err(|_| "polling")?;
        }
        tokio::time::sleep_until(at + Duration::from_millis(150)).await;
    }
}

pub(super) async fn worker(
    app: App,
    life: LifeId,
    kind: Kind,
    version: i64,
    config: Settings,
    mut first: Option<Session>,
    mut stop: watch::Receiver<()>,
) {
    loop {
        let start = match first.take() {
            Some(session) => Ok(session),
            None => {
                tokio::select! {biased;_=stop.changed()=>return, session=open(kind,&config)=>session}
            }
        };
        let reason = match start {
            Err(why) => why,
            Ok(session) => {
                if !app
                    .platforms
                    .online(kind, version, session.link.clone(), session.identity)
                {
                    return;
                }
                let drive = async {
                    match (session.link, session.feed) {
                        (Link::Qq(driver), Feed::Onebot(events)) => {
                            onebot_loop(&app, driver, events).await
                        }
                        (Link::Tg(driver), Feed::Telegram(http)) => {
                            poll(&app, life, driver, &config, http)
                                .await
                                .err()
                                .unwrap_or("polling")
                        }
                        _ => "protocol",
                    }
                };
                tokio::select! {biased;_=stop.changed()=>return, reason=drive=>reason}
            }
        };
        if !app.platforms.retry(kind, version, reason) {
            return;
        }
        tokio::select! {_=stop.changed()=>return, _=tokio::time::sleep(Duration::from_secs(config.reconnect_seconds))=>{}}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cursor_page_is_checked_before_admission() {
        let updates = |ids: &[i64]| ids.iter().map(|id| json!({"update_id":id})).collect();
        let accepted = page(updates(&[1, 3, 7]), 3).unwrap();
        assert_eq!(
            accepted
                .into_iter()
                .map(|(next, _)| next)
                .collect::<Vec<_>>(),
            [4, 8]
        );
        for bad in [&[-1][..], &[4, 3], &[4, 4], &[i64::MAX]] {
            assert!(page(updates(bad), 0).is_err());
        }
        assert!(page(vec![json!({})], 0).is_err());
        assert!(page(updates(&(0..26).collect::<Vec<_>>()), 0).is_err());
    }
}
