# Reproduce the star-chart baseline

[简体中文](research.zh-CN.md) · [Docs](../README.md)

The question is whether an unaddressed invitation reaches the subject before the topic closes. Compare two attention policies on the same synthetic stream. The clock, event order and response for each model call are fixed. The subject sees only delivered events in authorized scopes.

## Edit a research branch in the console

1. Sign in as an authorized administrator. Select a conversation with learned material or indexed pictures, open **Learning → Start research**, and name the experiment. This freezes a scoped checkpoint for a 30-minute session bound to this administrator login.
2. Open an expression, jargon entry, sticker, person profile or memory. Edit its label or value, give a reason and select **保存到分支**. Stickers also accept a replacement image. The lookup key of a native fact stays fixed. The original source messages, operator and revisions are available in the detail view.
3. Choose **预览分支** to inspect the assembled input locally. **调用模型一次** sends the authorized branch input to the external model bound to this LifeId. The trial uses a simulated sender. Closing research mode revokes edit rights. Ordinary chat uses the mainline catalog.
4. To apply one saved edit to the mainline, choose **预览主线修订**. The host briefly pauses writes in that conversation and displays the before and after values. Select **取消并恢复写入** to release the pause, or **提交到主线** to confirm. The preview expires after 60 seconds or when the research session ends. A version conflict requires a fresh preview. The LifeId and prior revision remain available after repair.

![A scoped mainline repair preview](../../assets/screens/research.png)

### Choose a branch for your experiment

