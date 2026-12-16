//! Stable, masked evidence measurements shared by online set selection and
//! the offline workstation exporter. Feature values never enter prompts.

pub const SIGNALS: [&str; 24] = [
    "exact",
    "bm25",
    "dense",
    "episode",
    "graph",
    "time",
    "multimodal",
    "same_target",
    "same_topic",
    "quoted_ancestor",
    "time_match",
    "participated",
    "shared",
    "open_goal",
    "commitment",
    "latest_revision",
    "direct_evidence",
    "conflict",
    "support",
    "recency",
    "importance",
    "accessibility",
    "explicit",
    "original",
];
pub type Features = [Option<f32>; 24];

/// A transient copy of one approved prefix. No serialization or Debug.
pub struct Signals {
    pub z: [f32; 384],
    pub affect: [f32; 8],
    pub change: [f32; 8],
}

pub struct Measurements {
    pub ranks: [Option<u32>; 7],
    pub same_target: Option<bool>,
    pub same_topic: Option<bool>,
    pub quoted_ancestor: bool,
    pub time_match: Option<bool>,
    pub participated: bool,
    pub shared: bool,
    pub open_goal: bool,
    pub commitment: bool,
    pub latest_revision: bool,
    pub direct_evidence: bool,
    pub conflict: bool,
    pub independent_support: u32,
    pub age_ms: Option<u64>,
    pub importance: f32,
    pub accessibility: f32,
    pub explicit: bool,
    pub original: bool,
}

impl Measurements {
    pub fn features(&self) -> Features {
        let mut f = [None; 24];
        for (i, rank) in self.ranks.iter().enumerate() {
            f[i] = rank.map(|n| if n == 0 { 0. } else { 1. / n as f32 });
        }
        f[7] = self.same_target.map(f32::from);
        f[8] = self.same_topic.map(f32::from);
        f[9] = Some(self.quoted_ancestor.into());
        f[10] = self.time_match.map(f32::from);
        for (i, flag) in [
            self.participated,
            self.shared,
            self.open_goal,
            self.commitment,
            self.latest_revision,
            self.direct_evidence,
            self.conflict,
        ]
        .into_iter()
        .enumerate()
        {
            f[11 + i] = Some(flag.into());
        }
        f[18] = Some(self.independent_support.min(4) as f32 / 4.);
        f[19] = self
            .age_ms
            .map(|age| (1. / (1. + age as f64 / 2_592_000_000.)) as f32);
        f[20] = Some(self.importance);
        f[21] = Some(self.accessibility);
        f[22] = Some(self.explicit.into());
        f[23] = Some(self.original.into());
        f
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reciprocal_rank_and_time_do_not_impute_missing_signals() {
        let f = Measurements {
            ranks: [Some(3), Some(0), None, Some(1), None, None, None],
            same_target: None,
            same_topic: Some(false),
            quoted_ancestor: true,
            time_match: None,
            participated: false,
            shared: false,
            open_goal: true,
            commitment: false,
            latest_revision: true,
            direct_evidence: true,
            conflict: false,
            independent_support: 8,
            age_ms: Some(2_592_000_000),
            importance: 0.1,
            accessibility: 0.7,
            explicit: true,
            original: true,
        }
        .features();
        assert_eq!(&f[..4], &[Some(1. / 3.), Some(0.), None, Some(1.)]);
        assert_eq!(&f[7..11], &[None, Some(0.), Some(1.), None]);
        assert_eq!(
            &f[18..],
            &[
                Some(1.),
                Some(0.5),
                Some(0.1),
                Some(0.7),
                Some(1.),
                Some(1.)
            ]
        );
    }
}
