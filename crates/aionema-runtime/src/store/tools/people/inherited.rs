//! A topic lookup searches admitted catalog projections in this Life. It
//! never opens the archive, resolves a person or joins accounts by name.
use super::*;
use crate::Learned;
use aionema_life::Scope;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Kind {
    Message,
    Expression,
    Definition,
    CandidateTerm,
    ProfileNote,
}

struct Read<'a> {
    subject: &'a Subject,
    question: &'a Event,
    allowed: HashSet<&'a Scope>,
    blocked: HashSet<&'a str>,
}

impl<'a> Read<'a> {
    fn new(subject: &'a Subject, question: &'a Event, at: i64) -> Option<Self> {
        if !subject.library.settings().memory.use_catalog
            || !subject.retrieve_for(question)
            || !personality::ordinary_message(question)
            || !subject.grant(&question.scope).is_some_and(|g| g.can_send)
        {
            return None;
        }
        let allowed = subject
            .grants()
            .iter()
            .filter(|g| {
                g.can_send
                    && g.scope != question.scope
                    && subject.knowledge_mode(&g.scope) == Mode::Autonomous
            })
            .map(|g| &g.scope)
            .collect();
        // Build exclusions once. Repeating withdrawn() for each candidate
        // would scan the entire event log for every matching message.
        let social = &subject.social;
        let mut blocked: HashSet<_> = subject
            .events
            .values()
            .filter_map(|e| match &e.kind {
                EventKind::Withdraw { question } => Some(question.as_str()),
                _ => None,
            })
            .collect();
        blocked.extend(
            social
                .holds
                .keys()
                .chain(social.superseded.keys())
                .map(String::as_str),
        );
        blocked.extend(
            social
                .permissions
                .iter()
                .filter(|p| {
                    p.target == question.scope
                        && p.purpose == Purpose::Answer
                        && (!p.allowed || p.expires_at <= at)
                })
                .map(|p| p.source.as_str()),
        );
        // Edits retain their original evidence. Never resurface that old
        // projection through a historical search or a dependent definition.
        blocked.extend(
            subject
                .library
                .versions()
                .filter(|v| v.basis == LearningBasis::ResearchEdit)
                .filter_map(|v| v.evidence.first().map(String::as_str)),
        );
        (!blocked.contains(question.id.as_str())).then_some(Self {
            subject,
            question,
            allowed,
            blocked,
        })
    }

    fn source(&self, item: &Learned) -> Option<(&'a Event, Kind)> {
        let settings = self.subject.library.settings();
        let (source, parents) = item.evidence.split_first()?;
        if item.basis != LearningBasis::Inherited
            || !self.allowed.contains(&item.scope)
            || !settings.category(item.kind).use_catalog
            || item.media.is_some()
            || self.blocked.contains(source.as_str())
            || parents.iter().any(|id| {
                self.blocked.contains(id.as_str())
                    || self.subject.event(id).is_none_or(|e| e.scope != item.scope)
            })
        {
            return None;
        }
        let event = self
            .subject
            .event(source)
            .filter(|e| e.scope == item.scope)?;
        let EventKind::Inherited { category, .. } = &event.kind else {
            return None;
        };
        let kind = match (category.as_str(), item.kind) {
            ("legacy-message", LearnedKind::Memory) => Kind::Message,
            ("legacy-expression", LearnedKind::Expression) => Kind::Expression,
            ("legacy-jargon", LearnedKind::Jargon) => Kind::Definition,
            ("legacy-person" | "legacy-individual", LearnedKind::Person) => Kind::ProfileNote,
            ("legacy-jargon-candidate", LearnedKind::Memory) if settings.jargon.use_catalog => {
                Kind::CandidateTerm
            }
            _ => return None,
        };
        Some((event, kind))
    }

    fn permit(&self, item: &Learned, event: &Event, expires_at: i64) -> Option<Use> {
        Some(Use {
            member_anchor: None,
            member_predicate: None,
            member_digest: Some(archive::digest(&(item, &event.kind)).ok()?),
            request: self.question.id.clone(),
            source: event.id.clone(),
            version: item.version,
            target: self.question.scope.clone(),
            purpose: Purpose::Answer,
            expires_at,
            decision: Decision::Use,
            reason: "inherited_recall".into(),
            mode: Mode::Autonomous,
            evidence: item.evidence.clone(),
        })
    }
}

pub(super) fn current(subject: &Subject, q: &Event, items: &[Use], at: i64) -> bool {
    let Some(read) = Read::new(subject, q, at) else {
        return false;
    };
    items.iter().all(|permit| {
        if at >= permit.expires_at {
            return false;
        }
        let Some(item) = subject
            .library
            .versions()
            .find(|v| v.evidence.first() == Some(&permit.source))
        else {
            return false;
        };
        let Some((event, _)) = read.source(item) else {
            return false;
        };
        read.permit(item, event, permit.expires_at).as_ref() == Some(permit)
    })
}

// Rank by literal label and phrase matches first. Character pairs also
// work across punctuation and in scripts without spaces. Count each pair
// only once so repetitive text cannot inflate its relevance.
struct Topic {
    phrase: String,
    pairs: BTreeSet<(char, char)>,
}

