use super::*;
use crate::learning::{Hint, Library, Observation, PersonalQuery};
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
        basis: Basis::Inference,
    }
}

fn fact(predicate: Predicate, value: &str, positive: bool) -> PersonFact {
    PersonFact {
        predicate,
        value: value.into(),
        positive,
        third_party: false,
        correction: false,
    }
}

fn suggest(library: &mut Library, source: &Observation<'_>, quote: &str, claim: PersonFact) {
    library.propose(
        source,
        &Hint {
            kind: Kind::Person,
            label: claim.value.clone(),
            quote: quote.into(),
            detail: quote.into(),
            claim: Some(claim),
        },
    );
}

fn query(predicate: Predicate, positive: bool) -> PersonalQuery {
    PersonalQuery {
        kind: Kind::Person,
        predicate: Some(predicate),
        positive: Some(positive),
    }
}

#[test]
fn legacy_profiles_preserve_each_fact_and_clauses_without_changing_their_owners() {
    let scope = room();
    let mut library = Library::default();
    let src = report(&scope, "e1", "我喜欢桂花乌龙", 1);
    suggest(
        &mut library,
        &src,
        src.text,
        fact(Predicate::Preference, "桂花乌龙", true),
    );
    let mut row = library.versions().next().unwrap().clone();
    row.version = 2;
    row.at = 2;
    row.detail = "我住在乌得勒支，也擅长修相机".into();
    row.evidence.push("e2".into());
    row.claims = vec![
        fact(Predicate::Residence, "乌得勒支", true),
        fact(Predicate::Skill, "擅长修相机", true),
    ];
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
        library.personal_recall(&scope, "a", &query(Predicate::Preference, true))[0].detail,
        "我喜欢桂花乌龙"
    );
    assert_eq!(
        library.personal_recall(&scope, "a", &query(Predicate::Skill, true))[0].detail,
        "擅长修相机"
    );
    assert!(
        library
            .personal_recall(&scope, "b", &query(Predicate::Skill, true))
            .is_empty()
    );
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
    let first = report(&scope, "first", "I live in Utrecht", 10);
    suggest(
        &mut library,
        &first,
        first.text,
        fact(Predicate::Residence, "Utrecht", true),
    );
    let second = report(&scope, "second", "Delft", 30);
    suggest(
        &mut library,
        &second,
        second.text,
        fact(Predicate::Residence, "Delft", true),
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
    let now = library.personal_recall(&scope, "a", &query(Predicate::Residence, true));
    assert_eq!(now.len(), 1);
    assert_eq!(now[0].detail, "Leiden");
    assert!(
        library
            .personal_recall_where(&scope, "a", &query(Predicate::Residence, true), |row| !row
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
    let first = report(&scope, "self", "I live in Utrecht", 1);
    suggest(
        &mut library,
        &first,
        first.text,
        fact(Predicate::Residence, "Utrecht", true),
    );
    let mut other = library.versions().next().unwrap().clone();
    other.id = "test-claim".into();
    other.detail = "I live in Delft".into();
    other.claims = vec![PersonFact {
        third_party: true,
        ..fact(Predicate::Residence, "Delft", true)
    }];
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
    assert!(
        library
            .personal_recall(&scope, "b", &query(Predicate::Residence, true))
            .is_empty()
    );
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
    for (quote, predicate, value) in [
        ("我喜欢桂花乌龙", Predicate::Preference, "桂花乌龙"),
        ("我住在乌得勒支", Predicate::Residence, "乌得勒支"),
        ("擅长修相机", Predicate::Skill, "修相机"),
    ] {
        suggest(&mut library, &source, quote, fact(predicate, value, true));
    }
    assert_eq!(library.all(&scope).len(), 3);
    let mut suggestion = Hint {
        claim: None,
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
    let coffee = report(&scope, "coffee", "我喜欢咖啡", 3);
    let change = report(&scope, "change", "我不再喜欢咖啡", 4);
    suggest(
        &mut library,
        &coffee,
        coffee.text,
        fact(Predicate::Preference, "咖啡", true),
    );
    suggest(
        &mut library,
        &change,
        change.text,
        fact(Predicate::Preference, "咖啡", false),
    );
    assert_eq!(
        library.personal_recall(&scope, "a", &query(Predicate::Preference, true))[0].detail,
        "我喜欢桂花乌龙"
    );
    assert_eq!(
        library.personal_recall(&scope, "a", &query(Predicate::Preference, false))[0].detail,
        "我不再喜欢咖啡"
    );
    library.withdraw(&scope, "change");
    assert_eq!(
        library
            .personal_recall(&scope, "a", &query(Predicate::Preference, true))
            .len(),
        1
    );
    assert!(
        claims(library.versions())
            .iter()
            .all(|claim| !claim.value.contains("咖啡"))
    );
    library.erase_derived(&scope, &["one".to_owned()].into());
    assert!(
        library
            .personal_recall(&scope, "a", &query(Predicate::Preference, true))
            .is_empty()
    );
    assert_eq!(library.all(&scope).len(), 2);
}

#[test]
fn opinions_and_third_party_statements_keep_separate_claimants_and_subjects() {
    let scope = room();
    let mut library = Library::default();
    let observation = report(&scope, "third", "她住在乌得勒支", 1);
    for _ in 0..2 {
        suggest(
            &mut library,
            &observation,
            observation.text,
            PersonFact {
                third_party: true,
                ..fact(Predicate::Residence, "乌得勒支", true)
            },
        );
    }
    let mine = report(&scope, "mine", "我觉得雨天很好", 2);
    suggest(
        &mut library,
        &mine,
        mine.text,
        fact(Predicate::Opinion, "雨天很好", true),
    );
    let list = claims(library.versions());
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].claimant.as_deref(), Some("a"));
    assert_eq!(list[0].subject, None);
    assert_eq!(list[0].basis, Basis::ThirdPartyClaim);
    assert_eq!(list[0].predicate, Predicate::Residence);
    assert!(list[0].disputed());
    assert_eq!(list[1].predicate, Predicate::Opinion);
    assert_eq!(list[1].subject.as_deref(), Some("a"));
    assert!(
        library
            .personal_recall(&scope, "a", &query(Predicate::Residence, true))
            .is_empty()
    );
    assert_eq!(
        library.personal_recall(&scope, "a", &query(Predicate::Opinion, true))[0].evidence,
        ["mine"]
    );
}

#[test]
fn conflicting_clauses_in_one_utterance_cannot_determine_a_residence() {
    let scope = room();
    let mut library = Library::default();
    let both = report(&scope, "both", "我住在上海，我住在北京", 1);
    suggest(
        &mut library,
        &both,
        "我住在上海",
        fact(Predicate::Residence, "上海", true),
    );
    suggest(
        &mut library,
        &both,
        "我住在北京",
        fact(Predicate::Residence, "北京", true),
    );
    let list = claims(library.versions());
    assert_eq!(list.len(), 2);
    assert!(list.iter().all(Claim::disputed));
    assert!(
        library
            .personal_recall(&scope, "a", &query(Predicate::Residence, true))
            .is_empty()
    );
    let update = report(&scope, "clarify", "北京", 2);
    suggest(
        &mut library,
        &update,
        update.text,
        fact(Predicate::Residence, "北京", true),
    );
    let corrected = library.personal_recall(&scope, "a", &query(Predicate::Residence, true));
    assert_eq!(corrected.len(), 1);
    assert_eq!(corrected[0].evidence, ["clarify"]);
}

#[test]
fn unstructured_catalog_rows_never_acquire_attributes_on_replay() {
    let scope = room();
    let mut library = Library::default();
    let src = report(&scope, "old", "I live in Utrecht, I like coffee", 1);
    let mut raw = serde_json::json!({"basis":"self_report","id":"legacy","kind":"person",
        "scope":scope,"speaker":"a","label":"Sam","detail":src.text,
        "version":1,"at":1,"evidence":["old"],"media":null});
    let row: Learned = serde_json::from_value(raw.clone()).unwrap();
    assert_eq!(serde_json::to_value(&row).unwrap(), raw);
    library.versions.push(row);
    let first = claims(library.versions());
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].predicate, Predicate::Statement);
    assert_eq!(first[0].value, src.text);
    assert!(
        library
            .personal_recall(&scope, "a", &query(Predicate::Residence, true))
            .is_empty()
    );
    raw["claims"] = serde_json::json!([fact(Predicate::Residence, "not in the source", true)]);
    let invalid: Learned = serde_json::from_value(raw).unwrap();
    assert!(!invalid.valid_claims());
    assert!(claims([&invalid]).is_empty());
}

