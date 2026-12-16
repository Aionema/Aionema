//! Synthetic planner decisions over the same visible thread window.
use super::*;

#[derive(Clone, Copy)]
pub(super) enum Pick {
    Omit,
    Unclear,
    Position(usize),
}

pub(super) struct Planner(pub Pick, pub Choice);
impl Model for Planner {
    fn decide(&mut self, _: &Context) -> Result<Choice, String> {
        Ok(self.1.clone())
    }
    fn plan(&mut self, ctx: &Context) -> Result<DecisionPlan, String> {
        let offered = ctx.chat.as_ref().and_then(|chat| chat.topic.as_ref());
        let topic = match self.0 {
            Pick::Omit => None,
            Pick::Unclear => offered.cloned(),
            Pick::Position(position) => {
                let anchor = position
                    .checked_sub(1)
                    .and_then(|index| offered?.candidates.get(index))
                    .ok_or("selection outside the offered set")?;
                Some(TopicView {
                    resolution: TopicResolution::Selected,
                    candidates: vec![anchor.clone()],
                })
            }
        };
        Ok(DecisionPlan {
            reply_to: Default::default(),
            meaning: None,
            tool: None,
            commitments: vec![],
            topic,
            knowledge: None,
            choice: self.1.clone(),
            learning: vec![],
            model: Some(ModelCall {
                profile: "fixture".into(),
                provider: "synthetic".into(),
                requested_model: "test".into(),
                returned_model: None,
                template: "topic-choice".into(),
                max_output_tokens: 32,
                temperature: None,
                reasoning_effort: None,
                usage: TokenUsage::default(),
            }),
        })
    }
}

pub(super) fn delivered(s: &mut Subject, id: &str) {
    s.decide(
        id,
        &now(s),
        &mut Planner(Pick::Omit, Choice::Reply("At dusk.".into())),
    )
    .unwrap();
    s.dispatch(id, &now(s), &mut Fixed).unwrap();
    assert!(matches!(
        s.trace().last().unwrap().stage,
        Stage::Receipt(Receipt::Delivered(_))
    ));
}

pub(super) fn recent(id: &str, answer: bool) -> TopicCandidate {
    TopicCandidate {
        anchor: anchor(id, answer),
        basis: TopicBasis::Recent,
    }
}

fn candidate_window() -> Subject {
    let mut s = planned_subject();
    say(&mut s, "old", "u1", "Sam", "trail", None);
    say(&mut s, "north", "u2", "Sam", "north", None);
    say(&mut s, "music", "u3", "Nora", "music", None);
    say(&mut s, "east", "u1", "Sam", "east", None);
    quote(&mut s, "north-quote", "north", false);
    s
}

#[test]
fn language_punctuation_names_and_repetition_never_reorder_or_filter_the_window() {
    for text in [
        "@Sam 你好！明天下午三点，去看Orion星图，ORION 123？",
        "Hello @Sam, thanks! 3pm 123",
        "今天去滑雪吗",
        "明天去游泳吗",
        "a 2 天",
        "我刚才说的那个呢？",
        "Tell me more.",
        "那什么时候开门？",
        "那要带什么？",
        "How do we get there?",
        "Which one?",
        "它今天不吃饭了",
        "It stopped eating.",
        "我之前去游泳了",
        "那",
        "明天几点吃饭？",
        "Thanks!",
        "Weather today?",
        "It is great!",
        "它真棒！",
        "？!…",
        "¿Dónde?",
        "بعد ذلك",
        "trail trail trail",
    ] {
        let mut s = candidate_window();
        say(&mut s, "turn", "u1", "Sam", text, None);
        let chat = s.context("turn", now(&s).0).chat.unwrap();
        assert_eq!(
            identities(&chat.history),
            [
                ("old", false),
                ("north", false),
                ("music", false),
                ("east", false),
                ("north-quote", false)
            ]
        );
        assert!(chat.thread.is_none() && chat.referenced.is_none());
        let offered = chat.topic.unwrap();
        assert_eq!(offered.resolution, TopicResolution::Ambiguous);
        assert!(offered.valid_for_history(&chat.history));
        assert_eq!(
            offered.candidates,
            [
                recent("north-quote", false),
                recent("east", false),
                recent("music", false)
            ]
        );
        assert!(!Transcript::new(&s, &scope(), None).has_topic("turn"));
    }
}

