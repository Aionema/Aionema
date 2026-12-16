//! Two independent forms and a separate adjudicator. No model predictions or
//! previous annotations appear in a blank form. Identities are local aliases.
use super::*;

pub(super) const LIMIT: u64 = 128 << 20;
pub(super) struct Reviewed {
    pub bytes: Vec<u8>,
    pub report: Value,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Ballot {
    outcome: String,
    #[serde(default)]
    labels: BTreeMap<String, [Option<f32>; 4]>,
    #[serde(default)]
    slots: Vec<Vec<String>>,
    #[serde(default)]
    acceptable: Vec<Vec<String>>,
    #[serde(default)]
    duplicates: Vec<Vec<String>>,
    #[serde(default)]
    counterevidence: Vec<Vec<String>>,
    #[serde(default)]
    requires: Vec<[String; 2]>,
}

impl Ballot {
    fn canonicalize(&mut self) {
        for sets in [
            &mut self.slots,
            &mut self.acceptable,
            &mut self.duplicates,
            &mut self.counterevidence,
        ] {
            for set in sets.iter_mut() {
                set.sort();
            }
            sets.sort();
        }
        self.requires.sort();
        self.labels
            .retain(|_, values| values.iter().any(Option::is_some));
    }
    fn supervision(&self, origin: &str) -> Supervision {
        Supervision {
            labels: self
                .labels
                .iter()
                .map(|(id, values)| (id.clone(), Label::from_values(*values, origin, 1.)))
                .collect(),
            slots: self.slots.clone(),
            acceptable: self.acceptable.clone(),
            duplicates: self.duplicates.clone(),
            counterevidence: self.counterevidence.clone(),
            requires: self.requires.clone(),
            outcome: self.outcome.clone(),
            origin: origin.into(),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Form {
    task_id: String,
    reviewer: String,
    version: u16,
    role: String,
    reason: Option<String>,
    ballot: Option<Ballot>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prefix: Option<Value>,
}

fn prefix(g: &Group) -> Value {
    json!({"query":g.query,"events":g.events,"relations":g.relations,
        "clock":g.clock,"watermark":g.watermark,"purpose":g.purpose,
        "budget":g.budget,"max_items":g.max_items})
}

fn task(g: &Group) -> Result<String> {
    Ok(sha(&serde_json::to_vec(&(1, &g.group_id, prefix(g)))?))
}

/// Write a new, unscored form set for one independent reviewer. The sealed
/// partition never enters the interactive annotation pool.
pub fn blind(root: &Path, reviewer: &str, output: &Path) -> Result<Value> {
    if !validate::key(reviewer) {
        return Err(bad("expected anonymized reviewer ID"));
    }
    let groups = read_groups(root)?;
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    let mut count = 0;
    for g in groups.iter().filter(|g| g.split != "sealed") {
        let row = Form {
            task_id: task(g)?,
            reviewer: reviewer.into(),
            version: 1,
            role: "independent".into(),
            reason: None,
            ballot: None,
            prefix: Some(prefix(g)),
        };
        serde_json::to_writer(&mut temp, &row)?;
        temp.write_all(b"\n")?;
        count += 1;
    }
    temp.as_file().sync_all()?;
    temp.persist_noclobber(output).map_err(|e| e.error)?;
    Ok(
        json!({"tasks":count,"ballot_example":{"outcome":"answerable","slots":[["EVENT_ID"]],
        "labels":{"EVENT_ID":[1.0,0.5,null,null]}},"labels":["r","u","m","p"],
        "arbitration":"Third reviewer, role arbitration, nonempty reason, same task_id and version."}),
    )
}

#[derive(Default)]
struct Agreement {
    counts: [[[usize; 3]; 3]; 4],
    aligned: usize,
    disputed: usize,
    strata: BTreeMap<String, usize>,
}

impl Agreement {
    fn observe(&mut self, g: &Group, a: &Ballot, b: &Ballot) {
        self.aligned += usize::from(a.slots == b.slots && a.outcome == b.outcome);
        self.disputed += usize::from(a != b);
        let n = g.events.iter().filter(|e| e.candidate).count();
        let key = format!(
            "{}/{}/{}/{}",
            g.source_id,
            g.language,
            audit::bucket(n),
            g.purpose
        );
        *self.strata.entry(key).or_default() += 1;
        for (id, left) in &a.labels {
            if let Some(right) = b.labels.get(id) {
                for i in 0..4 {
                    if let (Some(x), Some(y)) = (left[i], right[i]) {
                        self.counts[i][(2. * x) as usize][(2. * y) as usize] += 1;
                    }
                }
            }
        }
    }

    fn report(self, n: usize) -> Value {
        let metrics = self.counts.map(|matrix| {
            let total: usize = matrix.iter().flatten().sum();
            let mut observed = 0.;
            let mut expected = 0.;
            let mut same = 0;
            for i in 0..3 {
                same += matrix[i][i];
                for j in 0..3 {
                    let distance = (i as f64 - j as f64).powi(2);
                    let row: usize = matrix[i].iter().sum();
                    let col: usize = matrix.iter().map(|r| r[j]).sum();
                    observed += distance * matrix[i][j] as f64;
                    expected += distance * row as f64 * col as f64;
                }
            }
            let kappa = (expected > 0.).then(|| 1. - observed * total as f64 / expected);
            json!({"quadratic_kappa":kappa,"agreement":audit::ratio(same,total)})
        });
        json!({"groups":n,"outcome_and_slot_agreement":audit::ratio(self.aligned,n),
            "disputed":audit::ratio(self.disputed,n),"metrics_r_u_m_p":metrics,
            "source_language_pool_purpose":self.strata})
    }
}

/// Merge two independently completed forms per reviewed group. Disagreements
/// require a third reviewer and a reason. Nonconsensus p remains unknown.
pub fn review(root: &Path, votes: &Path, output: &Path) -> Result<Value> {
    let (manifest, mut groups) = load(root)?;
    if manifest.reviews_sha256.is_some() {
        return Err(bad("start a review from the unannotated package"));
    }
    let mut indices = BTreeMap::new();
    for (i, g) in groups
        .iter()
        .enumerate()
        .filter(|(_, g)| g.split != "sealed")
    {
        indices.insert(task(g)?, i);
    }
    let mut ballots = BTreeMap::<usize, Vec<Form>>::new();
    lines(votes, LIMIT, |line| {
        let mut row: Form = serde_json::from_slice(line)?;
        let Some(ballot) = row.ballot.as_mut() else {
            return Ok(());
        };
        let &i = indices
            .get(&row.task_id)
            .ok_or_else(|| bad("unknown, stale or sealed review task"))?;
        let g = &mut groups[i];
        if row.version != 1
            || !validate::key(&row.reviewer)
            || row.prefix.take().is_some_and(|p| p != prefix(g))
            || !matches!(row.role.as_str(), "independent" | "arbitration")
            || row.role == "arbitration"
                && row
                    .reason
                    .as_deref()
                    .is_none_or(|r| r.trim().is_empty() || r.len() > 2048)
        {
            return Err(bad("invalid reviewer, task prefix or arbitration reason"));
        }
        let rows = ballots.entry(i).or_default();
        if rows.len() >= 3
            || rows
                .iter()
                .any(|r| r.reviewer.eq_ignore_ascii_case(&row.reviewer))
        {
            return Err(bad("duplicate reviewer or excess vote"));
        }
        g.supervision = ballot.supervision("review");
        validate(g)?;
        ballot.canonicalize();
        rows.push(row);
        Ok(())
    })?;
    if ballots.is_empty() {
        return Err(bad("no completed annotations"));
    }
    let mut stats = Agreement::default();
    let mut bytes = Vec::new();
    for (&i, forms) in &ballots {
        let group = &mut groups[i];
        let independent = forms
            .iter()
            .filter(|v| v.role == "independent")
            .collect::<Vec<_>>();
        let [first, second] = independent.as_slice() else {
            return Err(bad("two independent votes required"));
        };
        let a = first.ballot.as_ref().unwrap();
        let b = second.ballot.as_ref().unwrap();
        stats.observe(group, a, b);
        let arbitration = forms.iter().find(|f| f.role == "arbitration");
        group.supervision = match (a == b, arbitration) {
            (true, None) => a.supervision("double_annotation"),
            (false, Some(decision)) => {
                let mut final_vote = decision.ballot.clone().unwrap();
                for (id, values) in &mut final_vote.labels {
                    let p = a.labels.get(id).and_then(|v| v[3]);
                    if p != b.labels.get(id).and_then(|v| v[3]) || values[3] != p {
                        values[3] = None;
                    }
                }
                final_vote.supervision("arbitration")
            }
            _ => {
                return Err(bad(
                    "exactly one independent adjudication required for each dispute",
                ));
            }
        };
        for form in forms {
            serde_json::to_writer(&mut bytes, form)?;
            bytes.push(b'\n');
        }
    }
    if bytes.len() as u64 > LIMIT {
        return Err(bad("review package exceeds limit"));
    }
    publish(
        output,
        manifest.plan,
        groups,
        manifest.quality["isolation"].clone(),
        Some(Reviewed {
            bytes,
            report: stats.report(ballots.len()),
        }),
    )
}
