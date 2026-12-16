use super::*;
use crate::{
    RecallTarget, ToolResult,
    store::{MemoryQuery, recall::TurnRecall},
};
use aionema_memory::long_term::*;

fn context() -> Context {
    let scope = chat_scope();
    let mut ctx = chat_context(&scope);
    ctx.chat.as_mut().unwrap().recall = Some(TurnRecall {
        meta: Default::default(),
        trace: RecallTrace {
            schema: CONTRACT,
            authority: Authority {
                partition: Partition {
                    life_id: serde_json::from_str(r#""defd6fe2-5d04-4ac7-a2d5-76d6333d9220""#)
                        .unwrap(),
                    branch: "private-branch".into(),
                    scope,
                },
                purpose: Purpose::Planning,
                authorization: 4,
                recipient: "private-recipient".into(),
                index_generation: 2,
                watermark: 8,
            },
            candidates: vec![],
            channels: [None; 7],
            operation: Operation::Search,
            trigger: Trigger::Explicit,
            empty: None,
            tokens: 10,
            elapsed_ms: 0,
        },
        results: vec![RecallResult {
            key: RecordRef {
                id: "private-key".into(),
                version: 3,
            },
            evidence: vec![EvidenceRef::new("private-source", Direction::Incoming, 2)],
            parents: vec![],
            item: Recollection {
                ticket: 1,
                kind: MemoryKind::Semantic,
                summary: "The lantern was blue.".into(),
                provenance: Provenance::Observation,
                when: None,
                participation: Direction::Incoming,
                disputed: false,
                certainty: 8000,
                mention: true,
            },
        }],
    });
    ctx
}

fn model(name: &str) -> ApiModel {
    let mut p = profile("openai_compatible");
    p.base_url = Some("http://127.0.0.1:1/v1".into());
    ApiModel::connect(name, p, vec![chat_scope()], |_| None).unwrap()
}

fn parse(ctx: &Context, value: Value) -> Option<MemoryQuery> {
    let (choice, learning, knowledge, topic, commitments, request, _, _) =
        wire::chat_candidate(&value.to_string(), None).unwrap();
    assert_eq!(choice, Choice::Silence);
    assert!(
        learning.is_empty() && knowledge.is_none() && topic.is_none() && commitments.is_empty()
    );
    MemoryQuery::parse(ctx, &request.unwrap())
}

#[test]
fn memory_and_plugin_selectors_cannot_impersonate_one_another() {
    let ctx = context();
    for op in Operation::ALL {
        let mut args = json!({"query":"lantern","from_ms":1,"until_ms":4,"kind":"semantic","limit":1,"ticket":1});
        if op == Operation::Person {
            args["person"] = json!("self");
        }
        if op == Operation::Evidence {
            args = json!({"ticket":1,"limit":1});
        }
        let q = parse(
            &ctx,
            json!({"choice":"memory","operation":op.tool(),"arguments":args}),
        )
        .unwrap();
        assert_eq!(q.operation, op);
        assert_eq!(q.ticket, Some(1));
        assert_eq!(
            q.kind,
            (op != Operation::Evidence).then_some(MemoryKind::Semantic)
        );
        assert_eq!(q.limit, 1);
    }
    for fields in [
        json!({"source":"private-source"}),
        json!({"scope":"other"}),
        json!({"speaker":"Pat"}),
        json!({"ticket":2}),
        json!({"ticket":0}),
        json!({"ticket":null}),
        json!({"limit":5}),
        json!({"limit":0}),
        json!({"path":"../other"}),
        json!({"person":"private-account"}),
        json!({"history":[0]}),
        json!({"history":[1,1]}),
        json!({"from_ms":5,"until_ms":5}),
        json!({"kind":"plugin"}),
        json!({"sql":"query"}),
    ] {
        assert!(
            parse(
                &ctx,
                json!({"choice":"memory","operation":"memory.search","arguments":fields})
            )
            .is_none()
        );
    }
    for choice in [
        json!({"choice":"tool","tool":usize::MAX,"arguments":{}}),
        json!({"choice":"memory","tool":1,"operation":"memory.search","arguments":{}}),
        json!({"choice":"memory","operation":"memory.evidence","arguments":{}}),
        json!({"choice":"memory","operation":"memory.search","arguments":{}, "learn":[]}),
        json!({"choice":"memory","operation":"demo.search","arguments":{}}),
    ] {
        assert!(parse(&ctx, choice).is_none());
    }
}

#[test]
fn only_the_public_view_and_current_tickets_cross_the_model_boundary() {
    let mut ctx = context();
    let mut planner = model("fixture");
    let payload = |model: &ApiModel, ctx: &Context| -> Value {
        let (_, _, raw) = model.planner_payload(ctx).unwrap();
        for secret in [
            "private-branch",
            "private-recipient",
            "private-source",
            "private-key",
        ] {
            assert!(!raw.contains(secret));
        }
        serde_json::from_str(&raw).unwrap()
    };
    let body = payload(&planner, &ctx);
    assert_eq!(body["chat"]["memory_tools"].as_array().unwrap().len(), 8);
    assert_eq!(body["chat"]["recollections"][0]["ticket"], 1);
    let chat = ctx.chat.as_mut().unwrap();
    chat.recall_target = Some(RecallTarget::SelfSpeaker);
    assert!(!ctx.allows_planner_tools());
    let personal = payload(&planner, &ctx);
    assert!(personal["chat"]["tools"].is_null());
    assert!(
        personal["chat"]["memory_tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|op| op == "memory.person")
    );
    ctx.chat.as_mut().unwrap().tool_result = Some(ToolResult {
        scope: ctx.question.scope.clone(),
        plugin: "@memory".into(),
        name: "memory.search".into(),
        arguments: json!({}),
        text: "ok".into(),
    });
    let second = payload(&planner, &ctx);
    assert_eq!(
        second["chat"]["tool_result"],
        json!({"operation":"memory.search","status":"ok"})
    );
    assert!(second["chat"]["memory_tools"].is_null());
    let writer = crate::store::chat_roles::Replyer {
        version: 1,
        invalidated: false,
        target: Some(crate::store::binding::ModelRef {
            name: "writer".into(),
            provider: "openai_compatible".into(),
            generation: "one".into(),
            model: "test-model".into(),
        }),
    };
    planner = planner.with_replyer(writer, model("writer")).unwrap();
    planner
        .begin_reply(Some("Use only this authorized observation"))
        .unwrap();
    let data = planner
        .writer_payload(planner.active_writer().unwrap(), &ctx)
        .unwrap();
    let writing: Value = serde_json::from_str(&data).unwrap();
    assert_eq!(
        writing["chat"]["tool_result"],
        second["chat"]["tool_result"]
    );
    assert_eq!(
        writing["chat"]["recollections"],
        second["chat"]["recollections"]
    );
    assert!(writing["chat"]["memory_tools"].is_null());
    ctx.chat
        .as_mut()
        .unwrap()
        .tool_result
        .as_mut()
        .unwrap()
        .plugin = "demo.plugin".into();
    assert!(planner.authorize_context(&ctx).is_err());
}

#[test]
fn hidden_and_unresolved_turns_use_authority_not_words_to_offer_memory() {
    let planner = model("fixture");
    let mut ctx = context();
    for target in [RecallTarget::Ambiguous, RecallTarget::Unknown] {
        ctx.chat.as_mut().unwrap().recall_target = Some(target);
        assert!(crate::store::tools::memory::menu(&ctx).is_empty());
    }
    ctx.chat.as_mut().unwrap().recall_target = None;
    let menu = crate::store::tools::memory::menu(&ctx);
    assert!(!menu.is_empty());
    for text in ["Please keep this private.", "继续", "?", "∮"] {
        ctx.question.text = text.into();
        assert_eq!(crate::store::tools::memory::menu(&ctx), menu);
    }
    let ctx = chat_context(&chat_scope());
    let (_, instructions, data) = planner.planner_payload(&ctx).unwrap();
    assert!(!instructions.contains("memory_tools"));
    assert!(!data.contains("memory_tools"));
}
