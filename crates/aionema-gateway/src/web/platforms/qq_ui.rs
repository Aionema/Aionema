//! Operator-only QQ metadata. The OneBot adapter never supplies an avatar URL.
use super::*;
use std::collections::{HashSet, VecDeque};
use std::sync::Mutex;

pub(super) fn name(value: &Value) -> Option<String> {
    let name = value.as_str()?.trim();
    (!name.is_empty() && !name.chars().any(char::is_control))
        .then(|| name.chars().take(128).collect())
}

// Per-connection and versioned. Discard these display hints on reconnect,
// never copy them to the model, persisted aliases, or other conversations.
#[derive(Default)]
pub(super) struct GroupNames(Mutex<VecDeque<(Scope, i64, String)>>);

impl GroupNames {
    pub(super) fn record(&self, scope: &Scope, version: i64, name: String) {
        let mut names = self.0.lock().unwrap_or_else(|e| e.into_inner());
        names.retain(|(s, _, _)| s != scope);
        names.push_front((scope.clone(), version, name));
        names.truncate(512);
    }

    fn get(&self, scope: &Scope, version: i64) -> Option<String> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|(s, v, _)| s == scope && *v == version)
            .map(|(_, _, title)| title.clone())
    }
}

pub(in crate::web) fn console_rooms(app: &App, state: &Snapshot) -> Result<Vec<Room>, HostError> {
    let mut rooms = rooms_in(state)?;
    for room in &mut rooms {
        if room.mode != Mode::Disabled {
            room.platform_name = app.imported_titles.get(&room.scope).cloned();
        }
    }
    if state.is_shadow() || !rooms.iter().any(|r| r.scope.platform == "onebot") {
        return Ok(rooms);
    }
    let connection = app.platforms.qq();
    let mut direct = std::collections::HashMap::new();
    for room in &mut rooms {
        let scope = &room.scope;
        if scope.platform != "onebot" || room.mode == Mode::Disabled {
            continue;
        }
        if scope.audience == Audience::Direct {
            direct.insert(scope, &mut room.platform_name);
        } else if let Some(d) = connection.as_ref().filter(|d| d.account == scope.account) {
            room.platform_name = d.groups.get(scope, room.version);
        }
    }
    // Read each trace row at most once, even with many private chats.
    // Group cards must never become the name of a private contact.
    let mut withdrawn = HashSet::new();
    for row in state.trace().iter().rev() {
        if direct.is_empty() {
            break;
        }
        if row.stage != aionema_runtime::Stage::Observed {
            continue;
        }
        let Some(event) = state.event(&row.event) else {
            continue;
        };
        match &event.kind {
            EventKind::Withdraw { question } => {
                withdrawn.insert(question.as_str());
            }
            EventKind::Message {
                display,
                interaction,
                ..
            } if event.speaker == event.scope.conversation
                && !withdrawn.contains(event.id.as_str())
                && !interaction.as_ref().is_some_and(Interaction::notice) =>
            {
                if let Some(title) = direct.remove(&event.scope) {
                    if display != &event.speaker {
                        *title = Some(display.clone());
                    }
                }
            }
            _ => {}
        }
    }
    Ok(rooms)
}

