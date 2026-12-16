//! Resolve quotes in ledger order. Use the current source boundaries even
//! when the observation cut-off is in the past.
use super::*;
mod topics;

const REVIEW_LINES: usize = 50;

struct Line<'a> {
    event: &'a Event,
    at: i64,
    answer: Option<&'a Choice>,
    usable: bool,
    explicit_quote: bool,
    parent: Option<usize>,
    // A planning hint never joins the platform's explicit reply tree.
    inferred_parent: Option<usize>,
    topic: Option<&'a TopicView>,
    root: usize,
    partial: bool,
}

/// The index borrows the ledger. Only the selected lines need a copy of the
/// text and attachments. A parent always has a smaller index than its child.
pub(crate) struct Transcript<'a> {
    history_limit: usize,
    subject: &'a Subject,
    lines: Vec<Line<'a>>,
    positions: BTreeMap<(&'a str, bool), usize>,
    sources: BTreeSet<&'a str>,
    outputs: BTreeMap<&'a str, &'a MediaRef>,
}

impl<'a> Transcript<'a> {
    pub(crate) fn new(subject: &'a Subject, scope: &Scope, before: Option<&str>) -> Self {
        Self::build(subject, scope, before, false)
    }

    /// The command history window admits native messages received while
    /// active. Its stricter ancestry checks do not change the operator view.
    pub(crate) fn for_plugin(subject: &'a Subject, scope: &Scope, before: Option<&str>) -> Self {
        Self::build(subject, scope, before, true)
    }

