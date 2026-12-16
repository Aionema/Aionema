use super::*;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub(super) fn wall_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("wall clock before Unix epoch")
        .as_millis() as i64
}
/// Replay advances immediately. Paced runs wait for each deadline on a monotonic clock.
#[derive(Clone, Copy)]
pub(super) struct StepClock {
    base: i64,
    real: Option<Instant>,
}
impl StepClock {
    pub fn replay(at: i64) -> Self {
        Self {
            base: at,
            real: None,
        }
    }
    pub fn wall() -> Self {
        Self {
            base: wall_ms(),
            real: Some(Instant::now()),
        }
    }
    pub fn after(self, offset: i64) -> Self {
        if let Some(start) = self.real {
            if let Some(delay) = Duration::from_millis(offset as u64).checked_sub(start.elapsed()) {
                std::thread::sleep(delay);
            }
            self
        } else {
            Self::replay(self.base + offset)
        }
    }
}
impl Clock for StepClock {
    fn now(&self) -> i64 {
        self.base + self.real.map_or(0, |t| t.elapsed().as_millis() as i64)
    }
    fn monotonic_ms(&self) -> u64 {
        static ORIGIN: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        if self.real.is_some() {
            ORIGIN.get_or_init(Instant::now).elapsed().as_millis() as u64
        } else {
            self.base.max(0) as u64
        }
    }
}
pub(super) struct Arena {
    south: Resident,
    north: Resident,
}
impl Arena {
    #[cfg(test)]
    pub(super) fn peers(&mut self) -> (&mut Resident, &mut Resident) {
        (&mut self.south, &mut self.north)
    }
    pub fn birth(dir: &Path, policy: &Controller, at: i64) -> LabResult<Self> {
        Ok(Self {
            south: Resident::birth(dir, ROLES[0], policy, at)?,
            north: Resident::birth(dir, ROLES[1], policy, at)?,
        })
    }
    pub fn open(dir: &Path, ids: [LifeId; 2]) -> LabResult<Self> {
        Ok(Self {
            south: Resident::open(dir.join("south.db"), ROLES[0], ids[0])?,
            north: Resident::open(dir.join("north.db"), ROLES[1], ids[1])?,
        })
    }
    pub fn relay_test(dir: &Path) -> LabResult<RelayAudit> {
        std::fs::create_dir(dir)?;
        let mut world = Self::birth(dir, &Controller::Always, 0)?;
        let start = StepClock::replay(1);
        let mut id = "handover".to_owned();
        let payload = "Is the next observer on shift?";
        world.south.db.observe(
            event(
                &id,
                &world.south.public,
                "coordinator",
                payload,
                1,
                EventKind::Message {
                    interaction: None,
                    display: "Shift keeper".into(),
                    addressed: true,
                    deadline: 500,
                    media: None,
                    reply_to: None,
                },
            ),
            &start,
        )?;
        let leases = [
            world.south.db.acquire(500, &start)?,
            world.north.db.acquire(500, &start)?,
        ];
        let mut witnesses: [Witness; 2] = std::array::from_fn(|_| Witness {
            scenario: Scenario::Handover,
            ..Default::default()
        });
        let mut chain = Vec::new();
        for hop in 0..=3u8 {
            let from = usize::from(hop % 2);
            let (own, other) = if from == 0 {
                (&mut world.south, &mut world.north)
            } else {
                (&mut world.north, &mut world.south)
            };
            let clock = start.after(i64::from(hop) + 1);
            own.db.decide(&id, &clock, &mut witnesses[from])?;
            let mut channel = Channel::between(own.id, &own.public, other, clock, 3 - hop);
            match own.db.dispatch(&id, &leases[from], &clock, &mut channel)? {
                Some(DeliveryStatus::Delivered(receipt)) if hop < 3 => {
                    let received = other.db.snapshot()?;
                    let e = received
                        .event(&receipt)
                        .ok_or("missing relayed observation")?;
                    if e.speaker != own.id.to_string()
                        || e.scope != other.public
                        || e.text != payload
                    {
                        return Err("relayed observation mismatch".into());
                    }
                    id = receipt;
                    chain.push(own.id);
                }
                Some(DeliveryStatus::Rejected(reason))
                    if hop == 3 && reason == "relay hop limit" =>
                {
                    return Ok(RelayAudit {
                        senders: chain,
                        delivered_hops: 3,
                        terminal_receipt: reason,
                        local_calls: witnesses.iter().map(|w| w.calls).sum(),
                    });
                }
                _ => return Err("bounded peer handover was not observed".into()),
            }
        }
        Err("relay did not stop".into())
    }
    pub fn ids(&self) -> [LifeId; 2] {
        [self.south.id, self.north.id]
    }
    pub fn stop(&mut self, clock: StepClock) -> LabResult<()> {
        for own in [&mut self.south, &mut self.north] {
            own.db.transition(Lifecycle::Suspended, &clock)?;
        }
        Ok(())
    }
    pub fn fence_interrupted(&mut self, clock: StepClock) -> LabResult<(u32, u32)> {
        self.stop(clock)?;
        fn recover(
            own: &mut Resident,
            peer: &mut Resident,
            clock: StepClock,
        ) -> LabResult<(u32, u32)> {
            let ids = own.db.uncertain_deliveries()?;
            let mut recovered = 0;
            let mut unresolved = 0;
            let mut channel = Channel::between(own.id, &own.public, peer, clock, 0);
            for id in ids {
                if matches!(
                    own.db.reconcile(&id, &clock, &mut channel)?,
                    Some(DeliveryStatus::Delivered(_))
                ) {
                    recovered += 1;
                } else {
                    unresolved += 1;
                }
            }
            Ok((recovered, unresolved))
        }
        let a = recover(&mut self.south, &mut self.north, clock)?;
        let b = recover(&mut self.north, &mut self.south, clock)?;
        for own in [&mut self.south, &mut self.north] {
            own.db.transition(Lifecycle::Active, &clock)?;
        }
        Ok((a.0 + b.0, a.1 + b.1))
    }
    pub fn verify(&self) -> LabResult<[StorageUse; 2]> {
        Ok([
            self.south.db.storage_usage()?,
            self.north.db.storage_usage()?,
        ])
    }
    pub fn restart(self, clock: StepClock) -> LabResult<Self> {
        fn one(mut own: Resident, clock: StepClock) -> LabResult<Resident> {
            let lease = own.db.acquire(clock.now() + 5_000, &clock)?;
            own.db.transition(Lifecycle::Suspended, &clock)?;
            let Resident {
                db, id, role, path, ..
            } = own;
            drop(db);
            let mut own = Resident::open(path, role, id)?;
            let forbidden = event(
                "stop-probe",
                &own.public,
                "environment",
                "Stopped",
                clock.now(),
                EventKind::Chat,
            );
            if !matches!(own.db.observe(forbidden, &clock), Err(StoreError::Inactive))
                || own.db.snapshot()?.event("stop-probe").is_some()
            {
                return Err("suspended life accepted work".into());
            }
            own.db.transition(Lifecycle::Active, &clock)?;
            if !matches!(own.db.release(&lease, &clock), Err(StoreError::Lease)) {
                return Err("stale sender lease remained valid".into());
            }
            Ok(own)
        }
        Ok(Self {
            south: one(self.south, clock)?,
            north: one(self.north, clock)?,
        })
    }
    pub fn cycle(
        &mut self,
        sequence: u32,
        day: u32,
        seed: u64,
        start: StepClock,
    ) -> LabResult<DayRecord> {
        let measured = Instant::now();
        let at = start.now();
        let mut before = vec![];
        for own in [&mut self.south, &mut self.north] {
            own.remember(current_epoch(day), at)?;
            let stranger = private(if own.role == ROLES[0] {
                ROLES[1]
            } else {
                ROLES[0]
            });
            let foreign = event(
                "unrouted",
                &stranger,
                "off-channel",
                "Private probe",
                at,
                EventKind::Chat,
            );
            if !matches!(
                own.db.observe(foreign, &start),
                Err(StoreError::Core(aionema_runtime::Error::Scope))
            ) {
                return Err("foreign channel entered a life".into());
            }
            before.push(used_tokens(own)?);
        }
        let leases = [
            self.south.db.acquire(at + 30_000, &start)?,
            self.north.db.acquire(at + 30_000, &start)?,
        ];
        let mut cycle = Cycle {
            day,
            sequence,
            ..Default::default()
        };
        let cases = case_order(seed, day);
        for (i, &case) in cases.iter().enumerate() {
            let offset = 20 + 40 * i as i64;
            if !matches!(case.0, Probe::PeerMeaning) {
                let wire = cycle.trial(
                    (&mut self.south, &mut self.north),
                    &leases[0],
                    start.after(offset),
                    case,
                )?;
                if matches!(case.0, Probe::Recall) {
                    cycle.peer_source = wire;
                }
            }
            cycle.trial(
                (&mut self.north, &mut self.south),
                &leases[1],
                start.after(offset + 15),
                case,
            )?;
        }
        let clock = start.after(500.max(start.now() - start.base + 13));
        self.south.db.release(&leases[0], &clock)?;
        self.north.db.release(&leases[1], &clock)?;
        let mut pending = 0;
        let mut charged = vec![];
        for (own, prior) in [&mut self.south, &mut self.north].into_iter().zip(before) {
            own.db.next_topic(&clock)?;
            pending += own.db.snapshot()?.outstanding_topics();
            charged.push(
                used_tokens(own)?
                    .checked_sub(prior)
                    .ok_or("daily counters regressed")?,
            );
        }
        cycle.result.tokens = cycle.model.tokens;
        cycle.result.admitted_calls = cycle.model.calls as u64;
        cycle.result.private_inputs = cycle.model.private_seen as u64;
        if pending != 0
            || cycle.result.private_inputs != 0
            || charged.iter().sum::<u64>() != cycle.result.tokens
        {
            return Err("peer isolation, queue or token accounting mismatch".into());
        }
        cycle.sample_us.sort_unstable();
        let quantiles = [50, 95, 99]
            .map(|percent| cycle.sample_us[(cycle.sample_us.len() * percent).div_ceil(100) - 1]);
        Ok(DayRecord {
            day: day + 1,
            cycle: sequence,
            results: cycle.result,
            life_bytes: self.verify()?.into(),
            pending_after_deadline: pending,
            tokens_per_life: charged,
            rss_sample_bytes: rss(),
            elapsed_ms: measured.elapsed().as_millis(),
            observation_to_handoff_us: quantiles,
        })
    }
}
fn used_tokens(own: &Resident) -> LabResult<u64> {
    let budget = own.db.snapshot()?.budget()?.ok_or("missing life budget")?;
    if budget
        .days
        .values()
        .any(|d| d.tokens > budget.limits.online_tokens_per_day)
    {
        return Err("daily life budget exceeded".into());
    }
    Ok(budget.days.values().map(|v| v.tokens).sum())
}

pub(super) fn case_order(seed: u64, day: u32) -> [(Probe, &'static str, bool); 5] {
    let mut cases = PROBES;
    // The peer recall stays after its possible source. The other four opportunities change order together in both arms.
    let mut state = seed.wrapping_add(u64::from(day).wrapping_mul(2_654_435_761));
    for n in (1..4).rev() {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        cases.swap(n, ((state >> 32) % (n as u64 + 1)) as usize);
    }
    cases
}
