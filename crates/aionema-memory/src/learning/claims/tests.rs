use super::*;
use crate::learning::{Hint, Library, Observation};
use aionema_life::Audience;

fn room() -> Scope {
    Scope {
        account: "account".into(),
        platform: "synthetic".into(),
        conversation: "test".into(),
        topic: None,
        audience: Audience::Group,
    }
}

fn report<'a>(scope: &'a Scope, id: &'a str, text: &'a str, at: i64) -> Observation<'a> {
    Observation {
        scope,
        event: id,
        text,
        at,
        speaker: "a",
        display: "Sam",
        media: None,
        basis: Basis::Observation,
    }
}

#[test]
fn legacy_profiles_preserve_each_fact_and_clauses_without_changing_their_owners() {
    let scope = room();
    let mut library = Library::default();
    library.observe(&report(&scope, "e1", "我喜欢桂花乌龙", 1), None);
    let mut row = library.versions().next().unwrap().clone();
    row.version = 2;
    row.at = 2;
    row.detail = "我住在乌得勒支，也擅长修相机".into();
    row.evidence.push("e2".into());
    library.versions.push(row.clone());
    let projected = claims(library.versions());
    assert_eq!(projected.len(), 3);
    assert!(
        projected
            .iter()
            .all(|c| c.source.id == row.id && c.is_current())
    );
    assert_eq!(projected[0].source.version, 1);
    assert_eq!(projected[0].evidence, ["e1"]);
    assert_eq!(projected[2].source.part, 1);
    assert_eq!(projected[2].evidence, ["e1", "e2"]);
    assert_eq!(
        library.recall(&scope, "a", "我喜欢什么茶？")[0].detail,
        "我喜欢桂花乌龙"
    );
    assert_eq!(
        library.recall(&scope, "a", "我擅长什么？")[0].detail,
        "擅长修相机"
    );
    assert!(library.recall(&scope, "b", "我擅长什么？").is_empty());
    assert_eq!(library.get(&scope, &row.id), Some(&row));
    assert_eq!(
        claims(library.versions().chain(library.versions())),
        projected
    );
    assert_eq!(
        serde_json::from_slice::<Vec<Claim>>(&serde_json::to_vec(&projected).unwrap()).unwrap(),
        projected
    );
}

#[test]
fn receipt_cutoffs_precede_effective_intervals_and_edits() {
    let scope = room();
    let mut library = Library::default();
    library.observe(&report(&scope, "first", "I live in Utrecht", 10), None);
    library.observe(
        &report(&scope, "second", "Correction: I live in Delft", 30),
        None,
    );
    assert_eq!(library.all(&scope).len(), 1);
    let mut repair = library.all(&scope)[0].clone();
    assert_eq!(repair.version, 2);
    assert_eq!(repair.evidence, ["second"]);
    repair.detail = "Leiden".into();
    assert!(library.repair(repair.clone(), 1, "stale", 31).is_err());
    library.repair(repair, 2, "edit", 40).unwrap();
    let metadata = |item: &Learned| {
        let mut context = ClaimContext::from(item);
        if item.version == 2 {
            context.valid_from = Some(20);
        }
        context
    };
    let as_of = |v, k| claims_as_of_with(library.versions(), v, k, metadata);
    assert!(as_of(1, 50).is_empty());
    assert_eq!(as_of(20, 29)[0].value, "Utrecht");
    assert_eq!(as_of(20, 29)[0].valid_until, None);
    assert_eq!(as_of(19, 30)[0].valid_until, Some(20));
    assert_eq!(as_of(20, 30)[0].value, "Delft");
    assert_eq!(as_of(20, 39)[0].value, "Delft");
    let corrected = as_of(20, 40);
    assert_eq!(corrected.len(), 1);
    assert_eq!(corrected[0].value, "Leiden");
    assert_eq!(corrected[0].valid_from, Some(20));
    assert_eq!(corrected[0].recorded_at, 40);
    assert_eq!(corrected[0].claimant, None);
    assert_eq!(corrected[0].basis, Basis::ResearchEdit);
    assert_eq!(corrected[0].evidence, ["second", "edit"]);
    assert_eq!(claims(library.versions())[1].retired_at, Some(40));
    let now = library.recall(&scope, "a", "Where do I live?");
    assert_eq!(now.len(), 1);
    assert_eq!(now[0].detail, "Leiden");
    assert!(
        library
            .recall_where(&scope, "a", "Where do I live?", |row| !row
                .evidence
                .iter()
                .any(|e| e == "edit"))
            .is_empty()
    );
}

