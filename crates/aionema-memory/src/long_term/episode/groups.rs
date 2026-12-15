use super::*;

struct Group {
    title: String,
    goal: Option<String>,
    members: BTreeSet<usize>,
    resumed: BTreeSet<usize>,
    key: RecordRef,
}

fn closed(row: &Row<'_>, settings: Settings, at: i64) -> Option<i64> {
    let last = row.member.known.from;
    if row.cues.outcome {
        return Some(last);
    }
    last.checked_add(settings.idle_ms).filter(|end| *end <= at)
}

fn shared_context(a: &Row<'_>, b: &Row<'_>) -> bool {
    let overlap = |a: &[String], b: &[String]| a.iter().any(|id| b.contains(id));
    a.cues.goal.is_some() && a.cues.goal == b.cues.goal
        || a.cues.place.is_some() && a.cues.place == b.cues.place
        || overlap(&a.cues.entities, &b.cues.entities)
        || overlap(&a.member.participants, &b.member.participants)
}

#[derive(Default)]
struct Index {
    groups: Vec<Group>,
    by_topic: BTreeMap<String, Vec<usize>>,
    by_source: BTreeMap<RecordRef, Vec<usize>>,
    by_event: BTreeMap<String, Vec<usize>>,
}

impl Index {
    fn group(&mut self, row: &Row<'_>, title: &str, ordinal: usize, revision: u64) -> usize {
        let index = self.groups.len();
        self.groups.push(Group {
            title: title.into(),
            goal: row.cues.goal.clone(),
            members: BTreeSet::new(),
            resumed: BTreeSet::new(),
            key: RecordRef {
                id: format!("episode/{ordinal}/{}", row.record.key.id),
                version: revision,
            },
        });
        self.by_topic
            .entry(title.to_lowercase())
            .or_default()
            .push(index);
        index
    }

    /// Retain the earliest anchor. References to either prior group now
    /// address the merged experience. Unavailable anchors never create edges.
    fn merge(&mut self, ids: &BTreeSet<usize>) -> Option<usize> {
        let &first = ids.first()?;
        for &id in ids.iter().skip(1) {
            let (left, right) = self.groups.split_at_mut(id);
            let kept = &mut left[first];
            let old = &mut right[0];
            kept.members.append(&mut old.members);
            kept.resumed.append(&mut old.resumed);
            if kept.goal != old.goal {
                kept.goal = None;
            }
        }
        if ids.len() > 1 {
            for refs in self
                .by_source
                .values_mut()
                .chain(self.by_event.values_mut())
                .chain(self.by_topic.values_mut())
            {
                for id in refs.iter_mut() {
                    if ids.contains(id) {
                        *id = first;
                    }
                }
                refs.sort_unstable();
                refs.dedup();
            }
        }
        Some(first)
    }

