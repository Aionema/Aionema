//! Translate learned material separately from the source receipt audit.
use super::*;

const LIBRARY: &str = "persona-library";

type Account = (String, String);

#[derive(Default)]
struct Members {
    origins: BTreeMap<String, Origin>,
    people: BTreeMap<Account, String>,
}

fn account(row: &Value) -> Option<Account> {
    let platform = string(row, "platform");
    let user = string(row, "user_id");
    (!platform.trim().is_empty() && !user.trim().is_empty())
        .then(|| (platform.to_owned(), user.to_owned()))
}

fn actor((platform, user): &Account) -> String {
    composite("actor", &[platform, user])
}

pub(super) fn people(db: &mut Snapshot, out: &mut Intake, evidence: &Evidence) -> Result<()> {
    let mut members = BTreeMap::<String, Members>::new();
    for row in db.rows(
        out,
        "person_info",
        &["id", "platform", "user_id", "person_id"],
        &[
            "individual_id",
            "user_nickname",
            "person_name",
            "group_cardname",
            "is_known",
            "know_counts",
            "first_known_time",
            "last_known_time",
        ],
    )? {
        let mut item = record(
            &row,
            "person_info",
            "legacy-person",
            "Imported account claim",
            string(&row, "user_nickname"),
            Kind::Person,
        )?;
        let mut origins = vec![];
        if let Some(id) = account(&row) {
            item.actor = Some(actor(&id));
            let scopes = evidence.actors.get(&id);
            if let Some(scopes) = scopes {
                origins.extend(scopes.values().cloned());
            }
            let individual = string(&row, "individual_id");
            if !individual.trim().is_empty() {
                let member = members.entry(individual.into()).or_default();
                if let Some(scopes) = scopes {
                    member.origins.extend(scopes.clone());
                }
                member.people.insert(id, string(&row, "person_id").into());
            }
        }
        out.entries.push(entry(item, origins));
    }
    for mut row in db.rows(
        out,
        "individuals",
        &["individual_id", "display_name"],
        &["created_at", "is_known", "profile_sources_json"],
    )? {
        let individual = string(&row, "individual_id");
        let member = members.remove(individual).unwrap_or_default();
        // Keep only profile fields from the same account. Upstream extensions
        // may include free text or message excerpts in this JSON column.
        let sources = crate::bundle::parsed(&row["profile_sources_json"]);
        let sources: Vec<_> = sources
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|source| {
                let id = account(source)?;
                let matches = |field: &str, expected: &str| {
                    source[field].is_null() || string(source, field) == expected
                };
                let person = member.people.get(&id)?;
                if !matches("individual_id", individual) || !matches("person_id", person) {
                    return None;
                }
                let mut identity = crate::exchange::pick(
                    source,
                    &["platform", "user_id", "person_id", "individual_id"],
                );
                if let Some(name) = source["display_name"].as_str() {
                    identity["display_name"] = json!(name);
                }
                if let Some(known) = source["is_known"].as_bool() {
                    identity["is_known"] = json!(known);
                }
                Some(identity)
            })
            .collect();
        row["profile_sources_json"] = Value::Array(sources);
        let mut item = record(
            &row,
            "individuals",
            "legacy-individual",
            "Imported individual claim",
            string(&row, "display_name"),
            Kind::Person,
        )?;
        // Never conflate accounts by nickname, even if an individual has
        // several linked accounts on the same platform.
        if member.people.len() == 1 {
            item.actor = member.people.keys().next().map(actor);
        }
        out.entries
            .push(entry(item, member.origins.into_values().collect()));
    }
    Ok(())
}

fn profile(item: &mut Material) {
    let data = &item.metadata;
    let mut names = Vec::new();
    let mut push = |value: &str| {
        let value = value.trim();
        if !value.is_empty() && !names.iter().any(|name| name == value) {
            names.push(value.to_owned());
        }
    };
    if item.category == "legacy-person" {
        push(string(data, "person_name"));
        push(string(data, "user_nickname"));
        let card = string(data, "group_cardname").trim();
        if card.starts_with(['[', '{']) {
            let cards = crate::bundle::parsed(&data["group_cardname"]);
            for value in cards
                .as_object()
                .into_iter()
                .flat_map(|m| m.values())
                .chain(cards.as_array().into_iter().flatten())
            {
                if let Some(name) = value.as_str() {
                    push(name);
                } else {
                    push(string(value, "group_cardname"));
                }
            }
        } else {
            push(card);
        }
    } else {
        push(string(data, "display_name"));
        for source in crate::bundle::rows(data, "profile_sources_json") {
            push(string(source, "display_name"));
        }
    }
    if names.is_empty() && item.category == "legacy-person" {
        if let Some(id) = room_name(string(data, "user_id")) {
            names.push(id);
        }
    }
    if let Some(first) = names.first() {
        item.title = first.clone();
        item.text = names.join(" · ");
        item.status = Status::Active;
    }
}

