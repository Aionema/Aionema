# From one decision to a controlled experiment

[简体中文](research.zh-CN.md) · [Research and development](../README.md)

Use fixed outputs to audit events, evidence and receipts. Sample the model again to measure a behavioral effect. Run the commands from the repository root with Rust 1.85+, a C compiler and the locked dependencies. The paths use a POSIX shell. Replace angle-bracketed values, including the brackets, and choose fresh output paths.

## 1. Replay the star chart fixture

```sh
cargo fetch --locked
cargo run --offline --locked -p aionema-research --bin aionema-replay
```

[Star chart v1](../../crates/aionema-research/src/star_chart.rs) covers a birth profile, native events, environmental actions and fixed model choices. Its SHA-256 is `08d41c7b8d7fd50fb1ee5601afc836e145da2478940930708281154b0ef7195a`. Each birth gets a new `LifeId`. Match runs on event IDs, stages, evidence and counts.

| Policy | Nominated | Gated | Calls | Input bytes | Declined | Silent | Expired | Delivered |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `MentionsOnly` | 3 | 1 | 3 | 955 | 1 | 1 | 1 | 0 |
| `Relevant` | 4 | 0 | 4 | 1,552 | 1 | 1 | 1 | 1 |

Follow three events through the output.

1. `chart-question` addresses nobody by name. `MentionsOnly` stops at `gated`. `Relevant` reaches a `decision` citing `correction` and produces `mock/chart-question`. The private promise uses the same lookup key and stays in its own scope.
2. `timing` produces a candidate. Someone else answers first. `already-answered` expires the opportunity. Count deliveries from receipts.
3. `lost` appears under `Environment only`. The subject never observes it. Count this separately from the chosen silence on `quiet` and the refusal on `sing`.

The relevant policy adds one fixed-model call, 597 bytes of serialized context and one delivery. This measures the effect of the nomination rule on the processing path.

## 2. Query one fact at two recording times

```sh
cargo run --offline --locked -p aionema-research --bin aionema-ledger -- birth study.db
cargo run --offline --locked -p aionema-research --bin aionema-ledger -- inspect study.db
```

Start with a new `study.db`. Both processes should report the same `LifeId` and revision 5. Hold effective time at 2. At recording time 3, `promise` says red. At recording time 5, `correction` says blue. Use this pair to detect later evidence leaking into an earlier query. [Ledger tests](../../crates/aionema-research/src/ledger_tests.rs)

## 3. Separate experience from disposition

```sh
cargo run --offline --locked -p aionema-research --bin aionema-study -- --dry-run
```

The [singing study](../../crates/aionema-research/src/bin/aionema-study.rs) presents an invitation after an embarrassing public performance. From one checkpoint, `full` keeps the event and the resulting disposition. `hide_experience` and `hide_attitude` each mask one of them. `hide_both` masks both. `hide_unrelated` masks unrelated material of equal length.

Inspect `fixture_sha256`, `checkpoint_revision` and the evidence versions, input lengths and hashes in `arms`. The dry run makes no inference requests. The live study uses two phrasings and two repetitions per arm, for 20 requests. Report the four observations per arm, acceptance-rate differences from the full arm and Newcombe 95% intervals. Check actual input token counts in `length_control`.

### Sample a model service

```sh
cp docs/guides/providers.example.json providers.local.json
```

Edit the [profile copy](providers.example.json). `reference` and `candidate` are local aliases. Set `model` to an available model ID and `api_key_env` to the name of the environment variable holding the key. Keep the tenant and version path in `base_url`. Omit `api_key_env` for a compatible endpoint without authentication. Replace the placeholders for each profile you use.

| `provider` | Request path | Configuration |
| --- | --- | --- |
| `openai` | `/responses` | Defaults to `https://api.openai.com/v1` |
| `openai_compatible` | `/chat/completions` | Supply the compatible API base |
| `deepseek` | `/chat/completions` | Uses the DeepSeek base by default |
| `qwen` | `/chat/completions` | Supply the workspace base ending in `/compatible-mode/v1` |
| `gemini` | `/models/{id}:generateContent` | Use a Gemini API key |