#[test]
fn explicit_proposals_are_author_bound_and_free_text_has_no_default_category() {
    let scope = room();
    let obs = report(&scope, "one", "Orchid", 1);
    let mut library = Library::default();
    let raw = Observation {
        basis: Basis::Observation,
        ..obs
    };
    suggest(
        &mut library,
        &raw,
        "Orchid",
        fact(Predicate::Preference, "Orchid", true),
    );
    suggest(
        &mut library,
        &obs,
        "Orchid",
        fact(Predicate::Preference, "Rose", true),
    );
    assert!(library.all(&scope).is_empty());
    suggest(
        &mut library,
        &obs,
        "Orchid",
        fact(Predicate::Preference, "Orchid", true),
    );
    let mut other = report(&scope, "two", "Orchid", 2);
    other.speaker = "b";
    suggest(
        &mut library,
        &other,
        "Orchid",
        fact(Predicate::Skill, "Orchid", true),
    );
    assert!(
        library
            .personal_recall(&scope, "b", &query(Predicate::Preference, true))
            .is_empty()
    );
    assert_eq!(
        library
            .personal_recall(&scope, "b", &query(Predicate::Skill, true))
            .len(),
        1
    );
    assert_eq!(
        library
            .personal_recall(&scope, "a", &query(Predicate::Preference, true))
            .len(),
        1
    );
    let fix = Hint {
        kind: Kind::Person,
        label: "Hill".into(),
        quote: "Hill".into(),
        detail: "Hill".into(),
        claim: Some(PersonFact {
            correction: true,
            ..fact(Predicate::Preference, "Hill", true)
        }),
    };
    let mut update = report(&scope, "third", "Hill", 3);
    update.speaker = "b";
    library.propose_with_reference(&update, &fix, Some("one"));
    assert_eq!(library.versions().count(), 2);
    update.speaker = "a";
    library.propose(&update, &fix);
    assert_eq!(library.versions().count(), 2);
    library.propose_with_reference(&update, &fix, Some("one"));
    assert_eq!(library.versions().count(), 3);
    assert_eq!(
        library.personal_recall(&scope, "a", &query(Predicate::Preference, true))[0].evidence,
        ["third"]
    );
}