    fn build(subject: &'a Subject, scope: &Scope, before: Option<&str>, plugin: bool) -> Self {
        let withdrawn: BTreeSet<_> = subject
            .events
            .values()
            .filter_map(|e| match &e.kind {
                EventKind::Withdraw { question } => Some(question.as_str()),
                _ => None,
            })
            .collect();
        let shared: BTreeSet<_> = subject
            .social
            .uses
            .iter()
            .filter(|u| u.decision.permits())
            .map(|u| u.request.as_str())
            .collect();
        let mut view = Self {
            history_limit: subject.history_limit(scope),
            subject,
            lines: Vec::new(),
            positions: BTreeMap::new(),
            sources: BTreeSet::new(),
            outputs: BTreeMap::new(),
        };
        let mut replies = BTreeMap::new();
        let mut tools = BTreeMap::new();
        let mut personality = BTreeMap::new();
        for row in &subject.trace {
            if before == Some(&row.event) && row.stage == Stage::Observed {
                break;
            }
            let Some(e) = subject.event(&row.event) else {
                continue;
            };
            let id = e.id.as_str();
            if withdrawn.contains(id) {
                continue;
            }
            if let Some(version) = row.personality_version.filter(|_| {
                row.stage == Stage::Observed
                    && !subject.social.holds.contains_key(id)
                    && !subject.social.superseded.contains_key(id)
            }) {
                personality.insert(id, version);
            }
            if e.scope != *scope {
                continue;
            }
            match &row.stage {
                Stage::Observed | Stage::Imported => {
                    let mut usable = !subject.social.holds.contains_key(id)
                        && !subject.social.superseded.contains_key(id);
                    if plugin {
                        usable &= row.stage == Stage::Observed
                            && row.reviewed
                            && !row.receive_only
                            && matches!(e.kind, EventKind::Message { .. })
                            && !e.text.trim_start().starts_with('/');
                    }
                    if let EventKind::Initiative { anchor, .. } = &e.kind {
                        usable &= view.find(anchor, false).is_some();
                        // The timer is not an extra personality observation.
                        if let Some(version) = personality.get(anchor.as_str()).copied() {
                            personality.insert(id, version);
                        }
                    }
                    if let EventKind::Message { reply_to, .. } = &e.kind {
                        usable &= store::personality::ordinary_message(e);
                        let mut parent = None;
                        // A correction supersedes the old text. Never follow
                        // its quote back to that text.
                        if let Some((target, answer)) = reply_to
                            .as_ref()
                            .and_then(|link| link.event.as_deref().map(|id| (id, link.to_subject)))
                            .filter(|(target, _)| {
                                subject.social.superseded.get(*target) != Some(&e.id)
                            })
                        {
                            parent = view.positions.get(&(target, answer)).copied();
                            usable &= (!plugin || parent.is_some())
                                && !withdrawn.contains(target)
                                && !subject.social.holds.contains_key(target)
                                && !subject.social.superseded.contains_key(target)
                                && parent.is_none_or(|i| view.lines[i].usable);
                        }
                        if plugin && reply_to.as_ref().is_some_and(|r| r.event.is_none()) {
                            usable = false;
                        }
                        view.push(e, row.at, None, usable, parent, reply_to.is_some());
                    }
                    if usable {
                        view.sources.insert(id);
                    }
                }
                Stage::ToolCall {
                    plugin: Some(plugin),
                    status: crate::ToolStatus::Requested,
                    ..
                } => {
                    tools.insert(id, plugin.as_str());
                }
                Stage::Decision { choice, .. }
                    if choice.message().is_some() || row.topic.is_some() =>
                {
                    // A revoked parent can make a later participant's words
                    // unquotable without revoking that separate experience.
                    // Only the state-only suffix can use this exception.
                    let usable = view.sources.contains(id)
                        && !row.outdated()
                        && subject.preference_dependencies_current(row)
                        && !shared.contains(id)
                        && row
                            .picture_evidence
                            .iter()
                            .all(|p| view.has_source(&p.event))
                        && row.evidence.iter().enumerate().all(|(index, source)| {
                            view.has_source(source)
                                || tools.get(id).is_some_and(|plugin| {
                                    store::plugins::tool_source(subject, scope, source, plugin)
                                })
                                || subject
                                    .persona
                                    .as_ref()
                                    .is_some_and(|(key, _)| key == source)
                                || (row.context_evidence_count.is_some_and(|n| index >= n)
                                    && personality.get(id).is_some_and(|version| {
                                        personality.get(source.as_str()) == Some(version)
                                    }))
                        })
                        && row
                            .reply_evidence
                            .iter()
                            .all(|id| view.find(id, true).is_some());
                    if usable && row.topic.is_some() {
                        view.restore_topic(row);
                    }
                    if choice.message().is_some() {
                        if let Some(media) = &row.plugin_image {
                            view.outputs.insert(id, media);
                        }
                        replies.insert(id, (choice, usable, &row.target));
                    }
                }
                Stage::Receipt(Receipt::Delivered(_)) => {
                    if let Some((choice, usable, target)) = replies.remove(id) {
                        let parent = match &e.kind {
                            EventKind::Initiative {
                                anchor,
                                reason: InitiativeKind::FollowUp | InitiativeKind::Commitment,
                                ..
                            } => view.positions.get(&(anchor.as_str(), false)).copied(),
                            EventKind::Initiative { .. } => None,
                            EventKind::Message { .. } => match target {
                                ReplyTarget::Default => view.positions.get(&(id, false)).copied(),
                                ReplyTarget::None => None,
                                ReplyTarget::Line(line) => {
                                    view.find(&line.event, line.from_subject)
                                }
                            },
                            _ => continue,
                        };
                        let explicit = matches!(target, ReplyTarget::Line(_));
                        let usable = usable && (!explicit || parent.is_some());
                        view.push(e, row.at, Some(choice), usable, parent, explicit);
                    }
                }
                _ => {}
            }
        }
        view
    }

    fn push(
        &mut self,
        event: &'a Event,
        at: i64,
        answer: Option<&'a Choice>,
        usable: bool,
        parent: Option<usize>,
        quoted: bool,
    ) {
        let index = self.lines.len();
        self.positions.insert((&event.id, answer.is_some()), index);
        self.lines.push(Line {
            event,
            at,
            answer,
            usable,
            explicit_quote: quoted,
            parent,
            inferred_parent: None,
            topic: None,
            root: parent.map_or(index, |i| self.lines[i].root),
            partial: parent.map_or(quoted, |i| self.lines[i].partial),
        });
    }

    fn find(&self, id: &str, from_subject: bool) -> Option<usize> {
        self.positions
            .get(&(id, from_subject))
            .copied()
            .filter(|i| self.lines[*i].usable)
    }

