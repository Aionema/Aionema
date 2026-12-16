use super::*;

const NOW: i64 = 40 * DAY_MS;

fn decision(id: &str, at_ms: i64) -> Evidence {
    Evidence {
        root: id.into(),
        origin: format!("origin-{id}"),
        at_ms,
        choice: Choice::Reply,
        delivered: true,
        feedback: Feedback::None,
        induced: false,
    }
}

fn history() -> Vec<Evidence> {
    let mut first = decision("a", NOW - DAY_MS);
    first.feedback = Feedback::FollowUp;
    vec![first, decision("b", NOW - 1), decision("c", NOW)]
}

fn assess(rows: &[Evidence]) -> Assessment {
    evaluate(NOW, rows, &BTreeSet::new(), &[])
}

fn denied(result: &Assessment, reason: Reason) {
    assert_eq!(result.reason, reason);
    assert_eq!(result.cap_ppm, 0);
}

#[test]
fn only_explicit_choices_with_a_linked_outcome_can_qualify() {
    for choice in [
        Choice::Reply,
        Choice::Decline,
        Choice::Silence,
        Choice::Rest,
    ] {
        let mut rows = history();
        for row in &mut rows {
            row.choice = choice;
            row.delivered = choice == Choice::Reply;
        }
        let result = assess(&rows);
        assert_eq!(result.proposition, Some(choice));
        assert_eq!(result.reason, Reason::Eligible);
        assert_eq!(result.cap_ppm, 500);
        assert_eq!(result.support, ["a", "b", "c"]);
        assert_eq!(result.novel, result.support);
        assert!(result.counter.is_empty());
        rows.reverse();
        assert_eq!(result, assess(&rows));
        rows[2].feedback = Feedback::None;
        denied(&assess(&rows), Reason::MissingFeedback);
    }

    let mut draft = history();
    draft[0].delivered = false;
    denied(&assess(&draft), Reason::Undelivered);
}

#[test]
fn a_tie_or_absence_of_choices_does_not_invent_a_proposition() {
    let mut rows = history();
    rows[1].choice = Choice::Silence;
    for input in [&rows[..0], &rows[..2]] {
        let result = assess(input);
        denied(&result, Reason::Abstained);
        assert_eq!(result.proposition, None);
        assert!(result.support.is_empty());
    }
    let result = assess(&rows);
    denied(&result, Reason::Counterevidence);
    assert_eq!(result.proposition, Some(Choice::Reply));
    assert_eq!(result.counter, ["b"]);
    assert_eq!(result.support, ["a", "c"]);
}

#[test]
fn no_extra_votes_span_or_feedback_from_repetition() {
    let mut rows = history();
    rows.truncate(1);
    denied(&assess(&rows), Reason::InsufficientRoots);
    for i in 0..100 {
        let mut copy = rows[0].clone();
        copy.root = format!("copy-{i}");
        copy.at_ms = NOW;
        rows.push(copy);
    }
    let result = assess(&rows);
    denied(&result, Reason::InsufficientRoots);
    assert_eq!(result.support, ["a"]);

    let mut rows = history();
    rows[0].at_ms += 1;
    rows[2].at_ms -= 1;
    let mut copy = rows[2].clone();
    copy.root = "duplicate".into();
    copy.at_ms = NOW;
    copy.feedback = Feedback::FollowUp;
    rows.push(copy);
    denied(&assess(&rows), Reason::InsufficientSpan);
    rows[0].at_ms -= 2;
    rows[0].feedback = Feedback::None;
    denied(&assess(&rows), Reason::MissingFeedback);
}

#[test]
fn a_later_objection_or_targeted_pressure_blocks_even_on_a_copy() {
    let mut rows = history();
    let mut later = decision("later", NOW);
    later.origin = rows[0].origin.clone();
    later.feedback = Feedback::Counter;
    rows.push(later);
    let objection = assess(&rows);
    denied(&objection, Reason::Counterevidence);
    assert_eq!(objection.counter, ["later"]);
    rows[3].feedback = Feedback::None;
    rows[3].choice = Choice::Rest;
    denied(&assess(&rows), Reason::Counterevidence);
    rows[3].choice = Choice::Reply;
    rows[3].induced = true;
    denied(&assess(&rows), Reason::Induced);
    rows.reverse();
    denied(&assess(&rows), Reason::Induced);
}