fn term(item: &mut Material) {
    let word = string(&item.metadata, "content").trim();
    let meaning = string(&item.metadata, "meaning").trim();
    if word.is_empty() {
        item.status = Status::Frozen;
        return;
    }
    item.title = word.into();
    if item.status == Status::Inactive
        || item.metadata["archived"] == true
        || item.metadata["archived"] == 1
        || item.metadata["is_jargon"] == false
        || item.metadata["is_jargon"] == 0
    {
        item.status = Status::Inactive;
        return;
    }
    if meaning.is_empty() {
        // A word alone is a remembered occurrence, never a definition.
        item.category = "legacy-jargon-candidate".into();
        item.projection = Some(Kind::Memory);
        item.text = word.into();
    } else {
        item.text = meaning.into();
    }
    item.status = Status::Active;
}

fn foreign_evidence(entries: &[Entry]) -> BTreeSet<usize> {
    let messages: std::collections::HashMap<_, _> = entries
        .iter()
        .filter_map(|row| {
            let [origin] = row.origins.as_slice() else {
                return None;
            };
            (row.item.category == "legacy-message" && row.unresolved.is_empty())
                .then_some((row.item.key.as_str(), origin.key.as_str()))
        })
        .collect();
    entries
        .iter()
        .enumerate()
        .filter_map(|(i, row)| {
            let [origin] = row.origins.as_slice() else {
                return None;
            };
            (row.item.category == "legacy-jargon"
                && row
                    .item
                    .parents
                    .iter()
                    .any(|id| messages.get(id.as_str()).copied() != Some(&origin.key)))
            .then_some(i)
        })
        .collect()
}

impl Intake {
    /// Make learned records usable for chat. A shared definition retains
    /// provenance without copying its source lines or authorizing their use.
    /// Source messages always require an unambiguous original chat route.
    #[must_use]
    pub fn for_chat_import(mut self) -> Self {
        let external = foreign_evidence(&self.entries);
        let mut seen = BTreeMap::new();
        for (i, row) in self.entries.iter_mut().enumerate() {
            let item = &mut row.item;
            if item.metadata["source_path"] != DATABASE
                || item.metadata["upstream_copy"].is_object()
                || item.metadata["life_knowledge"] == true
                || !row
                    .unresolved
                    .iter()
                    .all(|r| r == "unresolved_contributing_session")
                || item.status == Status::Deleted
                || item.status == Status::Inactive && item.category != "legacy-jargon"
            {
                continue;
            }
            let mut shared = row.origins.len() != 1 || !row.unresolved.is_empty();
            match item.category.as_str() {
                "legacy-expression" => {
                    let situation = string(&item.metadata, "situation").trim();
                    if !situation.is_empty() {
                        item.title = situation.to_owned();
                    }
                    if !item.text.trim().is_empty() {
                        item.status = Status::Active;
                    }
                }
                "legacy-person" | "legacy-individual" => profile(item),
                "legacy-jargon" => {
                    shared |= external.contains(&i)
                        || matches!(
                            string(&item.metadata, "scope_kind"),
                            "group" | "global" | "baseline"
                        )
                        || item.metadata["is_global"] == 1
                        || item.metadata["is_global"] == true;
                    term(item);
                }
                _ => continue,
            }
            // Separate source owners may use the same word or the same name.
            // Only collapse identical learned entries within one source scope.
            if item.status.available()
                && matches!(
                    item.projection,
                    Some(Kind::Jargon | Kind::Expression | Kind::Memory)
                )
            {
                let digest = sha(&serde_json::to_vec(&(
                    &item.category,
                    &item.title,
                    &item.text,
                    &item.metadata["session_id"],
                    &item.metadata["scope_kind"],
                    &item.metadata["scope_id"],
                    &item.metadata["is_global"],
                    &row.origins,
                    &item.parents,
                ))
                .expect("serializable source identity"));
                if let Some(original) = seen.get(&digest) {
                    item.status = Status::Inactive;
                    item.metadata["duplicate_of"] = json!(original);
                } else {
                    seen.insert(digest, item.key.clone());
                }
            }
            if shared {
                item.metadata["life_knowledge"] = json!(true);
                item.metadata["source_origins"] = json!(row.origins);
                item.metadata["source_keys"] = json!(std::mem::take(&mut item.parents));
                row.origins = vec![Origin {
                    key: LIBRARY.into(),
                    audience: Some(Audience::Group),
                }];
                row.unresolved.clear();
            }
        }
        self
    }
}