The following commands run the `Relevant` replay (up to four requests) and the full invitation experiment (20 requests). The provider receives synthetic inputs and may bill for them. The sender remains simulated.

```sh
cargo run --locked -p aionema-research --bin aionema-replay -- --api providers.local.json reference
cargo run --locked -p aionema-research --bin aionema-study -- --api providers.local.json reference > singing-report.json
```

Use `detail.model_call` to record requested and returned model IDs, prompt version, sampling parameters and reported usage. Preserve missing counts as `null`. Report timeouts, truncation and service failures separately. A decision to `decline` is a valid observation.

## 4. Compare policies under a fixed budget

```sh
cargo run --locked -p aionema-research --bin aionema-attention
cargo run --locked -p aionema-research --bin aionema-reflect
```

- **Attention and timing.** Compare mentions only, batch planning and commitment-based nomination at each budget. Inspect `timely_decisions / labeled_opportunities`, `false_per_thousand`, `delivered_replies` and `p95_latency_ms`. Follow-ups can share one opportunity, so use the labeled opportunity count as the denominator.
- **Consolidation.** Compare the latest two passages with source- and revision-aware selection. Check citations and label counterfactual, imagined and autobiographical outputs separately. Adding `-- --api providers.local.json reference` to the reflection command makes four model requests.

## 5. Run two independent observers

```sh
cargo run --locked -p aionema-research --bin aionema-society -- --days 7 --seed 41
cargo run --locked -p aionema-research --bin aionema-society -- --days 30 --seed 41
cargo run --locked -p aionema-research --features wasm-controller --bin aionema-society -- --check-wasm docs/guides/recall-policy.wasm
```

[Each observer](../../crates/aionema-research/src/society/) has a ledger, permissions and a budget. A grounded delivery requires a currently valid answer, a decision citing the designated evidence and an observation in the other ledger. These accelerated runs used `observatory-society-v1` at revision `67d2686` with seed 41. The reference counter charges one token per UTF-8 byte.

| Simulated days | Always retrieve, grounded / opportunities | Learned, grounded / opportunities | Always, tokens | Learned, tokens |
| ---: | ---: | ---: | ---: | ---: |
| 7 | 35 / 35 | 35 / 35 | 65,326 | 61,385 |
| 30 | 150 / 150 | 150 / 150 | 327,914 | 310,454 |

Both policies report zero `unsupported_replies` and `private_inputs`. The learned policy used fewer metered tokens on this fixture. Record `fixture_sha256`, `stream_sha256`, seed and budgets. For elapsed-time observation, use `--soak "<Your New Run Directory>" --duration-seconds 604800 --cycle-seconds 21600`. Pass the same directory to `--soak-status`, `--soak-resume` or `--soak-stop`.

**Custom retrieval.** The [WAT source](recall-policy.wat) and [compiled module](recall-policy.wasm) export `aionema_retrieve_v1(i32) -> i32`. The low four bits encode a platform mention, a topic, a reply reference and a media attachment. Return 0 to skip or 1 to request retrieval. The host evaluates the 16 inputs in fresh instances, records the module hash and checks permissions and budgets.

**Cross-model comparison.** Preview the plan locally. The optional second command submits four synthetic scenarios to each of two distinct bindings, with up to 256 output tokens per request.

```sh
cargo run --locked -p aionema-research --bin aionema-society -- --continuity-plan
cargo run --locked -p aionema-research --bin aionema-society -- --compare-models providers.local.json reference candidate
```

## 6. Inspect an Ethos5M transition

```sh
cargo build --locked -p aionema-research --bin aionema-ethos --features ethos5m
./target/debug/aionema-ethos describe
./target/debug/aionema-ethos example > observation.json
./target/debug/aionema-ethos example-text > text-demo.json
```

`describe` lists 5,018,404 parameters and the state shapes. The fast, affect, slow and identity states and the plastic matrix `f/a/p/i/P` occupy 68 KiB in FP32. `example` emits pre-encoded input and `example-text` emits a text request.