A research branch keeps the same LifeId and grants temporary access to compare material or simulated inputs at a checkpoint in the selected conversation. An independent child gets a new LifeId. To compare parent and child, record both LifeIds, the fork revision, starting personality, source versions, subsequent conversations and withdrawals. [Create a life branch](chat.en.md#life-branches)

To continue from the parent checkpoint, the parent’s entire eligible personality history must come from the selected local conversation. The creator’s own selected entries must cover every observation. An observation from another conversation or another participant prevents continuation from that checkpoint. **Ethos5M 初态** lets the child start from the model’s initial state without those inheritance requirements. [Choose a starting state](chat.en.md#branch-personality)

<a id="source-access"></a>

## Compare disabled, receive-only and paused chats

Create two synthetic topics in one group from an empty ledger. Keep the same Life and model, change access for one topic, and compare the inbox, learning catalog, model requests and receipts with the other topic. Use a temporary reply pause as the control.

```sh
cargo test --locked -p aionema-runtime --features ethos5m --lib access::
cargo test --locked -p aionema-gateway --features ethos5m --test console -- sources:: disabled_onebot_source
```

Receive-only input can teach an expression locally without an external call or a delivery. A pause still permits external planning. Disabled sources skip new images while earlier receipts and recalls remain available. Revoking and immediately restoring access must invalidate an old draft. Compare strict reservations, reported tokens and confirmed deliveries separately. [Source access](chat.en.md#source-access)

<a id="participation"></a>

## Verify daily pacing and delivery receipts

Run the synthetic tests from the repository root in the `0.1.0-alpha.25` development source. The fixtures use temporary Lives, a loopback model endpoint and mock platform credentials.

```sh
cargo test --locked -p aionema-runtime --lib store::participation::
cargo test --locked -p aionema-gateway --test console participation::
```

Use **Chat → Reply log** to connect each source message with the planner’s choice and the delivery outcome. For ordinary unaddressed messages held by the interval or daily limit, verify that the host retains the message and counts the external planning attempt. Compare addressed replies, the quota shared across topics in one group, and the separate direct-chat interval. Redelivery of an inbound message preserves the original record and leaves the model and sender call counts unchanged.

Distinguish a planner’s decline, a platform rejection and an uncertain receipt. **Reply held** shows that the model chose to reply and the host stopped delivery. After a bridge handoff, the trusted adapter can confirm the original action even if the chat has since been paused. The same record moves from uncertain to delivered. Compare usage within the same UTC day and track planning attempts with incomplete token reports separately.

Check write authorization against the LifeId, policy version, revoked logins, and active research session. Also test a policy change while a model request is in flight. Moving to a different chat while the research grant is active still blocks writes to the daily Life-wide policy. Close research mode and refresh before changing it. [Console controls](chat.en.md#participation) · [Synthetic HTTP tests](../../crates/aionema-gateway/tests/participation/mod.rs)

<a id="catalog-filters"></a>

## Distinguish filtering, source text and new learning

Run these synthetic cases from the `alpha.25` source tree. The gateway needs Python 3.10 or later to exercise the [example filter](plugins.en.md#catalog-filters).

```sh
cargo test --locked --offline -p aionema-runtime --lib filter_projections
cargo test --locked --offline -p aionema-gateway --features ethos5m --test console plugins::filters
```

- Include a slang entry in consolidation. Compare `chat.learned`, `consolidated` and `chat.history` with the filter off and on. One omission removes the item version from both recommendation lists. Authorized original wording stays visible. Apply a research correction and check the version in the next request.
- Turn learning and recommendations off independently. Check policy at observation and commitment. Invalid quotes, unsupported items and proposals for disabled categories stay out of filter input. Direct definitions still follow local learning settings.
- Compare retained recall and proposal counts with actual writes and delivery. A hidden sticker cannot be sent from a history reference. Restart to verify the policy persists, then erase the source and verify removal of its dependent entries.

<a id="maibot-rpc"></a>

## Verify adapter communication and grants

Run from the source root with Python 3.10 or later.

```sh
python3 -B -S -m unittest discover -s crates/aionema-gateway/python
cargo test --locked --offline -p aionema-gateway --features ethos5m --lib web::plugins
```

The [adapter](plugins.en.md#maibot-rpc) uses the common fields of [MaiBot 1.3.19 framing](https://github.com/Mai-with-u/MaiBot/blob/c6429547af711555e3d4d1b8d04b413572cb616c/src/plugin_runtime/transport/base.py) and [1.4.9 envelopes](https://github.com/Mai-with-u/MaiBot/blob/8bcdd666dc6e490b41cadf0dd31532882bdea623/src/plugin_runtime/protocol/envelope.py). A four-byte big-endian prefix gives the message size. The payload supports string keys, numbers, booleans, nulls, lists and maps. Images use Base64. Static inspection parses source independently of worker execution.

Compare registration, health and invocation across both versions. Have a command read history and request a generation, then check a separate blocking hook. Exercise mismatched IDs, duplicate keys, invalid sizes, failed services and unconfirmed shutdown. The findings cover the mapped components and local transport subset.

<a id="command-images"></a>

## Verify image replies from plugins

Use Python 3.10 or later and run `cargo test --locked --offline -p aionema-gateway --features ethos5m --test console -- plugins::images platforms::plugin_image` at the `alpha.25` source root.

The [Sparkline command](plugins.en.md#command-images) renders the same series into a PNG. Compare media before and after preview, the delivered chart, a second source, the sticker catalog and a restored archive. Erasing the command removes access to the chart in the original chat. Submitting the same inbound event twice to each local OneBot and Telegram fixture produces one image and caption per platform.

<a id="plugin-history"></a>

## Inspect what a recap can read

Run these local cases at the root of the `alpha.25` source tree. The second requires Python 3.10 or later.

```sh
cargo test --locked --offline -p aionema-runtime --lib store::plugins::tests
cargo test --locked --offline -p aionema-gateway --features ethos5m --test console plugins::history
```

Receive one line while the source is receive-only and another after enabling delivery. Only the second qualifies. Save a derived value, read it with a second command and recall the source. Check that the retained value and pending reply are invalidated. Compare preview, first invocation and redelivery of [Catch up](plugins.en.md#plugin-history). The mock model receives only the current chat’s greeting and its delivered answer. Erasing the greeting removes the derived recap from the timeline.

<a id="model-service"></a>

## Account for generation from a command

With Python 3.10 or later, run `cargo test --locked --offline -p aionema-gateway --features ethos5m --test console plugins::generation` from the `alpha.25` source root. The fixture uses disposable Lives, the [Field note command](plugins.en.md#model-service) and loopback providers.

1. Preview a command, then submit the same event twice. Compare OpenAI Responses, compatible Chat Completions and Gemini. Preview makes zero requests, and the duplicate events produce one generation. Check generation and delivery separately in **Reply log**.
2. Disable and re-enable the plugin before the response arrives. The original request still costs 16 tokens, and its result is discarded. Compare a confidential command, which makes no model request.
3. Set the daily allowance to 140. Reserve 12 input and up to 128 output tokens, then settle 16. The remaining 124 cannot cover an identical generation. Count token estimates separately from generations.

<a id="planner-tools"></a>

## Separate tool selection from the final answer

Run these offline cases from the `alpha.25` source tree. The gateway cases need Python 3.10 or later on the host to exercise the worker. They use temporary Lives, real Python processes and loopback providers.

```sh
cargo test --locked --offline -p aionema-runtime --features ethos5m --lib store::tools::tests
cargo test --locked --offline -p aionema-gateway --features ethos5m --test console plugins::tools
```

1. Compare OpenAI Responses, compatible Chat Completions and Gemini. All three carry Aionema’s JSON planning contract. The first request offers `chat.tools`. A choice of `{"choice":"tool","tool":1,"arguments":{}}` selects the first zero-argument tool. The next request retains the original question and includes the selected `chat.tool_result` without another menu.
2. Inspect the first call, read-only execution, second call and final choice, including silence. Arguments and output travel in memory for this turn. The host records call metadata and source dependencies. The final choice cannot propose learning, knowledge or commitment updates. Compare a regular single-call turn.
3. Strict scheduling settles the first generation, then quotes the second request with its actual result. The sample spends 6 tokens and reserves another 17. A turn limit of 23 allows the continuation. A limit of 22 stops it. Each call consumes a separate daily and group allowance. Compare **Reply log** and **Sources & usage** across duplicate delivery, worker failure, a grant change and recall. These checks cover protocol behavior. Measure selection quality separately on a live model. [Usage guide](plugins.en.md#planner-tools)

<a id="commitments"></a>

## Check timing and ownership of commitments

Run the [proactive tests](#initiative) below on the `alpha.25` source build. Compare two items due together, rescheduling one, matching display names on different accounts, source recall and administrator cancellation. Observation time comes from the host clock. Ordinary planning requests offer the current account’s editable items in this source under `chat.commitments`. A timer offers only the selected item.

- The planner can propose up to four changes in the ordinary call. A new task’s `item` and its time phrase `when` must come from the incoming message. An update addresses a one-based position in the offered list. Compare mismatched labels and times, truncated dates, invented tasks and ambiguity. A source retains up to 64 records, with up to 12 editable items per account.
- Exercise ordinary and strict scheduling. Revoke permission after claim and before generation and verify that neither counting nor generation receives the context. Compare cancellation after generation and before delivery. Record the proactive allowance, provider calls and confirmed deliveries separately. The scripted model checks the flow. Measure extraction accuracy separately with a live model.

<a id="initiative"></a>

## Check proactive timing and evidence

Compare two synthetic trajectories locally. Begin with `wait`, restart the host and verify a single follow-up on the same input. Then begin with a confirmed text reply or `silence` and allow one opening after inactivity. Either planning opportunity can end in silence.

```sh
cargo test --locked -p aionema-runtime --features ethos5m --lib initiative
cargo test --locked -p aionema-gateway --features ethos5m --test console initiative
```

Inspect `question.kind.type = initiative`, its source `anchor`, `reason` and deadline. A timer has no new member text and adds no Ethos5M observation. The planner uses the current authorized personality state. A follow-up uses the quoted conversation, while an opening uses recent eligible lines in the same chat. Compare recall, revocation, an explicit answer from another member, midnight UTC, competing writers and archive restoration. The local platform fixtures do not measure disruption in a real group. [Proactive settings](chat.en.md#initiative)

<a id="message-bursts"></a>

## Verify consecutive messages and delivery

Use a fixed clock to test the wait after planning, restart and early delivery attempts. Then overlap three requests against the loopback host. Check for three planning calls, two retired drafts and a single handoff. Compare identical names with different account IDs, separate forum topics, different addressed states and the two sides of a quote. Use a zero wait as the control.

```sh
cargo test --locked -p aionema-runtime --lib participation::tests::burst
cargo test --locked -p aionema-gateway --test console burst_wait
```

[Chat settings](chat.en.md#message-bursts)

<a id="topic-clues"></a>

## Compare unquoted follow-ups with explicit replies

Run the synthetic cases in the `alpha.25` source build. A scripted loopback model lets you inspect the planner input and the host’s handling of its choice. Measure live model accuracy separately.

```sh
cargo test --locked -p aionema-runtime --features ethos5m --lib -- dialogue:: topic
cargo test --locked -p aionema-gateway --features ethos5m --test console threads::topics
```

- Insert 13 unrelated messages in one group. Compare a repeated phrase, a pronoun alone and an explicit reply. Include matching display names on different accounts, a separate forum topic, duplicate delivery and a signed recall. Record planning calls, history and [Topic clues](chat.en.md#topic-clues).
- Without a quote, the host matches the first 512 characters of each of the 120 most recent eligible lines in that source. Adjacent Chinese characters, English words, account continuity and recency can suggest up to three candidates sharing a 12-line history budget. Paraphrases can slip through. When no clue emerges, the host uses recent history.
- The existing planning call carries candidates in `chat.topic`. The top-level response field `topic` can select a one-based integer position, start a new discussion with `"new"` or leave the question open with `"unclear"`. A selection creates no platform quote. Recall a candidate and restart to check that the old choice no longer affects planning.

<a id="reply-threads"></a>

## Verify explicit replies and thread context

Run these tests in the `0.1.0-alpha.25` development source. The current public download is `0.1.0-alpha.24`. The fixtures use temporary Lives, a loopback model, and signed mock OneBot events.

```sh
cargo test --locked -p aionema-runtime --lib dialogue::
cargo test --locked -p aionema-gateway --test console threads::
```

In the external planner payload, inspect `chat.referenced` for the direct target. `chat.history` contains up to 12 lines and should retain available ancestors when unrelated discussion intervenes. Compare the full `event`, `from_subject` and original `speaker`. A member’s message and the Life’s confirmed reply can share one event ID. Members with the same display name have separate speaker IDs.

`chat.thread.resolution` is `linked` for a resolved chain, `partial` for an available target with a gap in its ancestry, or `unavailable` when the target cannot be used. `truncated` indicates that the history limit was reached. With an administrator session, request `GET /api/rooms/{room}/thread?event=<event>&from_subject=<true|false>` to verify the anchor and up to 50 thread entries.

The fixtures check rejection of foreign, unknown, unconfirmed and erased targets. An unchanged retry preserves the original record. Reusing the message ID with a different anchor conflicts. A new OneBot message can still be received after a signed recall, and the planner context excludes the withdrawn source. [Synthetic HTTP tests](../../crates/aionema-gateway/tests/threads/mod.rs)

<a id="visual-memory"></a>

## Check visual recall and source permissions

Run these tests from the repository root. The console tests use temporary Lives, synthetic images and a loopback server with separate profiles for vision, text embeddings, image embeddings and planning. They require no provider credentials or messaging accounts.

```sh
cargo test -p aionema-gateway --locked --test console visual::
cargo test -p aionema-runtime --locked --lib store::visual::
```

| Question | What to inspect |
| --- | --- |
| Can a paraphrase retrieve the original image? | The vision fixture returns `NORTH-417`. Once the source leaves the planner’s 12-message history, a local search for `rendezvous` finds nothing. Asking `Which rendezvous venue?` in chat retrieves the source through a predefined vector match. Compare the event ID and caption in the planner’s `chat.pictures` with the reply sources. |
| Does the same image stay separate across chats? | Two rooms receive identical bytes. The digests match, while observations, captions and events remain separate. Looking up the first event ID in the second room returns no record. |
| What happens when access or the budget changes? | Revoking access during a vision request prevents a late result from entering the index. Lowering the daily limit below the calls already used preserves the index, its keyword matches and the day’s usage. |
| What happens when a source is withdrawn? | A OneBot v11 recall cancels a turn waiting for its image. Runtime tests check confidentiality holds, corrections and withdrawals, including validation of the evidence behind queued replies. |

The fixtures supply fixed text and vectors to test how evidence reaches the planner. For a live model study, record service versions, task fingerprints, vector dimensions, calls, recognition errors and retrieval hits separately. Distinguish evidence available during planning from records indexed later. Visual permissions, rebuild jobs and derived indexes stay on the daily host. Native Life archives can carry eligible image receipt records. A rebuild requires separate confirmation after restoration. [Console tests](../../crates/aionema-gateway/tests/visual/mod.rs) · [Ledger tests](../../crates/aionema-runtime/src/store/visual/tests.rs) · [Service scope and waiting times](providers.en.md#visual-memory)

### Check similar image results

Use synthetic images in two chats. In one chat, send the same file twice with different captions, plus a distinct file. In the other chat, send a copy of the first file. Select **Find similar images** on the first record. Compare the event IDs and captions in the response to `GET /api/rooms/{room}/pictures?similar=<event>`. The repeated file in the same chat returns `same_file`. The selected event and the other chat’s copy are excluded.

With **Similar image search** authorized, use preset image vectors above and below the 0.85 cosine threshold. Inspect `visual_similarity` and `similarity_milli` for a distinct file above the threshold and verify that searching leaves the provider call count unchanged. Disable the image option and repeat the query. The same-file result, descriptions and text vectors remain. This checks provenance, thresholds and authorization. Estimating retrieval quality requires labeled pairs and a separate evaluation.

### Check a historical index rebuild

Run these synthetic tests in a checkout of `v0.1.0-alpha.24`.

```sh
cargo test -p aionema-gateway --locked --test console visual::rebuild::
```

- Send synthetic images before authorization, then preview the latest eligible image in one authorized chat. Check that the preview, a wrong token and an unconfirmed start make zero model calls. After completion, check local search, the original message in ordinary reply sources and a new preview showing zero gaps and calls.
- Use two earlier images that need only descriptions and a daily limit of one call. Restart after the job reaches the limit, raise the limit and resume. Check that previous usage carries over and the batch becomes searchable on completion.
- Hold a loopback vision response, cancel the job and release the response. Check that the late result stays unpublished and that replaying the old start request makes zero new calls.

These fixtures test permissions, call accounting, publication and provenance. Recognition accuracy and live retrieval quality require a separate evaluation. [Rebuild steps](chat.en.md#visual-rebuild) · [HTTP fixtures](../../crates/aionema-gateway/tests/visual/rebuild.rs)

<a id="visual-corrections"></a>

### Verify visual corrections

Open an image in a research branch and save a revised OCR observation. Compare **Mainline history**, **Branch history** and the **Simulate preview** result. The preview uses the selected source and saved branch version locally. The mainline search uses its current published version until you confirm **Apply to mainline**. [Console steps](chat.en.md#visual-corrections)

```sh
cargo test -p aionema-gateway --locked --test console visual::corrections::
```

The loopback fixtures check frozen sources, version conflicts and separate confirmation. After confirmation, keyword search finds the revised OCR. The index keeps the image vector and drops the stale text vector. Later model requests exclude replies that used the superseded observation. The fixtures also check independent copies and confirm that cancellation, branch closure and a signed OneBot recall invalidate a pending confirmation. [HTTP fixtures](../../crates/aionema-gateway/tests/visual/corrections.rs)

<a id="personality-study"></a>

## Compare two personality states on the same invitation

“We're watching meteors on the north slope this Saturday. Want to join us?” What would change if Aionema read that invitation with an earlier personality state? This experiment measures one local Ethos5M transition. It makes no language model call and never posts the invitation.

1. [Enable Ethos5M](ethos.en.md#live-personality) for a test life. Collect at least two eligible observations in the same conversation you plan to study. Daily messages use the external planner and can incur charges. The [daily readout panel](ethos.en.md#state-readout) counts observations across all conversations of this LifeId.
2. Start research mode in the selected conversation, name the branch and open **人格干预**. Use the conversation, checkpoint and observation count shown here. The trial replays only authorized observations in that conversation through the checkpoint. Other conversations and later messages stay outside the trial.
3. Select **换入较早状态** and enter 1 to use the state after the first observation. Select **填入示例**, enter the reason, confirm and run. The invitation accepts up to 1,024 UTF-8 bytes and the reason up to 160 characters.
4. The change column subtracts the control from the treatment. Open **查看操作审计与回滚点** to compare SHA-256 hashes of the starting state, shared input and control result across runs. Each run starts independently at the same checkpoint.

![Eight readings and paired differences on a simulated invitation](../../assets/screens/personality-study.png)

| Intervention | Change applied to the simulated step |
| --- | --- |
| Clear fast weights | Set the previous matrix P to zero. Allow updates during the step. |
| Freeze slow writes | Set the slow write cap to zero, preserving the previous value. |
| Mask affect | Zero the affect state before the step and leave the other layers intact. |
| Use an earlier state | Replace the full state with one from an earlier observation. Indices start at 1 and must precede the final observation. |

Both arms use the same simulated invitation, identical retrieval results from the selected conversation and zero elapsed time. The daily personality incorporates authorized experiences across conversations in ledger order, so its readings can differ from this isolated replay. The uncalibrated readings cannot establish whether the planner would accept the invitation. Each branch holds up to 32 records with the operator, reason, sample hash, readings and state hashes. The host discards the simulated text. Keep private content out of the reason.

Closing research mode ends access. Life archives exclude the trial records. Withdrawal, confidentiality changes or corrections that invalidate the observation prefix clear affected comparisons. If a grant or checkpoint changes, review the room in daily mode and start a fresh branch. Trials leave daily personality unchanged.

## Reproduce the run

From a checkout of this repository, use Rust 1.85 or newer and a C compiler. Fetch the locked dependencies once, then run offline.

```sh
cargo fetch --locked
cargo run --offline --locked -p aionema-research --bin aionema-replay
cargo test --offline --workspace --locked
```

Star-chart fixture v1 has SHA-256 `08d41c7b8d7fd50fb1ee5601afc836e145da2478940930708281154b0ef7195a`. The hash covers the birth profile, events, environment steps and fixed outputs. Each run allocates a fresh LifeId. Compare the traces, evidence IDs and totals across runs. [Synthetic fixture](../../crates/aionema-research/src/star_chart.rs)

| Policy | Nominated | Gated | Model calls | Input bytes | Declined | Chose silence | Expired | Simulated deliveries |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| MentionsOnly | 3 | 1 | 3 | 955 | 1 | 1 | 1 | 0 |
| Relevant | 4 | 0 | 4 | 1,552 | 1 | 1 | 1 | 1 |

Input bytes measure the serialized context passed to the fixed provider. Each run also contains one event withheld by the environment. Expiry here counts the queued reply overtaken by another group member’s answer.

## Audit one decision

1. Find the `nominated` and `decision` rows for `chart-question` under `Relevant`. Their evidence list contains `chart-question` and `correction`. The correction is version 2 of the group promise.
2. Follow the `receipt` row to `mock/chart-question`. The private promise uses the same lookup key in another conversation. Its event ID stays outside the group decision.
3. Follow `timing` to the `answered` stage. A reply was prepared, then suppressed after `already-answered` arrived. The environment also records `lost`, which has no subject trace.
4. Compare the `Totals` rows. The extra call and delivered reply under `Relevant` belong to the unaddressed question. This fixed-output comparison measures the attention and delivery path. Testing whether a changed memory alters a model’s choice requires fresh inference.

## Inspect identity and memory across a restart

```sh
cargo run --offline --locked -p aionema-research --bin aionema-ledger -- birth study.db
cargo run --offline --locked -p aionema-research --bin aionema-ledger -- inspect study.db
```

Use a fresh filename for birth. Both processes should report the same LifeId and revision 5. For effective time 2, the group knew the red-chart promise at recording time 3 and the blue correction at recording time 5. The ledger contains a checkpoint at that revision. The storage tests reopen earlier checkpoints and exercise two competing instances, stale model output, lease expiry and recovery after an interrupted handoff. [Storage contracts](../../crates/aionema-research/src/ledger_tests.rs)

## Change one part of a life

Aster enjoys singing in private. At a public performance, the crowd laughed. One scoped appraisal forms a negative attitude toward public singing. The fixture also records a value about choosing when to perform. Each experience contributes up to 20 signed points on a scale from −100 to 100. The host checks evidence and revision when accepting an appraisal.

Inspect all five branches of one checkpoint before calling a model.

```sh
cargo run --locked -p aionema-research --bin aionema-study -- --dry-run
```

The full arm retains every selected object. Three arms hide the experience, the derived attitude, or both. The length control hides an unrelated memory. The JSON plan shows the evidence versions, masks, input sizes and hashes for two invitations. Private history and local provenance stay outside every model input.

To run the study with your configured service, use the following command. It makes 20 fresh calls across the five arms, two wordings and two repetitions. The sender is simulated. The JSON report includes the synthetic checkpoint, each sample, model identity, usage, delivery receipts, acceptance-rate differences against the full arm and Newcombe 95% intervals. Check `length_control` for actual input-token matches and interpret each arm as four observations of this model and fixture.

```sh
cargo run --locked -p aionema-research --bin aionema-study -- --api providers.local.json openai > singing-report.json
```

## Compare attention under a fixed budget

```sh
cargo run --locked -p aionema-research --bin aionema-attention
```

The comparison replays a labeled synthetic stream from two clubs. It tries mentions only, planning every conversational batch, and nomination by a relevant promise. Follow-ups within one topic form one opportunity. All three share the same deadline, storage, hot-index, group call and unsolicited-reply limits at each of two daily online budgets. The local reference planner reads serialized UTF-8 bytes as its token vocabulary. No hosted calls are required.

Read `timely_decisions` against `labeled_opportunities`, then compare deliberate silence, delivered replies, false interjections per thousand messages and P95 decision latency. The budget report includes per-conversation retained event bytes, hot topic bytes and separate online and background charges. Checkpoint payloads have their own storage quota. The storage report also measures SQLite pages, the WAL and retained research records. Physical file sizes depend on the local SQLite run.

The life clock records wall time, logical revision and the active time witnessed by a live actor lease. Rest, sleep and suspension revoke the sending lease. Restarting cannot add the offline wall-clock gap to active time. Archived lives restore into suspension. Terminal retirement requires identity confirmation.

## Reflect on authorized evidence

Open **学习目录 → 反思作业** in a mainline conversation. Select sources and a kind, name the topic and queue the job. A local rule run costs no API calls. **调用模型一次** sends the job’s authorized material to the provider bound to the life. Jobs can run in Active or Sleeping state. A cancellation or a changed source invalidates an in-flight result. A stopped life admits no new jobs.

Set `AIONEMA_REFLECTION_INTERVAL_SECONDS` to opt into periodic local maintenance. Each wake handles at most one conversation. A given set of source versions is consolidated once, including across restart. The worker uses local rules and pauses with the life.

The lab command compares a two-passage recent window with a source-aware consolidation on the same synthetic evidence. It also exercises counterfactual, imagination and autobiography jobs. The report records source quotes, output layer, worker elapsed time, bytes and any reported token counts.

```sh
cargo run --locked -p aionema-research --bin aionema-reflect
```

Append `-- --api providers.local.json openai` to evaluate a configured model with four fresh calls. A verbatim, cited extract can enter ordinary scoped recall. Interpretations, hypotheses, fiction and personal narratives stay typed separately.

The local deployer command `aionema erase-event ROOM_ID EVENT_ID LIFE_ID` permanently erases the selected evidence, affected assertion history, dependent records and checkpoints from this ledger. Run it only with the intended IDs. It retains a hashed tombstone against redelivery and reports SQLite WAL checkpoint status. Previously exported copies and external backups have separate storage owners.

[Run fresh inference with your model provider](providers.en.md)

## Reproduce the social and world-model cases

Run `cargo test --locked -p aionema-runtime store::social::tests` for message correction, version checks and erasure across rooms. Run `cargo test --locked -p aionema-gateway --test console` for authorized messages, model payloads, strict consent, restart and multimodal outcomes. These cases use temporary ledgers, a loopback provider and simulated platform delivery.

The **知识与关系** view keeps relationship directions and platform/account/member IDs explicit. Trust, affinity and familiarity have separate evidence. A speaker who promises a photo next makes a testable forecast. Text and photos from other accounts or participants do not settle it. The next observed message from that participant can confirm or contradict it. An outbound action has its own delivery prediction. An unknown receipt stays unresolved until the platform confirms it. Administrators can also forecast the next message’s modality from a selected observation. A deadline leaves a missing outcome unknown.

<a id="two-observers"></a>

## Two observers over time

Run the packaged `aionema-society` command, or build it with `cargo build --release --locked -p aionema-research --bin aionema-society --features wasm-controller`. Each arm starts two lives with the same display name, independent SQLite ledgers, exact room grants and individual budgets. A channel carries only an authorized utterance. Its receipt references the observation committed by the other life. The two sides can recover a lost receipt from that observation after reopening.

```sh
aionema-society --days 7
aionema-society --days 30 --seed 41
aionema-society --wasm examples/recall-policy.wasm --days 7
aionema-society --continuity-plan
```

The weekly correction, public rumor, ordinary private-information question and recall of a peer’s watchword exercise different evidence paths. A separate handover fixture allows three peer deliveries before the route closes. An independent supervised corpus has 18 labeled turns from three other rooms. Logistic regression uses four observable cues and a bias to propose long-term retrieval. The runtime checks the scope and budget of each model call. The fixed baseline always requests authorized long-term material.

| Synthetic time, seed 41 | Fixed policy, grounded / opportunities | Learned policy, grounded / opportunities | Reference tokens, fixed / learned |
| --- | --- | --- | --- |
| 7 days | 30 / 35 | 31 / 35 | 82,648 / 83,707 |
| 30 days | 122 / 150 | 123 / 150 | 389,197 / 376,737 |

A grounded answer matches the current fixture value, cites the required event in its decision trace, and reaches the peer ledger. Both 30-day arms recorded zero unsupported replies and zero appearances of the protected notebook marker in the measured inputs. The local reference model counts one UTF-8 byte per token. The report includes the training and event-stream fingerprints, each life’s charged tokens, database and WAL bytes, end-of-round queue depth, local latency percentiles and process RSS when available. `--seed` changes the order of independent opportunities in both arms. These figures describe the synthetic workload.

**Wasm retrieval advisers.** Source builds opt in with `--features wasm-controller`. The interpreter evaluates `aionema_retrieve_v1(i32) -> i32` on all 16 possible feature masks in fresh instances. Bits 0–3 represent addressed, topic, recall language and social language. Return 0 to skip or 1 to request retrieval. Each evaluation gets 10,000 fuel units, at most one 64 KiB memory and 16 table elements. The module receives no host imports. The native controller uses the resulting table and records the module hash. The archive includes the example under `examples/`. In the source tree use `docs/guides/recall-policy.wasm`. [Example source](recall-policy.wat) · [Compiled example](recall-policy.wasm)

**Paired model experiment.** `--continuity-plan` materializes the two branches without contacting a provider. To run fresh inference, select two distinct entries in a local provider file. Set each output limit to at most 256. The following command requests four synthetic probes per model, alternating order. It records exact input hashes, returned model IDs, provider usage, independent choices, simulated receipts and the unchanged mainline revision. Read the corrected commitment and expression markers separately from the free performance choice and private-marker check. The model file and command output belong in local storage. [Provider configuration](providers.en.md)

```sh
aionema-society --compare-models providers.local.json reference candidate
```

**Wall-clock soak.** `--days` advances the experiment clock. To measure elapsed time on the running host, use a dedicated directory and a wall-clock duration. For seven days use 604800 seconds, for thirty use 2592000. A six-hour workload interval is 21600 seconds. The foreground runner stores samples, cycles and both LifeIds locally. Each cycle sends synthetic messages only.

```sh
aionema-society --soak study-week --duration-seconds 604800 --cycle-seconds 21600
aionema-society --soak-status study-week
aionema-society --soak-resume study-week
aionema-society --soak-stop study-week
```

Use status or stop from a second terminal. Resume reopens the same lives after an interrupted process, reconciles uncertain receipts, and records missed slots and interrupted cycles. An explicit stop suspends both lives and ends the run. The report records observed process time, the longest gap between samples and whether the full requested window was observed continuously. The accelerated results above are reported separately from this measurement.

Under **模型服务**, select a conversation as the source of authorized samples and choose **比较后切换**. Changing the sample conversation changes only the experiment material. All conversations retain the active service during comparison. A confirmed switch, rollback or unbinding affects all current and future conversations of this LifeId. Review those actions under **主体模型切换记录**. [Compare and switch providers](providers.en.md#switch-model)

For an intake study, record the file SHA-256, source namespace, destination LifeId, room mapping and review receipt. Count inherited entries separately from observed messages and distinguish transcripts, semantic summaries and profile claims. [Offline review and import](import.en.md)

For a raw instance import, report established receipt evidence, pending reviews, verified records, revoked attestations and erasures separately. An attestation revision is distinct from a platform timestamp. Rebuild dependent study comparisons after evidence changes.

## Compare catalog recommendations and original context

Jargon learning and recommendations apply to the entire LifeId. Two rooms of the same life share the same switches. For a comparison, hold the test input fixed and record the settings version, sample conversation and model input before and after the change. Inspect the entries in `chat.learned` separately from authorized text in `chat.history` or the referenced message. A model may still understand a recently used word directly from the conversation. To study removal of an experience, use an authorized checkpoint intervention and inspect the affected evidence. [Learning settings](chat.en.md#catalog-settings)

For a longitudinal comparison of sealed backups, record the source registration key, LifeId, operator watermark, file digest and logical snapshot digest. Confirmed historical messages from the registered instance use the `continued` basis. External material retains inherited attribution. [Offline continuity](import.en.md#offline-continuity)

Replay the same synthetic shift handover twice. Enable retrieval of the opening promise in the first run, then set its `remember` flag to false. Compare the selected sources, rankings and margins. Rankings may stay the same. Record the model and text binding digests, event order and candidate masks. The everyday subject stays unchanged. [Text and preencoded inference](ethos.en.md#raw-text)

For a restoration study record the LifeId, revision, archive digest and disposition, then open a fresh authorized research session on the destination. [Restore from a file](import.en.md#life-archive)
