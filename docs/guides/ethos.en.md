# Optional Ethos5M personality inference

**Each LifeId has one persistent personality.** Structured personality is the default. When you enable Ethos5M, it incorporates authorized observations from all conversations into one local state in ledger order. An external language model plans each live turn and writes any reply. Download the weights and E5 snapshot on first activation or use your own installation. Training takes place outside Aionema.

<a id="live-personality"></a>

## Enable Ethos5M for a life

Suppose Aster receives a private message and then a group invitation. The private experience may affect Aster’s mood when it sees the invitation. Each observation keeps its original audience and reply metadata. Memory retrieval stays within its source conversation. The group request carries the updated personality summary. **Sharing a personality does not automatically include private messages in group context.** The external model considers the authorized context and can reply, wait, decline, remain silent or rest.

1. Start an [official package or Docker deployment](deploy.en.md). No model preparation is required. For source builds, enable `aionema-gateway/ethos5m`.
2. Open **模型服务**, check the LifeId and [bind the external model](providers.en.md#switch-model) under **规划与回答**. The binding applies to all current and future conversations of this life. **Every eligible ordinary message can incur an inference charge, including group messages that do not mention the bot.**
3. Under **持续人格**, choose **启用 Ethos5M**. Review the life, provider, permissions and costs. Select the consent checkbox and choose **授权并启用** once for all conversations. This requires an authorized operator in everyday mode. Close any active research branch first.
4. Send one new message in each of two authorized test conversations. Return to **模型服务** and check **累计获准观察** and **查看授权与版本**. Both observations contribute to the same count. Restarting with the same data preserves the personality. Switching or rolling back the language model changes the provider for all conversations. The new provider receives subsequent summaries.

![Authorizing Ethos5M for all conversations of one LifeId](../../assets/screens/personality-consent.png)

<a id="state-readout"></a>

### See what one message changed

Open **模型服务 → 持续人格 → 查看状态读数**. When starting fresh, the first observation is compared with the model’s initial state. Select **刷新读数** to compare the latest eligible observation with its predecessor. The two can come from different conversations. Opening or refreshing the panel stays local, leaves the count unchanged and makes no language model request.

The eight rows show positive affect, negative affect, activation, stress, social approach, social avoidance, goal engagement and fatigue. These uncalibrated model signals can fall below zero or exceed one. Compare each row with its own previous value. Avoid interpreting them as percentages or assessments of participants.

Only authorized operators in daily mode can view the life’s readings. The panel omits message text. An empty panel can mean there is no eligible observation yet or the checkpoint is no longer valid. The next eligible message rebuilds the state from the observations that remain authorized.

In research mode, compare four interventions on the same message from an authorized checkpoint. [Run a paired trial](research.en.md#personality-study)

<a id="first-download"></a>

### First download and offline reuse

When you first confirm, Aionema downloads pinned releases of [Ethos5M on Hugging Face](https://huggingface.co/Kohaku2580/ethos-5m-open-v0.1.0/tree/edb7cfde1347b871c88051fb27b4a60f9914dbe8) and [multilingual-e5-small from its publisher](https://huggingface.co/intfloat/multilingual-e5-small/tree/614241f622f53c4eeff9890bdc4f31cfecc418b3). The 23 installed files total **490.6 MiB**, mostly the E5 encoder. No Hugging Face account, token, Python installation or GPU is required. The Ethos5M weights are released under AGPL-3.0-only. E5 comes from its own repository.

- Browsing the console or cancelling before confirmation starts no download. After **授权并启用**, the dialog shows transfer progress. Dismissing progress lets the task continue. Before activation the host rechecks the login, LifeId, personality version and provider binding. If you log out, change providers or pause the life, review the settings again under **模型服务**. Completed downloads remain reusable.
- The cache lives under `models/ethos-5m-open-v0.1.0-edb7cfde1347b871c88051fb27b4a60f9914dbe8/` in the data directory. Each installation keeps one copy. On restart the host verifies and loads the cache without contacting Hugging Face. Live planning still needs access to the selected language model.
- Check connectivity and free space if the download fails. Retry to reuse complete, verified files. A partially transferred file starts over. Aionema publishes the installation locally only after checking lengths, SHA-256 digests and loading the paired models. Disabling Ethos5M keeps the local model files.
- Supplying either `AIONEMA_ETHOS_BUNDLE` or `AIONEMA_ETHOS_E5` selects manual installation and protects those paths from replacement. A standalone core still supports preencoded probes. The training export and public package have different manifests and fixtures. To switch between them, explicitly turn off the previous personality, change paths, restart and enable a fresh state.

For an offline check after download, set `MODEL_DIR` to the version directory above and run the following commands.

```sh
./aionema-ethos verify-vectors "$MODEL_DIR/ethos"
./aionema-ethos verify-text "$MODEL_DIR/ethos" "$MODEL_DIR/e5"
```

The public release uses new synthetic fixtures. The first command checks 92,445 outputs across five cases. The second checks 123 token IDs and 6,272 numeric values across seven cases.

### Data and permissions

- Normal activation starts with new, eligible observations from all conversations of this life. After restoring a v2 archive, you can [resume the life’s shared history](import.en.md#personality-continuation) with one confirmation. Chat history, learned entries and knowledge sharing retain their source and purpose restrictions.
- The frozen encoder, memory projection and recurrent network run locally. The additional `personality` field contains the backend name, eight affect readings and their changes. These uncalibrated signals accompany the ordinary authorized chat context. Hidden tensors, fast weights and neural action rankings remain local.
- The provider plans and returns any reply in one structured request. If the binding disappears or a call fails, live chat never substitutes a rule-based reply. An interrupted attempt is not automatically repeated. Reconnecting a provider lets new messages proceed. The host processes source and permission commands directly.
- Choose **解绑模型** to pause external planning across the life while retaining its personality state. **停用 Ethos5M** returns all conversations to structured personality with the same selected provider. Re-enabling starts a fresh state. Withdrawal, correction, confidentiality or erasure retires affected sources from future updates. Local erasure cannot recall requests already received by a provider.
- Local checkpoints and retrieval vectors contain sensitive derived data. When a checkpoint is invalidated, the host rebuilds only from still-authorized observations. A single life archive omits local personality consent and caches. Rebind and opt in again on a new installation. Treat full data-directory backups as private.

### Research and everyday chat

The offline research probe supports experiments with retrieval and candidate scores. In everyday chat, neural attention thresholds never gate the language model. The GRU updates personality without choosing or writing the reply. Independent branches and the unbound local console demo use simulated responses.

## Check a local bundle

From an extracted release, use `aionema-ethos.exe` on Windows. To build the executable from source, run `cargo build --release --locked -p aionema-research --features ethos5m --bin aionema-ethos`.

```sh
./aionema-ethos describe
./aionema-ethos inspect /path/to/ethos-bundle
./aionema-ethos example > observation.json
./aionema-ethos replay /path/to/ethos-bundle observation.json --save state-1.json
```

`describe` reports the layout without weights. `inspect` checks the local `manifest.json`, architecture, state shapes, three schema IDs and artifact SHA-256 digests, then loads 46 named FP32 tensors from `model.safetensors`. Use the actual digests from the model publisher. An incompatible, damaged or non-finite bundle produces a load error. The release provides the executable. The commands below also work with manually installed assets.

## Use an exported model

Extract the publisher’s archive to a separate directory containing `manifest.json` and `model.safetensors`. Keep the exported `model_config.json`, projection and numerical reference vectors together. The manifest pins the actual inference parameters, including decay half-lives, update limits, plastic learning rate, norm bound, normalization constants and ranking scale. Read the effective values in the `operators` field of `inspect`. The first tested export sets `plasticity.eta` to 0.15. The CLI shows its FP32 representation as 0.15000000596046448. Legacy tensor-only bundles use the original reference defaults. Resume a checkpoint with the same model and operator binding.

```sh
./aionema-ethos inspect ./ethos-5m-open-v0.1.0
./aionema-ethos verify-vectors ./ethos-5m-open-v0.1.0
AIONEMA_ETHOS_BUNDLE=./ethos-5m-open-v0.1.0 ./aionema serve
```

`verify-vectors` runs the manifest-pinned `examples/synthetic_golden_vectors.safetensors`. It compares the five state tensors, the readout and all six heads at `1e-5 + 1e-4 × |reference|` per element. These numerical fixtures exercise raw operators. Ordinary research replay validates event features, candidate masks and evidence for identity updates separately.

<a id="raw-text"></a>

## Replay a conversation from text

After automatic installation, use the `ethos/` and `e5/` directories under the installed revision in place of the paths below. For manual installation, keep the export and handoff separate. The release includes the native Rust encoder. Inference runs on CPU without Python, a model service or a network download.

| Directory | Contents |
| --- | --- |
| `ethos-5m-open-v0.1.0/` | `manifest.json`, weights, operator configuration, initial state, feature and action schemas, memory projection and all listed artifacts |
| `ethos5m-e5-handoff/` | `inventory.json`, the materialized `e5-snapshot/` files, `retriever/` and `reference/` |

This version supports the `intfloat/multilingual-e5-small` snapshot at `614241f622f53c4eeff9890bdc4f31cfecc418b3`. Leave `pinned-on-download` in the original manifest. Aionema verifies the revision, file sizes and SHA-256 digests in the separate inventory. It cross-checks the feature schema, training configuration and memory projection. Scripts inside the handoff are treated as data. Allow memory for the roughly 471 MB of FP32 encoder weights, the tokenizer and working buffers.

Run these commands from the extracted release. On Windows use `.\aionema-ethos.exe` and save JSON as UTF-8.

```sh
./aionema-ethos verify-text-assets ./ethos-5m-open-v0.1.0 ./ethos5m-e5-handoff
./aionema-ethos verify-text ./ethos-5m-open-v0.1.0 ./ethos5m-e5-handoff
./aionema-ethos example-text > text-demo.json
./aionema-ethos replay-text ./ethos-5m-open-v0.1.0 ./ethos5m-e5-handoff text-demo.json
```

The first command loads both bundles. The second checks token IDs, 384 semantic values and 512 input features per event against seven CPU references. The last two commands create and replay a shift handover. Check `retrieval[1].selected`. The second frame should recall only the first. Set the first event’s `remember` to `false` and repeat. The second frame should now have no sources. Compare the winning indices and margins in `ranks`. The final `heads.scores` follow the input order. Action types 0, 1 and 2 mean ignore, wait and reply.

- Each request starts a new trace for one life, room and research branch. Number events consecutively from one, give each a unique `id`, and set `dt_seconds` to the elapsed nonnegative seconds. Supply only visible `metadata` and omit unknown values.
- `remember` defaults to false. Only nonempty, permitted, active events from earlier in this request are eligible for recall. The current line, idle frames and candidate text cannot supply their own memory. A candidate marked `valid: false` cannot win.
- After trimming, the encoder uses 768-character windows with a stride of 512. Each window gets the `query: ` prefix and up to 256 tokens including special tokens. It averages valid positions and normalizes each window, then normalizes the average across windows. Up to four prior vectors are averaged directly. With more history, centered cosine selects four, with ordinary cosine or the original mean as fallbacks in degenerate cases. Ties favor earlier sequences.
- The CLI accepts up to 128 events and 32 candidates, with 16 KiB per text and 64 KiB in total. Add `--include-features` for a numerical audit. Keep these vectors private. Results include the frontend binding and a checkpoint digest. Text traces do not resume across requests.

### Try it in the console

```sh
AIONEMA_ETHOS_BUNDLE=./ethos-5m-open-v0.1.0 AIONEMA_ETHOS_E5=./ethos5m-e5-handoff ./aionema serve
```

Choose a room with an existing catalog entry. For a fresh installation, send `cloudbell means the end of a shift` in a local room and check the new entry in **学习目录**. The research branch needs an existing entry as evidence. Supply the probe text separately in the next step.

As an operator, open **学习目录** → **开启研究模式**, start a research branch, then open the local Ethos-5M probe. Choose **合成原文** → **填入示例**. Edit the lines and proposed reply, select **运行本地推理**, and inspect the rankings and sources per frame. Each line is an observation. Submit up to eight lines, with 1 KiB per text and 8 KiB in total, measured in UTF-8 bytes. The sample stays inside the authorized request. The probe reads no live conversation history and sends no actions. It leaves everyday personality and catalogs unchanged. Closing the research session invalidates pending results.

![Local text probe showing sources and action rankings](../../assets/screens/ethos-text.png)

To compare two runs, keep two lines of dialogue and the proposed reply unchanged. First allow earlier lines to be retrieved. Record the sources and ranking for frame two. Turn off **允许检索前文** and run again. Frame one should be unchanged and frame two should no longer recall it. Scores can change even when the winner stays the same.

With only `AIONEMA_ETHOS_BUNDLE` configured, the preencoded probe remains available. If validation of the E5 handoff fails, check both directories with the first command and restore the original files.

## Replay and resume preencoded frames

The example represents a synthetic observation and two candidates. Each event supplies 512 features comprising 384 semantic values, 32 metadata values, their 32 availability masks and a 64-dimensional authorized memory readout. A candidate has 416 features, combining its semantic vector with action metadata. A step supports up to 32 candidates. The caller sets each candidate's validity. Scores and auxiliary predictions remain local research outputs.

The result includes the final state, readout, candidate scores, auxiliary heads and per-step ranking summaries. The best index refers to the original candidate order. The five tensors `f/a/p/i/P` occupy 68 KiB per offline experiment trajectory. Checkpoints also record asset bindings, version and event-chain information. Resume with the same LifeId, scope, branch and model bundle. Use an increasing stream position for the next experimental event. Repeating the identical last frame preserves state. Idle advances decay time-dependent tensors. Padding preserves life time and state.

```sh
./aionema-ethos replay /path/to/ethos-bundle next-observation.json --resume state-1.json --save state-2.json
```

`--save` atomically publishes a new checkpoint file. Keep individual tensors in an authorized local directory. These files restore neural replay state. The life ledger and sending authority have their own governance.

## Semantic and memory inputs

Use the publisher's pinned encoder, tokenization rules, feature schema and retrieval version to prepare event input. Exclude identity labels, future outcomes and training targets. A local `memory_projection.safetensors` supplies the exact 384×64 projection. The projection command accepts up to four previously authorized 384-dimensional vectors in `{"vectors":[...]}`. An empty list returns a zero vector of length 64.

```sh
./aionema-ethos project /path/to/ethos-bundle memories.json
./aionema-ethos verify-text-assets /path/to/ethos-bundle
```

The second command checks the manifest's `encoder` and `text_assets` declarations and pinned local files. The single-directory check is for bundles that declare their own text assets. For a detached handoff, use the two-directory command above.

## Preencoded console probe

Set `AIONEMA_ETHOS_BUNDLE` before starting the host to opt in to a local, verified bundle. Official release packages include the optional capability. Source builds of the gateway use `aionema-gateway/ethos5m`. In an authorized room research branch, submit a synthetic preencoded sample to the Ethos5M probe and inspect the candidate ranking and state fingerprint. The host bounds the request size, step count and concurrency and checks branch authorization again before returning the result. The probe leaves the production personality and outbound actions untouched. Chat also works without model assets.

Download the synthetic preencoded sample in the dialog, select it and explicitly run the probe. It accepts `events` and optional shared `candidates`, for 1–8 frames within 256 KiB. The gateway binds the request to the active research session. The web probe holds the identity write gate closed.

### Docker Compose with manual mounts

For preencoded input alone, omit the E5 variable and its read-only mount.

For Docker Compose, save this override as `compose.ethos.yaml`, insert the local model directory, and start with `docker compose -f compose.yaml -f compose.ethos.yaml up --build -d`.

```yaml
services:
  aionema:
    environment:
      AIONEMA_ETHOS_BUNDLE: /models/ethos
      AIONEMA_ETHOS_E5: /models/e5
    volumes:
      - /path/to/ethos-bundle:/models/ethos:ro
      - /path/to/ethos5m-e5-handoff:/models/e5:ro
```

![Local Ethos5M candidate ranking in an authorized synthetic research branch](../../assets/screens/ethos-probe.png)

## Evidence

Deterministic synthetic weights have been compared with a CPU PyTorch reference for single steps, 1,000-frame sequences, idle, padding, the plastic-state norm bound, candidate masking, checkpoint restoration and memory projection. The first trained export passed all five supplied reference cases. The original training handoff with the pinned E5 snapshot matched all 154 token IDs and 6,272 numerical coordinates in seven bilingual synthetic CPU fixtures. This measures FP32 encoding and retrieval. Conversational quality requires separate evaluation.