    // Revalidate the actual side of every candidate, not just its event id.
    // Losing an alternative must not turn an ambiguous choice into a match.
    fn restore_topic(&mut self, row: &'a Trace) {
        let Some(index) = self.find(&row.event, false) else {
            return;
        };
        let Some((topic, offered)) = row.topic.as_ref().zip(row.offered_topics.as_ref()) else {
            return;
        };
        if row.outdated()
            || self.lines[index].parent.is_some()
            || self.lines[index].partial
            || !offered.well_formed()
            || !topic.permitted_by(offered)
            || !offered.candidates.iter().all(|candidate| {
                let anchor = &candidate.anchor;
                self.find(&anchor.event, anchor.from_subject)
                    .is_some_and(|i| i < index)
            })
        {
            return;
        }
        if topic.resolution == TopicResolution::Selected {
            let anchor = &topic.candidates[0].anchor;
            self.lines[index].inferred_parent = self.find(&anchor.event, anchor.from_subject);
        }
        self.lines[index].topic = Some(topic);
    }

    pub(crate) fn recent_text(&self) -> impl Iterator<Item = (LineRef, i64, &str)> {
        self.lines
            .iter()
            .rev()
            .filter(|row| row.usable)
            .filter_map(|row| {
                let text = match row.answer {
                    Some(choice) => choice.message()?,
                    None => &row.event.text,
                };
                (!text.trim().is_empty()).then(|| {
                    (
                        LineRef {
                            event: row.event.id.clone(),
                            from_subject: row.answer.is_some(),
                        },
                        row.at,
                        text,
                    )
                })
            })
    }

    pub(crate) fn contains(&self, anchor: &LineRef) -> bool {
        self.find(&anchor.event, anchor.from_subject).is_some()
    }

    pub(crate) fn has_source(&self, id: &str) -> bool {
        self.sources.contains(id)
    }