#[test]
fn only_a_pure_source_span_can_become_an_extract() {
    let scope = room();
    let mut library = Library::default();
    let mut hint = Hint {
        kind: Kind::Jargon,
        claim: None,
        label: "A".into(),
        quote: "A / B".into(),
        detail: "A / B".into(),
    };
    let raw = report(&scope, "a", "A / B", 1);
    library.propose(&raw, &hint);
    assert_eq!(library.all(&scope)[0].basis, Basis::Observation);
    hint.detail = "An interpretation".into();
    library.propose(&report(&scope, "b", "A / B", 2), &hint);
    assert_eq!(library.all(&scope)[0].basis, Basis::Inference);
    hint.detail = hint.quote.clone();
    library.propose(&report(&scope, "c", "A / B", 3), &hint);
    assert_eq!(library.all(&scope)[0].basis, Basis::Inference);
    assert_eq!(library.all(&scope)[0].evidence, ["a", "b", "c"]);
    hint.kind = Kind::Person;
    library.propose(&raw, &hint);
    assert!(
        library
            .all(&scope)
            .iter()
            .all(|item| item.basis == Basis::Inference)
    );
}

#[test]
fn archive_batch_validates_all_scoped_keys_before_appending() {
    let mut library = Library::default();
    let first = Learned {
        language: None,
        basis: Basis::Inherited,
        id: "archive-person".into(),
        kind: Kind::Person,
        scope: room(),
        speaker: "speaker".into(),
        label: "speaker".into(),
        detail: "Synthetic profile".into(),
        version: 1,
        at: 1,
        evidence: vec!["source".into()],
        media: None,
        claims: vec![],
    };
    let mut other = first.clone();
    other.scope.conversation = "other".into();
    assert!(
        library
            .import_attributed_batch(vec![first.clone(), first.clone()])
            .is_err()
    );
    assert_eq!(library.versions().count(), 0);
    library.import_attributed(first.clone()).unwrap();
    assert!(
        library
            .import_attributed_batch(vec![other.clone(), first])
            .is_err()
    );
    assert_eq!(library.versions().count(), 1);
    library.import_attributed_batch(vec![other]).unwrap();
    assert_eq!(library.versions().count(), 2);
}
