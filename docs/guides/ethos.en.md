# Optional Ethos5M personality inference

Ethos5M is Aionema's optional persistent personality backend. Shared frozen parameters operate on individual dynamic states to score the current action candidates. The preview runs native FP32 CPU inference on raw text or preencoded features in an offline replay or an authorized research branch. Everyday chat defaults to structured personality. Training takes place in a separate environment. Trained weights are supplied separately.

## Check a local bundle

From an extracted release, use `aionema-ethos.exe` on Windows. To build the executable from source, run `cargo build --release --locked -p aionema-research --features ethos5m --bin aionema-ethos`.

```sh
./aionema-ethos describe
./aionema-ethos inspect /path/to/ethos-bundle
./aionema-ethos example > observation.json
./aionema-ethos replay /path/to/ethos-bundle observation.json --save state-1.json
```

`describe` reports the layout without weights. `inspect` checks the local `manifest.json`, architecture, state shapes, three schema IDs and artifact SHA-256 digests, then loads 46 named FP32 tensors from `model.safetensors`. Use the actual digests from the model publisher. An incompatible, damaged or non-finite bundle produces a load error. Release archives ship the executable. Install your chosen weights separately.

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

Keep the Ethos5M export and its E5 handoff in separate local directories. The release includes the native Rust encoder. Install the weights separately. Inference runs on CPU without Python, a model service or a network download.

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

The result includes the final state, readout, candidate scores, auxiliary heads and per-step ranking summaries. The best index refers to the original candidate order. The five individual tensors `f/a/p/i/P` occupy 68 KiB per allocated scope. Checkpoints also record asset bindings, version and event-chain information. Resume with the same LifeId, scope, branch and model bundle. Use an increasing stream position for the next event. Repeating the identical last frame preserves state. Idle advances decay time-dependent tensors. Padding preserves life time and state.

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

### Docker Compose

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

Deterministic synthetic weights have been compared with a CPU PyTorch reference for single steps, 1,000-frame sequences, idle, padding, the plastic-state norm bound, candidate masking, checkpoint restoration and memory projection. The first trained export passed all five supplied reference cases. The pinned E5 snapshot also matched all 154 token IDs and 6,272 numerical coordinates in seven bilingual synthetic CPU fixtures. This measures FP32 encoding and retrieval. Conversational quality requires separate evaluation.