async fn inbox(
    State(app): State<App>,
    Extension(operator): Extension<config::Operator>,
    Query(query): Query<DialogueQuery>,
) -> Result<Response, HostError> {
    blocking(move || {
        let ledger = Ledger::open_read_only(life_path(&app.data))?;
        let cursor = |revision: i64| {
            let key = (
                app.instance_marker.get(),
                &operator.name,
                app.platforms.qq().map(|d| d.id()),
                revision,
            );
            serde_json::to_vec(&key).map(|data| format!("{:x}", Sha256::digest(data)))
        };
        if let Some(after) = query.after.filter(|v| !v.is_empty()) {
            if after == cursor(ledger.head_revision()?)? {
                return Ok(StatusCode::NO_CONTENT.into_response());
            }
        }
        let state = ledger.snapshot()?;
        let rooms: Vec<_> = console_rooms(&app, &state)?
            .into_iter()
            .filter(|r| r.scope.platform == "onebot")
            .collect();
        Ok(Json(
            json!({"rooms":rooms,"account":app.platforms.qq().map(|d| d.account.clone()),
            "life":state.birth().life_id,"operator":operator.name,
            "cursor":cursor(state.revision())?}),
        )
        .into_response())
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProfileQuery {
    life: aionema_life::LifeId,
    version: i64,
    user: Option<String>,
}

fn profile(
    app: &App,
    id: &str,
    query: &ProfileQuery,
) -> Result<(Scope, Arc<onebot::Onebot>), HostError> {
    let state = Ledger::open_read_only(life_path(&app.data))?.snapshot()?;
    let scope = resolve_state(&state, id)?;
    let access = state.source_access(&scope)?;
    if state.birth().life_id != query.life
        || scope.platform != "onebot"
        || access.version != query.version
        || access.mode == Mode::Disabled
        || !connections::valid_account(&scope.conversation)
        || scope.topic.is_some()
    {
        return Err(HostError::NotFound);
    }
    let connection = app
        .platforms
        .qq()
        .filter(|d| d.account == scope.account)
        .ok_or(HostError::NotFound)?;
    if let Some(user) = &query.user {
        if !connections::valid_account(user)
            || (user != &scope.account
                && !state.dialogue(&scope).iter().any(|line| {
                    !line.from_subject && !line.quote_unavailable && &line.speaker == user
                }))
        {
            return Err(HostError::NotFound);
        }
    }
    Ok((scope, connection))
}

fn avatar_url(scope: &Scope, user: Option<&str>) -> String {
    // All interpolated identifiers are canonical positive OneBot integers.
    if user.is_none() && scope.audience == Audience::Group {
        let id = &scope.conversation;
        format!("https://p.qlogo.cn/gh/{id}/{id}/100")
    } else {
        let id = user.unwrap_or(&scope.conversation);
        format!("https://q1.qlogo.cn/g?b=qq&nk={id}&s=100")
    }
}

// Neither network request holds a database handle or the turn queue.
// Recheck the session, exact room, access and account after external I/O.
async fn avatar(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(id): Route<String>,
    Query(query): Query<ProfileQuery>,
) -> Result<Response, HostError> {
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(6);
    let permit = SLOTS.acquire().await.map_err(|_| HostError::Platform)?;
    blocking(move || {
        let _permit = permit;
        let (scope, connection) = profile(&app, &id, &query)?;
        let url = avatar_url(&scope, query.user.as_deref());
        let reply = client()?
            .get(url)
            .timeout(Duration::from_secs(4))
            .send()
            .map_err(|_| HostError::NotFound)?;
        if !reply.status().is_success() {
            return Err(HostError::NotFound);
        }
        let content = bytes(reply, 256 * 1024)?;
        let media = aionema_runtime::store::chat::validate_image(&content)
            .map_err(|_| HostError::NotFound)?;
        if profile(&app, &id, &query)?.1.id() != connection.id() {
            return Err(HostError::NotFound);
        }
        app.settings()?.with_login(&who, |_| Ok(()))?;
        Ok(([(header::CONTENT_TYPE, media.mime)], content).into_response())
    })
    .await
}

async fn group(
    State(app): State<App>,
    Extension(who): Extension<EditorIdentity>,
    Route(id): Route<String>,
    Query(query): Query<ProfileQuery>,
) -> Result<Json<Value>, HostError> {
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    let permit = SLOTS.acquire().await.map_err(|_| HostError::Platform)?;
    blocking(move || {
        let _permit = permit;
        let (scope, connection) = profile(&app, &id, &query)?;
        if scope.audience != Audience::Group || query.user.is_some() {
            return Err(HostError::NotFound);
        }
        if let Some(title) = connection.groups.get(&scope, query.version) {
            return Ok(Json(json!({"name":title})));
        }
        let group = scope
            .conversation
            .parse::<i64>()
            .map_err(|_| HostError::NotFound)?;
        let info = connection.call(&client()?, "get_group_info", json!({"group_id":group}))?;
        let data = &info["data"];
        if info["status"] != "ok"
            || info["retcode"] != 0
            || number(&data["group_id"]).ok().as_ref() != Some(&scope.conversation)
            || profile(&app, &id, &query)?.1.id() != connection.id()
        {
            return Err(HostError::NotFound);
        }
        app.settings()?.with_login(&who, |_| Ok(()))?;
        let title = name(&data["group_name"]).ok_or(HostError::NotFound)?;
        connection
            .groups
            .record(&scope, query.version, title.clone());
        Ok(Json(json!({"name":title})))
    })
    .await
}

pub(in crate::web) fn qq_controls() -> Router<App> {
    Router::new()
        .route("/api/qq/rooms", get(inbox))
        .route("/api/rooms/{room}/qq-avatar", get(avatar))
        .route("/api/rooms/{room}/qq-group", get(group))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn qq_avatars_distinguish_the_room_member_and_subject() {
        let mut scope = Scope {
            platform: "onebot".into(),
            account: "42".into(),
            audience: Audience::Group,
            conversation: "77".into(),
            topic: None,
        };
        assert_eq!(avatar_url(&scope, None), "https://p.qlogo.cn/gh/77/77/100");
        assert_eq!(
            avatar_url(&scope, Some("9")),
            "https://q1.qlogo.cn/g?b=qq&nk=9&s=100"
        );
        assert_eq!(
            avatar_url(&scope, Some(&scope.account)),
            "https://q1.qlogo.cn/g?b=qq&nk=42&s=100"
        );
        scope.audience = Audience::Direct;
        assert_eq!(
            avatar_url(&scope, None),
            "https://q1.qlogo.cn/g?b=qq&nk=77&s=100"
        );
    }
}