Prepare the [frozen weights](https://huggingface.co/Kohaku2580/ethos-5m-open-v0.1.0) and the matching local E5 snapshot. Vector verification requires an export containing the reference vectors.

```sh
BUNDLE="<Your Ethos5M Directory>"
E5="<Your E5 Directory>"
./target/debug/aionema-ethos inspect "$BUNDLE"
./target/debug/aionema-ethos verify-vectors "$BUNDLE"
./target/debug/aionema-ethos verify-text "$BUNDLE" "$E5"
./target/debug/aionema-ethos replay "$BUNDLE" observation.json --save state-1.json
./target/debug/aionema-ethos replay-text "$BUNDLE" "$E5" text-demo.json
```

Record the model and encoder hashes, observation and candidate order, and resulting state hash. To resume, keep the same identity, scope, branch and assets. Pass the next observation to `replay` with `--resume state-1.json --save state-2.json`. A readout difference describes a transition. Estimate behavioral effects with a separate sampling design.

### Reuse local E5 for memory retrieval

In Beta RC.4, enable Ethos5M and open **Models → Tasks → Text embeddings**. Select `intfloat/multilingual-e5-small` under **Local · Ethos5M**, test it and apply the assignment. Authorize semantic text memory in the target chat. Image caption embeddings use the separate visual memory grant.

Record the model revision, device and index coverage. E5 encodes queries with `query: ` and indexed messages and captions with `passage: `. Each vector has 384 dimensions. Switching embedding models or disabling Ethos5M invalidates the previous grants and dependent indexes. After authorizing the new assignment, preview and rebuild the historical vectors.

### Choose a local inference device

Open **Models → Personality and memory → Local inference device**, enable GPU, choose a backend and save. The check runs a synthetic matrix product. After a message that uses a local model, refresh to see the backend, operation count and any fallback reason. CPU is the default. `AIONEMA_GPU` seeds the initial setting. On an existing installation, change a saved preference in the console. If a device fails, the current inference continues on CPU.

Local GPU work includes E5 text embeddings and MemoryRanker4M projections. When reflection is enabled or the identity journal has entries, personality encoding and replay stay on CPU. External providers manage devices for the planner, writer and vision models.

| Hardware | Backend | Docker configuration |
| --- | --- | --- |
| NVIDIA on Linux x86_64 or ARM64 SBSA | `cuda`, CUDA 12 or 13 and matching cuBLAS | [CUDA](../../compose.cuda.yaml) |
| AMD on Linux x86_64 | `rocm`, ROCm 6 with rocBLAS 4 or ROCm 7 with rocBLAS 5 | [ROCm](../../compose.rocm.yaml) |
| Intel on Linux x86_64 | `oneapi`, SYCL and Level Zero | [oneAPI](../../compose.oneapi.yaml) |
| Intel on Linux x86_64 | `opencl`, Intel OpenCL ICD | [Intel OpenCL](../../compose.intel.yaml) |
| Linux GPU supported by Mesa Rusticl | `opencl`, OpenCL 1.2 or newer | [Mesa OpenCL](../../compose.opencl.yaml) |
| Docker Desktop on Mac | `mps`, Apple GPU via a local bridge | [MPS](../../compose.mps.yaml) |

Native builds support MPS on macOS, CUDA on Windows x64, and OpenCL on Linux, Windows and macOS with a suitable vendor runtime. Run `aionema gpu-probe auto` or replace `auto` with a specific backend. If the weights and E5 snapshot are installed, use `aionema-ethos check-gpu auto "$BUNDLE" "$E5"` to check a local text inference.

#### Linux containers

Build from the RC.4 source tree using Docker Compose and BuildKit. Keep the existing project name and data volume. Install the kernel driver on the host. The image provides the compute libraries. NVIDIA hosts need [NVIDIA Container Toolkit](https://docs.nvidia.com/datacenter/cloud-native/container-toolkit/latest/install-guide.html). [AMD GPUs](https://rocm.docs.amd.com/projects/install-on-linux/en/latest/how-to/docker.html) need `/dev/kfd` and a render node. Intel and Mesa need the selected render node.

Set `backend` to `cuda`, `rocm`, `oneapi`, `intel` or `opencl`. Select `AIONEMA_RENDER_NODE` first on multi-GPU systems. Mesa defaults to `iris,radeonsi`. Use `AIONEMA_RUSTICL_ENABLE` to select the [Rusticl drivers](https://docs.mesa3d.org/envvars.html#rusticl-environment-variables) for your GPU.

```sh
backend=cuda
if [ "$backend" != cuda ]; then
  export AIONEMA_RENDER_NODE="${AIONEMA_RENDER_NODE:-/dev/dri/renderD128}"
  export AIONEMA_RENDER_GID="$(stat -c %g "$AIONEMA_RENDER_NODE")"
fi
if [ "$backend" = rocm ]; then
  export AIONEMA_KFD_GID="$(stat -c %g /dev/kfd)"
fi
docker compose -f compose.yaml -f "compose.$backend.yaml" up -d --build
docker compose -f compose.yaml -f "compose.$backend.yaml" exec aionema aionema gpu-probe
```

#### Docker Desktop on Mac

The RC.4 macOS archive includes the bridge and both Compose files. Extract it and run `sh ./mps-bridge.sh ./aionema` in one terminal and `docker compose -f compose.release.yaml -f compose.mps.yaml up -d` in a second terminal in the same folder. For upgrades, stop the previous instance, back up your data and keep the original Compose project name and volume. The following instructions cover builds from source.

The Linux container connects to [Metal Performance Shaders](https://developer.apple.com/documentation/metalperformanceshaders) on the Mac through [host.docker.internal](https://docs.docker.com/desktop/features/networking/networking-how-tos/). Run these commands on the Mac and keep that terminal open. If you have a matching native build with `mps-bridge`, pass its path to the script and skip the build.

```sh
cargo build --release --locked -p aionema-gateway --features ethos5m --bin aionema
sh packaging/mps-bridge.sh ./target/release/aionema
```

Run the next commands in another terminal. The bridge script creates mutual TLS credentials on first use. The container mounts only the client directory, read-only. The default directory is `$HOME/.aionema/mps` and the bridge listens on Mac loopback port 17878. To override them, set matching `AIONEMA_MPS_HOME` and `AIONEMA_MPS_PORT` in both terminals.

```sh
docker compose -f compose.yaml -f compose.mps.yaml up -d --build
docker compose -f compose.yaml -f compose.mps.yaml exec aionema aionema gpu-probe mps
```

A successful probe reports `mps`, the Mac device name and a nonzero `gpu_ops` count. For `runtime_unavailable`, check that the host process is running, both ports match, and Docker Desktop can read the client certificate directory.

### Inspect identity changes

Under Models → Personality and memory, enable Ethos5M, enable reflection and approve each source separately. Ordinary messages, consolidation and ranking have a zero identity write cap. Each LifeId has one personality timeline. At a maintenance wake the host checks new experiences within one approved source. It needs at least three independent decisions spanning 24 hours and a verified follow-up. Update history shows the evidence, abstention reasons, caps and actual displacement.

By default, an enrolled Life gets an hourly check. Set `AIONEMA_REFLECTION_INTERVAL_SECONDS=0` to pause maintenance. A positive interval also enables ordinary consolidation. Freezing preserves approved history. Revoking an update invalidates its effects and the next authorized inference rebuilds from the surviving prefix. Include observations in the native archive and choose Resume after restoration to replay past updates in order. New reflection still requires fresh consent on that host.

```sh
./target/debug/aionema-ethos identity-status life.db "$BUNDLE" "$E5"
```

This read-only command reports the version, watermark, status, dependency digest and availability of `f / a / p / i / z / affect+change`, in that order. Identity stays masked until an approved reflection exists. All six signals are masked while state is unavailable or rebuilding. The command exposes no tensors and never initiates a reply.

### Console access and research sessions

Use your administrator token and set a password before opening the console. The deployer account is `deployer`. Keep your token for the upgrade. Existing sessions expire during migration.

**Web interface → Change password** signs that account out on every device and ends its maintenance access. Save your drafts first. Sign in again before resuming research mode. Password changes leave the Life archive and adapter credentials intact.

### Inspect a group planning decision

In **Learning settings → Group chat pacing**, record the probability range, target batch size, maximum wait, recent context and preview length. Defaults are 60–100%, 2–5 messages and up to 800 ms. The brief review includes up to three recent messages and 384 characters per message by default. To send each synthetic message directly to full planning, set both probabilities to 100%, both sizes to 1 and the wait to 0. Save the settings once for the Life.

In the participation log, check the applied probability, previous planner suggestion, priority and sampling result. A skipped batch retains authorized originals. For an admitted batch the external planner selects messages for closer inspection. Only the first item carries the shared review charge. Expand a turn to distinguish a skipped draw, listening after review, silence after full planning, a blocked delivery and a successful handoff. Keep context, evidence versions, source grants and model assignments constant. Record prompts before editing them. Developer logs can contain authorized request and response text.

Beta RC.4 supports per-group overrides in **Chat settings → Group review**. Record the effective ranges, sampling outcome and batch order. **View steps** distinguishes memory retrieval, web search, writing and background learning. The Planner evaluates each search and can refine the query or hand its draft to the Replyer. The host records `STOP` when the turn ends. Background learning is metered separately and waits for delivery confirmation when a reply is sent.

### Audit planning rounds and language usage

Learning settings apply to the entire Life. Read `settings.planning_round_limit` (default 8, range 1–32) and `settings.interpretation_threshold` (default 3, range 1–100) from `GET /api/learning-settings`. Submit the current version and settings to the same endpoint to update them.

Each batch review, full plan, replan after a tool result and required-reply retry costs one round. The batch review counts toward each focused message but is billed once. With a one-round limit, a selected batch skips short review and gets one full plan for the latest message addressed to the Life, otherwise the final message. The search limit and spending budget still apply. Explicit `STOP` ends planning immediately. The Replyer may finish a reply selected in the last round. If another round would be needed, the host skips the next tool and records `planning_round_limit`, the round count and `STOP` in **View steps**.

Slang and expression counts use model-recognized examples grounded in authorized messages. Replays, lookups, edits and interpretations do not increment counts. MaiBot imports preserve recorded counts without triggering a model call. At the threshold the background worker selects up to six relevant earlier examples from the same speaker in the authorized chat context, alongside the current message. A sending turn waits for its delivery receipt. Changes to permissions, model assignments or entry versions invalidate stale work. The model may decline to infer a meaning. Another set of examples is required before the next attempt.

Catalog rows and details include `usage_count` and the latest valid `interpretation`, which is null until available. An interpretation adds a version while preserving source evidence. The `language.review` step is metered separately from planning, writing and ordinary learning. Edit **Slang meanings and expression usage** under **Research mode → System prompts → Learning and personality**.

### Record prompt versions and the vision budget

**Research mode → System prompts** groups 65 templates into nine sections. Saving applies to every chat for the same Life. Before a comparison, record the template revision and changes. Check **Process new messages** in the chat settings. In **Logs → Export logs**, filter by role and export call summaries as JSON Lines.

**Models → Tasks → Image understanding → Output token limit** sets the budget for the entire response, including the description, OCR and tags. Leave it blank to inherit the model setting, which defaults to 1,024 tokens. Click a chat image or sticker to inspect its saved description.

### Compare branches at one checkpoint

A research branch retains the original `LifeId` for a matched intervention. An independent child gets a new `LifeId` and accumulates its own trajectory. For a parent–child comparison record both IDs, fork revision, initial personality, authorized sources and subsequent event sequences.

**Beta RC.4 (`0.1.0-beta.rc.4`).** **Start research** grants permission to maintain live long-term memory in the selected scope. Saving immediately revises the record and invalidates affected references, indexes and pending deliveries. Run controlled comparisons in **Isolated experiment** on a dedicated test ledger.

1. With an authorized research account, select the synthetic scope and open **Learning → Isolated experiment**. Enter `<Your Experiment Name>`. Record the checkpoint revision and evidence versions.
2. Change one memory at a time, record a reason and select **Save to branch → Preview branch**. Compare the actual treatment and control inputs. Preview is local. **Call model once** submits the authorized input to the bound model and uses simulated receipts.
3. For an Ethos5M sample with eligible observations, open **Personality intervention**. Hold the input, retrieved evidence and time interval constant. Reset the plastic matrix `P`, freeze slow writes, mask affect `a` or substitute an earlier state. Record intervention minus control and both state hashes. Restart each comparison from the original checkpoint.
4. Exit the isolated experiment and verify the unchanged mainline revision. **Preview mainline changes** is a separately confirmed repair operation that can pause related writes for up to 60 seconds. Resample if the version or evidence changes.

[Branch editor](../../crates/aionema-runtime/src/store/editor.rs) · [Personality intervention](../../crates/aionema-gateway/src/web/ethos/intervention.rs)

### Inspect recall at a checkpoint

In Beta RC, **Learning → Isolated experiment → Inspect recall** reads the original checkpoint at branch creation. Eligible records must match the branch grant, current source permissions and valid versions. Draft edits stay outside retrieval. Each click runs one local query over a temporary index, without saving the query, invoking an external model or delivering messages.

1. Record the checkpoint, evidence versions and query. Use **Include authorized observations through** to set the last eligible position, from 1 through the available count shown for this scope.
2. Record the episode, social and personality masks, graph traversal and term coverage options separately. Personality signals are restricted to explicitly authorized structured dispositions. They stay masked when access is absent.
3. Choose **Search once**. Inspect version, source count, graph paths, base score, personality delta and final score. **Pin this candidate** restricts the next search to the pinned set. Clear pins before inspecting full retrieval again.
4. Distinguish matches from records included in the model input and explicit citations returned by the model. The inspector measures matches. Use the corresponding turn record for inclusion and citation. Evaluate answer quality separately.

[Read-only retrieval](../../crates/aionema-runtime/src/store/recall/inspect.rs) · [Inspection endpoint](../../crates/aionema-gateway/src/web/research/inspection.rs)

<a id="memory-ranker4m"></a>

### Select memories with MemoryRanker4M

In Models → Personality and memory, choose **4M · Observe** or **4M · Apply**. On the first save, review the download size and checksum. After confirmation, the host obtains a pinned package from [Hugging Face](https://huggingface.co/Kohaku2580/Aionema-MemoryRanker4M), verifies its manifest, 114 tensors, frozen asset fingerprints and reference vectors, and caches it locally. Missing E5 and Ethos5M files are included in the download estimate. Structured personality can stay enabled. Reflection and identity updates have separate permissions.

Open a turn’s recall trace to inspect candidate count, selected items, stopping conditions and fallback reasons. Observe previews selections locally. Apply reserves known facts, commitments and required counterevidence before choosing among remaining authorized candidates. The external planner still runs on empty recall. Personal adjustments in this package require all six state signals. Confirm the mode again after changing the planner, personality binding or installed package.

For offline use, upload the complete `ranker4m.zip` in the console or verify and install it into a new directory with the command below. Set `AIONEMA_RANKER4M_PACKAGE` to that directory, or point it at the ZIP and provide `AIONEMA_RANKER4M_SHA256`. Host-managed packages take precedence over console installation.

```sh
./target/debug/aionema-ethos verify-ranker4m "$BUNDLE" "$E5" ranker4m.zip \
  3f1086aae24bae405ad6b3810e3a3a015c5c69f46b7ad3bad16f13fbd8eb85f2 \
  --install ./ranker4m-local
```

[Workstation tools and offline data protocol](../../crates/aionema-research/python/ranker4m/)

## 7. Add and audit an experiment

```sh
cargo test --locked -p aionema-research --test provider_cli
cargo test --locked -p aionema-research --features wasm-controller --test society_cli
cargo test --locked -p aionema-runtime --lib store::social::tests
```

Add a redistributable synthetic fixture to [research](../../crates/aionema-research/src/). Specify the clock, fixed outputs, withheld events and expected receipts. Exercise the normal [runtime](../../crates/aionema-runtime/src/) entry points. Include a negative control such as matching evidence from another scope or a correction recorded after the checkpoint.

Report the commit, lockfile, enabled features, fixture hash, seed, checkpoint, intervention, denominators, failures and cost. When evidence changes or permission is withdrawn, recheck derived indexes, summaries, caches, branches and reports. Keep private source data and model logs local.