#[test]
fn different_witnesses_cannot_replace_the_speakers_own_position() {
    let scope = room();
    let mut library = Library::default();
    library.observe(&report(&scope, "self", "I live in Utrecht", 1), None);
    let mut other = library.versions().next().unwrap().clone();
    other.id = "test-claim".into();
    other.detail = "I live in Delft".into();
    other.speaker = "b".into();
    other.evidence = vec!["other".into()];
    other.basis = Basis::ThirdPartyClaim;
    other.at = 2;
    library.versions.push(other.clone());
    let raw = claims(library.versions());
    assert_eq!(raw[1].claimant.as_deref(), Some("b"));
    assert!(raw[1].disputed());
    assert_eq!(raw[1].subject, None);
    assert_eq!(raw[1].valid_from, None);
    assert_eq!(claims_as_of(library.versions(), 3, 3).len(), 1);
    let resolved = claims_with(library.versions(), |row| ClaimContext {
        subject: Some("a".into()),
        observer: Some("life".into()),
        ..ClaimContext::from(row)
    });
    assert!(resolved.iter().all(|c| c.disputed() && c.is_current()));
    assert_eq!(resolved[0].conflicts, [resolved[1].source.clone()]);
    assert_eq!(resolved[1].conflicts, [resolved[0].source.clone()]);
    library.withdraw(&scope, "other");
    assert!(!claims(library.versions())[0].disputed());
    other.basis = Basis::Inherited;
    other.id = "archive-x".into();
    library.inherit(other.clone()).unwrap();
    assert!(library.inherit(other).is_err());
    assert!(library.recall(&scope, "b", "Where do I live?").is_empty());
    assert_eq!(claims(library.versions())[1].basis, Basis::Inherited);
}

#[test]
fn independent_slots_and_source_quotes_survive_retractions_without_proposal_promotion() {
    let scope = room();
    let mut library = Library::default();
    let source = report(
        &scope,
        "one",
        "我喜欢桂花乌龙，我住在乌得勒支，也擅长修相机",
        1,
    );
    library.observe(&source, None);
    assert_eq!(library.all(&scope).len(), 3);
    let mut suggestion = Hint {
        kind: Kind::Person,
        label: "乌龙".into(),
        quote: "桂花乌龙".into(),
        detail: "invented".into(),
    };
    library.propose(&source, &suggestion);
    assert_eq!(library.versions().count(), 3);
    suggestion.label = "North".into();
    suggestion.quote = "North".into();
    let hint = report(&scope, "hint", "North and South", 2);
    library.propose(&hint, &suggestion);
    library.propose(&hint, &suggestion);
    suggestion.label = "South".into();
    suggestion.quote = "South".into();
    library.propose(&hint, &suggestion);
    assert_eq!(
        library
            .versions()
            .filter(|v| v.basis == Basis::Inference && v.detail != "invented")
            .count(),
        2
    );
    library.observe(&report(&scope, "coffee", "我喜欢咖啡", 3), None);
    library.observe(&report(&scope, "change", "我不再喜欢咖啡", 4), None);
    assert_eq!(
        library.recall(&scope, "a", "我喜欢什么？")[0].detail,
        "我喜欢桂花乌龙"
    );
    assert_eq!(
        library.recall(&scope, "a", "我不喜欢什么？")[0].detail,
        "我不再喜欢咖啡"
    );
    library.withdraw(&scope, "change");
    assert_eq!(library.recall(&scope, "a", "我喜欢什么？").len(), 1);
    assert!(
        claims(library.versions())
            .iter()
            .all(|claim| !claim.value.contains("咖啡"))
    );
    library.erase_derived(&scope, &["one".to_owned()].into());
    assert!(library.recall(&scope, "a", "我喜欢什么？").is_empty());
    assert_eq!(library.all(&scope).len(), 2);
}

#[test]
fn opinions_and_third_party_statements_keep_separate_claimants_and_subjects() {
    let scope = room();
    let mut library = Library::default();
    let observation = report(&scope, "third", "她住在乌得勒支", 1);
    library.observe(&observation, None);
    library.observe(&observation, None);
    library.observe(&report(&scope, "mine", "我觉得雨天很好", 2), None);
    let list = claims(library.versions());
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].claimant.as_deref(), Some("a"));
    assert_eq!(list[0].subject, None);
    assert_eq!(list[0].basis, Basis::ThirdPartyClaim);
    assert_eq!(list[0].predicate, Predicate::Residence);
    assert!(list[0].disputed());
    assert_eq!(list[1].predicate, Predicate::Opinion);
    assert_eq!(list[1].subject.as_deref(), Some("a"));
    assert!(library.recall(&scope, "a", "我住在哪里？").is_empty());
    assert_eq!(
        library.recall(&scope, "a", "我觉得什么？")[0].evidence,
        ["mine"]
    );
}

#[test]
fn conflicting_clauses_in_one_utterance_cannot_determine_a_residence() {
    let scope = room();
    let mut library = Library::default();
    library.observe(&report(&scope, "both", "我住在上海，我住在北京", 1), None);
    let list = claims(library.versions());
    assert_eq!(list.len(), 2);
    assert!(list.iter().all(Claim::disputed));
    assert!(library.recall(&scope, "a", "我住在哪里？").is_empty());
    library.observe(&report(&scope, "clarify", "更正：我住在北京", 2), None);
    let corrected = library.recall(&scope, "a", "我住在哪里？");
    assert_eq!(corrected.len(), 1);
    assert_eq!(corrected[0].evidence, ["clarify"]);
}