    pub(crate) fn quotable_answers(&self) -> BTreeSet<&'a str> {
        self.lines
            .iter()
            .filter(|row| row.usable && row.answer.is_some())
            .map(|row| row.event.id.as_str())
            .collect()
    }

    /// State dependencies are kept for erasure. Only actual context sources
    /// and the images attached at settlement belong in the operator's list.
    pub(crate) fn display_sources(&self, decision: &Trace) -> Vec<&'a Event> {
        let count = decision
            .context_evidence_count
            .unwrap_or(decision.evidence.len());
        let mut displayed = BTreeSet::new();
        decision
            .evidence
            .iter()
            .take(count)
            .chain(decision.picture_evidence.iter().map(|p| &p.event))
            .filter(|id| self.has_source(id) && displayed.insert(*id))
            .filter_map(|id| self.subject.event(id))
            .collect()
    }

    pub(super) fn speakers(&self) -> impl Iterator<Item = (&Event, &str)> {
        self.lines
            .iter()
            .filter(|row| row.usable && row.answer.is_none())
            .filter_map(|row| match &row.event.kind {
                EventKind::Message { display, .. } => Some((row.event, display.as_str())),
                _ => None,
            })
    }

    pub(crate) fn permits_item(&self, item: &Learned, question: &Event) -> bool {
        item.evidence.iter().all(|id| {
            if id == &question.id {
                return !self.subject.social.holds.contains_key(id)
                    && !self.subject.social.superseded.contains_key(id);
            }
            self.has_source(id)
        })
    }

    fn line(&self, index: usize, selected: Option<&BTreeSet<usize>>) -> DialogueLine {
        let row = &self.lines[index];
        let event = row.event;
        let (speaker, display, text, media) = match row.answer {
            None => {
                let EventKind::Message { display, media, .. } = &event.kind else {
                    unreachable!()
                };
                (
                    event.speaker.clone(),
                    display.clone(),
                    event.text.as_str(),
                    media.clone(),
                )
            }
            Some(choice) => {
                let media = match choice {
                    Choice::Reply(_) => self.outputs.get(event.id.as_str()).map(|m| (*m).clone()),
                    Choice::Sticker { digest, .. } => self
                        .subject
                        .library
                        .all(&event.scope)
                        .into_iter()
                        .filter_map(|item| item.media.as_ref())
                        .find(|m| m.digest == *digest)
                        .cloned(),
                    _ => None,
                };
                (
                    self.subject.birth.life_id.to_string(),
                    self.subject.birth.profile.name.clone(),
                    choice.message().expect("delivered answer"),
                    media,
                )
            }
        };
        let reply_to = row
            .parent
            .filter(|p| {
                row.usable
                    && (row.explicit_quote || matches!(event.kind, EventKind::Initiative { .. }))
                    && selected.is_none_or(|s| s.contains(p))
            })
            .map(|i| LineRef {
                event: self.lines[i].event.id.clone(),
                from_subject: self.lines[i].answer.is_some(),
            });
        DialogueLine {
            interaction: match &event.kind {
                EventKind::Message { interaction, .. } if row.answer.is_none() => {
                    interaction.clone()
                }
                _ => None,
            },
            event: event.id.clone(),
            // Context and thread windows have their own bounded evidence.
            topic: None,
            initiative: match event.kind {
                EventKind::Initiative { reason, .. } => Some(reason),
                _ => None,
            },
            scope: event.scope.clone(),
            speaker,
            display,
            at: row.at,
            from_subject: row.answer.is_some(),
            quote_unavailable: !row.usable,
            text: text.into(),
            media,
            reply_to,
        }
    }

    pub(super) fn all(&self, operator: bool) -> Vec<DialogueLine> {
        self.lines
            .iter()
            .enumerate()
            .filter(|(_, row)| operator || row.usable)
            .map(|(i, row)| {
                let mut line = self.line(i, None);
                if operator {
                    line.topic = row.topic.cloned();
                }
                line
            })
            .collect()
    }

    fn window(&self, anchor: Option<usize>, limit: usize) -> (Vec<DialogueLine>, bool) {
        // Keep the nearest uninterrupted ancestry first. Fill any spare
        // places with the latest same-root branches, then restore trace order.
        let mut selected = BTreeSet::new();
        let mut cursor = anchor;
        while let Some(i) = cursor {
            if selected.len() == limit {
                break;
            }
            selected.insert(i);
            cursor = self.lines[i].parent;
        }
        let mut truncated = false;
        for (i, row) in self.lines.iter().enumerate().rev() {
            if !row.usable || anchor.is_some_and(|a| self.lines[a].root != row.root) {
                continue;
            }
            selected.insert(i);
            if selected.len() > limit {
                selected.remove(&i);
                truncated = true;
                break;
            }
        }
        (
            selected
                .iter()
                .map(|&i| self.line(i, Some(&selected)))
                .collect(),
            truncated,
        )
    }

    pub(crate) fn review(&self, anchor: &LineRef) -> Option<ReplyThread> {
        let index = self.find(&anchor.event, anchor.from_subject)?;
        let (lines, truncated) = self.window(Some(index), REVIEW_LINES);
        Some(ReplyThread {
            anchor: anchor.clone(),
            lines,
            truncated,
        })
    }

    pub(crate) fn context(
        &self,
        reply_to: Option<&ReplyRef>,
    ) -> (Vec<DialogueLine>, Option<DialogueLine>, Option<ThreadView>) {
        if self.history_limit == 0 {
            return (
                vec![],
                None,
                reply_to.map(|_| ThreadView {
                    resolution: "unavailable".into(),
                    truncated: true,
                }),
            );
        }
        let Some(link) = reply_to else {
            return (self.window(None, self.history_limit).0, None, None);
        };
        let Some(index) = link
            .event
            .as_ref()
            .and_then(|id| self.find(id, link.to_subject))
        else {
            return (
                Vec::new(),
                None,
                Some(ThreadView {
                    resolution: "unavailable".into(),
                    truncated: false,
                }),
            );
        };
        let (history, truncated) = self.window(Some(index), self.history_limit);
        let referenced = history
            .iter()
            .find(|line| {
                line.event == self.lines[index].event.id && line.from_subject == link.to_subject
            })
            .cloned();
        let resolution = if self.lines[index].partial {
            "partial"
        } else {
            "linked"
        };
        (
            history,
            referenced,
            Some(ThreadView {
                resolution: resolution.into(),
                truncated,
            }),
        )
    }

    pub(crate) fn turn_context(
        &self,
        question: &Event,
        reply_to: Option<&ReplyRef>,
    ) -> (
        Vec<DialogueLine>,
        Option<DialogueLine>,
        Option<ThreadView>,
        Option<TopicView>,
    ) {
        if reply_to.is_none()
            && question.scope.audience == aionema_life::Audience::Group
            && store::personality::ordinary_message(question)
            && !self.subject.social.holds.contains_key(&question.id)
            && !self.subject.social.superseded.contains_key(&question.id)
        {
            if let Some((history, topic)) = self.topic_choices() {
                return (history, None, None, Some(topic));
            }
        }
        let (history, referenced, thread) = self.context(reply_to);
        (history, referenced, thread, None)
    }
}