#[test]
fn malformed_or_conflicting_root_metadata_fails_closed() {
    let mut rows = history();
    rows.push(rows[1].clone());
    assert_eq!(assess(&rows), assess(&history()));
    rows[3].origin = "renamed".into();
    denied(&assess(&rows), Reason::InvalidEvidence);
    rows[3] = decision("future", NOW + 1);
    denied(&assess(&rows), Reason::InvalidEvidence);
    rows[3] = decision(" ", NOW);
    denied(&assess(&rows), Reason::InvalidEvidence);
    rows[3] = decision("d", NOW);
    rows[3].origin.clear();
    denied(&assess(&rows), Reason::InvalidEvidence);
}

#[test]
fn elapsed_time_and_new_ids_cannot_renew_used_origins() {
    let mut rows = history();
    let consumed = rows.iter().map(|row| row.origin.clone()).collect();
    rows[2].root = "rephrased".into();
    let replay = evaluate(NOW + 40 * DAY_MS, &rows, &consumed, &[]);
    denied(&replay, Reason::NoNewSupport);
    assert!(replay.novel.is_empty());
    rows.push(decision("new", NOW));
    let next = evaluate(NOW, &rows, &consumed, &[]);
    assert_eq!(next.novel, ["new"]);
    assert_eq!(next.reason, Reason::Eligible);
}

fn debit(age_ms: i64, cap_ppm: u32) -> Charge {
    Charge {
        at_ms: NOW - age_ms,
        cap_ppm,
    }
}

fn with_history(charges: &[Charge]) -> Assessment {
    evaluate(NOW, &history(), &BTreeSet::new(), charges)
}

#[test]
fn rolling_daily_limit_includes_same_tick_and_returns_only_unspent_units() {
    let mut charges = [debit(0, 500), debit(0, 500)];
    denied(&with_history(&charges), Reason::DailyLimit);
    charges[1] = debit(DAY_MS - 1, 499);
    assert_eq!(with_history(&charges).cap_ppm, 1);
    charges[1] = debit(DAY_MS, 500);
    assert_eq!(with_history(&charges).cap_ppm, 500);
}

#[test]
fn rolling_month_restricts_a_fresh_day_until_expiry() {
    let mut charges: Vec<_> = (1..=9).map(|d| debit(d * DAY_MS, 500)).collect();
    charges.push(debit(30 * DAY_MS - 1, 500));
    denied(&with_history(&charges), Reason::MonthlyLimit);
    charges[9].cap_ppm = 400;
    assert_eq!(with_history(&charges).cap_ppm, 100);
    charges[9] = debit(30 * DAY_MS, 500);
    assert_eq!(with_history(&charges).cap_ppm, 500);
}

#[test]
fn clock_rollback_and_invalid_debits_cannot_open_an_allowance() {
    let mut charges = [debit(0, 500), debit(0, 500), debit(-1, 500)];
    denied(&with_history(&charges), Reason::ClockRollback);
    charges.reverse();
    denied(&with_history(&charges), Reason::ClockRollback);
    for cap in [0, 501, u32::MAX] {
        denied(&with_history(&[debit(0, cap)]), Reason::InvalidCharge);
    }
}

#[test]
fn wire_contract_has_no_freeform_judgment_target_or_requested_cap() {
    let mut row = serde_json::to_value(&history()[0]).unwrap();
    row["choice"] = "suggested_identity".into();
    assert!(serde_json::from_value::<Evidence>(row).is_err());
    for name in ["target", "cap_ppm", "identity", "proposition"] {
        let mut row = serde_json::to_value(&history()[0]).unwrap();
        row[name] = 100.into();
        assert!(serde_json::from_value::<Evidence>(row).is_err());
    }
    let result = assess(&history());
    let json = serde_json::to_value(&result).unwrap();
    assert_eq!(json["proposition"], Choice::Reply.as_str());
    assert_eq!(json["reason"], Reason::Eligible.as_str());
    assert_eq!(serde_json::from_value::<Assessment>(json).unwrap(), result);
}