impl Topic {
    fn new(query: &str) -> Self {
        let phrase = query.trim().to_lowercase();
        let pairs = terms(&phrase);
        Self { phrase, pairs }
    }

    fn rank(&self, label: &str, detail: &str) -> Option<(usize, usize)> {
        let title = label.to_lowercase();
        let exact = self.pairs.len() + 1;
        if title == self.phrase {
            return Some((exact + 2, 0));
        }
        if let Some(pos) = title.find(&self.phrase) {
            return Some((exact + 1, pos));
        }
        if title.chars().nth(1).is_some() && self.phrase.contains(&title) {
            return Some((exact, 0));
        }
        let body = detail.to_lowercase();
        if let Some(pos) = body.find(&self.phrase) {
            return Some((exact, label.len() + pos));
        }
        let mut matched = HashSet::new();
        let mut focus = None;
        for (offset, field) in [(0, &title), (label.len(), &body)] {
            for ((pos, a), b) in field.char_indices().zip(field.chars().skip(1)) {
                if self.pairs.contains(&(a, b)) && matched.insert((a, b)) {
                    focus.get_or_insert(offset + pos);
                }
            }
        }
        let count = matched.len();
        // One shared pair, or a few stray characters from a long question,
        // are insufficient grounds for returning another chat's text.
        (count >= 2 && count * 2 >= self.pairs.len()).then_some((count, focus.unwrap_or(0)))
    }
}

struct Hit<'a> {
    rank: (usize, i64),
    source: &'a Event,
    kind: Kind,
    item: &'a Learned,
    label: &'a str,
    focus: usize,
}

pub(super) fn search(
    subject: &Subject,
    q: &Event,
    query: &MemoryQuery,
    before: usize,
    at: i64,
    expires: i64,
) -> std::result::Result<Vec<(Excerpt, Use)>, ToolStatus> {
    let topic = Topic::new(query.query.as_deref().ok_or(ToolStatus::Invalid)?);
    let Some(mut read) = Read::new(subject, q, at) else {
        return Ok(vec![]);
    };
    // The source date and the time this Life acquired a record may differ.
    // Restrict explicit historical requests and exclude later imports.
    let cutoff = query.known_at_ms.map_or(before, |t| {
        subject.trace[..before].partition_point(|row| row.at <= t)
    });
    read.blocked.extend(
        subject.trace[cutoff..]
            .iter()
            .filter(|row| row.stage == Stage::Imported)
            .map(|row| row.event.as_str()),
    );

    let mut ranked: Vec<Hit> = Vec::new();
    for item in subject.library.versions() {
        if query
            .origin
            .as_ref()
            .is_some_and(|a| *a != item.scope.audience)
            || query.from_ms.is_some_and(|t| item.at < t)
            || query.until_ms.is_some_and(|t| item.at >= t)
        {
            continue;
        }
        let Some((source, kind)) = read.source(item) else {
            continue;
        };
        // A generic message title isn't searchable evidence.
        let label = if kind == Kind::Message {
            ""
        } else {
            item.label.as_str()
        };
        let Some((score, focus)) = topic.rank(label, &item.detail) else {
            continue;
        };
        let rank = (score, item.at);
        let pos = ranked.partition_point(|hit| hit.rank > rank);
        if pos < query.limit {
            ranked.insert(
                pos,
                Hit {
                    rank,
                    source,
                    kind,
                    item,
                    label,
                    focus,
                },
            );
            ranked.truncate(query.limit);
        }
    }
    ranked
        .into_iter()
        .map(|hit| {
            let permit = read
                .permit(hit.item, hit.source, expires)
                .ok_or(ToolStatus::Invalid)?;
            let text = if hit.label.is_empty() || hit.label == hit.item.detail {
                Cow::Borrowed(hit.item.detail.as_str())
            } else {
                Cow::Owned(format!("{} · {}", hit.label, hit.item.detail))
            };
            let mut excerpt =
                Excerpt::new(&hit.source.scope.audience, hit.item.at, &text, hit.focus);
            excerpt.kind = Some(hit.kind);
            Ok((excerpt, permit))
        })
        .collect()
}

#[test]
fn topic_overlap_handles_unsegmented_text_and_bounds_the_visible_excerpt() {
    let query = Topic::new("观星台夜间开放");
    let text = format!(
        "{}观星台调整夜间开放安排。{}",
        "云".repeat(600),
        "风".repeat(600)
    );
    let (partial, focus) = query.rank("", &text).unwrap();
    assert!(partial < query.rank("观星台夜间开放", "正常").unwrap().0);
    let excerpt = Excerpt::new(&Audience::Group, 1, &text, focus);
    assert!(excerpt.truncated && excerpt.text.len() <= EXCERPT_BYTES);
    assert!(excerpt.text.contains("观星台调整夜间开放安排"));
    assert!(query.rank("", &"开放".repeat(500)).is_none());
    assert!(Topic::new("你还记得星灯吗").rank("星灯", "旧称").is_some());
}