    fn attach(&mut self, rows: &[Row<'_>], index: usize, settings: Settings) {
        let row = &rows[index];
        let now = row.member.known.from;
        let cue = &row.cues;
        let mut group_ids = BTreeSet::new();
        if !cue.split {
            let merge: BTreeSet<_> = cue
                .merge
                .iter()
                .filter_map(|r| self.by_source.get(r))
                .flatten()
                .copied()
                .collect();
            group_ids.extend(self.merge(&merge));
            for anchor in cue.reply_to.iter().chain(&cue.continues) {
                if let Some(ids) = self.by_source.get(anchor) {
                    group_ids.extend(ids);
                }
            }
            // Decision and receipt directions often share an incoming event.
            // Ignore dependencies in a multi-source memory when linking turns.
            if row.member.action.personal() {
                for e in &row.member.evidence {
                    if matches!(e.direction, Direction::Decision | Direction::Delivery) {
                        if let Some(ids) = self.by_event.get(&e.event) {
                            group_ids.extend(ids);
                        }
                    }
                }
            }
        }
        let mut topics: Vec<&str> = cue
            .topics
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect();
        if topics.is_empty() && group_ids.is_empty() {
            let fallback = cue
                .goal
                .as_deref()
                .or_else(|| cue.entities.first().map(String::as_str))
                .unwrap_or_else(|| {
                    if row.member.action.personal() {
                        ""
                    } else {
                        row.record.title.trim()
                    }
                });
            topics.push(fallback);
        }
        let mut seen = BTreeSet::new();
        for (ordinal, topic) in topics.into_iter().enumerate() {
            let label = topic.to_lowercase();
            if !seen.insert(label.clone()) {
                continue;
            }
            let candidates = self.by_topic.get(&label).into_iter().flatten();
            let found = candidates.rev().copied().find(|&id| {
                if cue.split || label.is_empty() {
                    return false;
                }
                if group_ids.contains(&id) {
                    return true;
                }
                let group = &self.groups[id];
                let Some(&last) = group.members.last() else {
                    return false;
                };
                let recent = closed(&rows[last], settings, now).is_none();
                let compatible =
                    cue.goal.is_none() || group.goal.is_none() || cue.goal == group.goal;
                compatible && (recent || cue.outcome) && shared_context(&rows[last], row)
            });
            let id = found.unwrap_or_else(|| self.group(row, topic, ordinal, settings.revision));
            group_ids.insert(id);
        }
        for &id in &group_ids {
            let group = &mut self.groups[id];
            if group
                .members
                .last()
                .is_some_and(|&last| closed(&rows[last], settings, now).is_some())
            {
                group.resumed.insert(index);
            }
            group.members.insert(index);
            if group.goal.is_none() {
                group.goal = cue.goal.clone();
            }
        }
        self.by_source
            .insert(row.record.key.clone(), group_ids.iter().copied().collect());
        for e in &row.member.evidence {
            let relevant = match row.member.action {
                Action::Observed | Action::Reported => e.direction == Direction::Incoming,
                Action::Delivered | Action::DeliveryFailed => e.direction == Direction::Delivery,
                Action::Corrected => e.direction == Direction::Revision,
                _ => e.direction == Direction::Decision,
            };
            if relevant {
                let ids = self.by_event.entry(e.event.clone()).or_default();
                ids.extend(&group_ids);
                ids.sort_unstable();
                ids.dedup();
            }
        }
    }
}

struct Plan {
    key: RecordRef,
    parent: Option<RecordRef>,
    level: Level,
    title: String,
    members: BTreeSet<usize>,
    resumed: BTreeSet<usize>,
}

impl Plan {
    fn finish(
        self,
        rows: &[Row<'_>],
        now: i64,
        settings: Settings,
    ) -> Result<Episode, MemoryError> {
        let ids: Vec<_> = self.members.into_iter().collect();
        let first = &rows[ids[0]];
        let last = &rows[*ids.last().unwrap()];
        let title = if self.title.trim().is_empty() {
            "Experience".into()
        } else {
            self.title
        };
        let (record, milestones) = project(rows, &ids, self.key, MemoryKind::Episodic, title)?;
        let shared = ids
            .iter()
            .any(|&i| matches!(rows[i].member.action, Action::Observed | Action::Reported))
            && ids
                .iter()
                .any(|&i| rows[i].member.action == Action::Delivered);
        Ok(Episode {
            record,
            milestones,
            level: self.level,
            parent: self.parent,
            opened_at: first.member.known.from,
            last_at: last.member.known.from,
            closed_at: closed(last, settings, now),
            shared,
            members: ids.iter().map(|&i| rows[i].member.clone()).collect(),
            resumed: self
                .resumed
                .iter()
                .map(|&i| rows[i].member.source.clone())
                .collect(),
        })
    }
}

pub(super) fn collect(
    rows: &[Row<'_>],
    settings: Settings,
    now: i64,
) -> Result<Vec<Episode>, MemoryError> {
    let mut index = Index::default();
    for i in 0..rows.len() {
        index.attach(rows, i, settings);
    }
    let mut goals = BTreeMap::new();
    let mut output = Vec::new();
    for group in index.groups.into_iter().filter(|g| !g.members.is_empty()) {
        let parent = group.goal.map(|goal| {
            let plan = goals.entry(goal.to_lowercase()).or_insert_with(|| Plan {
                key: RecordRef {
                    id: format!("goal/{}", group.key.id),
                    version: settings.revision,
                },
                parent: None,
                level: Level::Goal,
                title: goal,
                members: BTreeSet::new(),
                resumed: BTreeSet::new(),
            });
            plan.members.extend(&group.members);
            plan.resumed.extend(&group.resumed);
            plan.key.clone()
        });
        let mut stages = BTreeMap::new();
        for &i in &group.members {
            if let Some(name) = &rows[i].cues.stage {
                let ordinal = stages.len();
                let plan = stages.entry(name.to_lowercase()).or_insert_with(|| Plan {
                    key: RecordRef {
                        id: format!("stage/{ordinal}/{}", group.key.id),
                        version: settings.revision,
                    },
                    parent: Some(group.key.clone()),
                    level: Level::Stage,
                    title: name.clone(),
                    members: BTreeSet::new(),
                    resumed: BTreeSet::new(),
                });
                plan.members.insert(i);
                if group.resumed.contains(&i) {
                    plan.resumed.insert(i);
                }
            }
        }
        output.push(
            Plan {
                key: group.key,
                parent,
                level: Level::Event,
                title: group.title,
                members: group.members,
                resumed: group.resumed,
            }
            .finish(rows, now, settings)?,
        );
        for stage in stages.into_values() {
            output.push(stage.finish(rows, now, settings)?);
        }
    }
    for goal in goals.into_values() {
        output.push(goal.finish(rows, now, settings)?);
    }
    Ok(output)
}