#[test]
fn only_an_explicit_planner_choice_links_identical_input_to_an_eligible_root() {
    for (pick, expected) in [
        (Pick::Omit, None),
        (Pick::Unclear, None),
        (Pick::Position(1), Some("north-quote")),
        (Pick::Position(2), Some("east")),
        (Pick::Position(3), Some("music")),
    ] {
        let mut s = candidate_window();
        say(&mut s, "turn", "u1", "Sam", "同一句话。", None);
        s.decide("turn", &now(&s), &mut Planner(pick, Choice::Silence))
            .unwrap();
        let decision = s.trace().last().unwrap();
        assert_eq!(decision.evidence.len(), 6);
        assert_eq!(decision.topic.is_some(), !matches!(pick, Pick::Omit));
        if let Pick::Unclear = pick {
            assert_eq!(
                decision.topic.as_ref().unwrap().resolution,
                TopicResolution::Ambiguous
            );
            assert_eq!(
                decision.offered_topics.as_ref().unwrap().candidates.len(),
                3
            );
        }
        let view = Transcript::new(&s, &scope(), None);
        let selected = view.selected_follow_up("turn");
        assert_eq!(selected.is_some(), expected.is_some());
        if let Some(id) = expected {
            let topic = decision.topic.as_ref().unwrap();
            assert_eq!(topic.resolution, TopicResolution::Selected);
            assert_eq!(topic.candidates, [recent(id, false)]);
            let lines = selected.unwrap().0;
            assert_eq!(lines.last().unwrap().event, "turn");
            assert!(lines.last().unwrap().reply_to.is_none());
            assert!(lines.iter().any(|line| line.event == id));
            assert_eq!(
                lines.iter().any(|line| line.event == "north"),
                id == "north-quote"
            );
            assert!(lines.iter().all(|line| line.event != "old"));
        }
        say(&mut s, "following", "u1", "Sam", "next", None);
        let next = s.context("following", now(&s).0).chat.unwrap();
        assert_eq!(next.history.len(), 6);
        let offered = next.topic.unwrap();
        assert_eq!(offered.candidates[0], recent("turn", false));
        if let Some(id) = expected {
            assert!(!offered.candidates.iter().any(|c| c.anchor.event == id));
        }
    }
}

#[test]
fn unavailable_alternatives_and_hidden_parents_invalidate_earlier_topic_choices() {
    let mut s = candidate_window();
    say(&mut s, "turn", "u1", "Sam", "same", None);
    s.decide(
        "turn",
        &now(&s),
        &mut Planner(Pick::Position(2), Choice::Silence),
    )
    .unwrap();
    assert!(
        Transcript::new(&s, &scope(), None)
            .selected_follow_up("turn")
            .is_some()
    );
    // An operator-enforced hold on another offered root also hides its child.
    s.social.holds.insert("north".into(), String::new());
    let view = Transcript::new(&s, &scope(), None);
    assert!(view.selected_follow_up("turn").is_none());
    assert!(!view.has_topic("turn"));
    say(&mut s, "next", "u1", "Sam", "same", None);
    let chat = s.context("next", now(&s).0).chat.unwrap();
    for hidden in ["north", "north-quote"] {
        assert!(chat.history.iter().all(|line| line.event != hidden));
        assert!(
            chat.topic
                .as_ref()
                .unwrap()
                .candidates
                .iter()
                .all(|c| c.anchor.event != hidden)
        );
    }
    quote(&mut s, "cannot-quote", "north-quote", false);
    unavailable(&s, "cannot-quote");
    assert!(
        s.context("cannot-quote", now(&s).0)
            .chat
            .unwrap()
            .topic
            .is_none()
    );
}

#[test]
fn one_offered_root_is_unconfirmed_and_only_the_offered_direction_is_selectable() {
    let mut s = planned_subject();
    say(&mut s, "first", "a", "A", "first", None);
    delivered(&mut s, "first");
    say(&mut s, "second", "b", "B", "first", None);
    let c = s.context("second", now(&s).0);
    let topic = c.chat.as_ref().unwrap().topic.as_ref().unwrap();
    assert_eq!(topic.resolution, TopicResolution::Ambiguous);
    assert_eq!(topic.candidates, [recent("first", true)]);
    let mut proposed = Planner(Pick::Position(1), Choice::Silence)
        .plan(&c)
        .unwrap();
    assert!(s.validate_plan(&proposed, &c).is_ok());
    proposed.topic.as_mut().unwrap().candidates[0]
        .anchor
        .from_subject = false;
    assert!(s.validate_plan(&proposed, &c).is_err());
    let mut unbound = Planner(Pick::Position(1), Choice::Silence)
        .plan(&c)
        .unwrap();
    unbound.model = None;
    assert!(s.validate_plan(&unbound, &c).is_err());
    s.decide(
        "second",
        &now(&s),
        &mut Planner(Pick::Omit, Choice::Silence),
    )
    .unwrap();
    assert!(!Transcript::new(&s, &scope(), None).has_topic("second"));
}
