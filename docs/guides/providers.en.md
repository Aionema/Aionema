# Choose a model provider

[简体中文](providers.zh-CN.md) · [Docs](../README.md)

**Each LifeId has one configuration and one evolving personality state.** The first model binding covers all current and future group chats, private chats and topics for that life. Switching, rolling back or detaching the model, changing learning and recommendation settings, granting plugin permissions, and enabling or disabling Ethos5M apply to the whole life. Account, conversation and source permissions still govern access to original messages, attachments and evidence.

Once bound, the external language model plans each authorized ordinary turn, decides whether to participate and writes any reply. Group messages can incur charges even without a mention. With [planner tools](plugins.en.md#planner-tools) enabled, a successful read can add one call to the same model for a final answer. Each request is metered separately. A failed call produces no canned reply. Without a binding, QQ, Telegram and the bridge default to receiving ordinary messages and learning locally according to the settings. The host handles source-code requests, knowledge controls and [explicit plugin commands](plugins.en.md). [Personality and planning](ethos.en.md#live-personality)

Run Aster’s star-chart conversation with your chosen model. The replay sends the synthetic group question and its scoped evidence to one named service. Replies go to the simulated sender. The original two-policy replay with fixed choices remains available without credentials.

<a id="parameters"></a>

## Tune a model or a task

Open **Models → Planning & replies → Task parameters** to set temperature, Top P, output limit, reasoning effort and timeout for daily chat. Vision has a separate task editor. Text and image embeddings use only the timeout.

Choose **Parameters** on a model row to override individual values, or open **Customize model parameters** when adding a service. Each field uses the model override first, then the task value. With both fields blank, Aionema uses a 1024-token output limit and a 60-second timeout. The provider chooses the other defaults. Change the preview model or task to see each effective value and its source. Clear a field or choose **Clear all**, then save to restore inheritance. Tuning an existing profile keeps its credentials.

For example, set vision to temperature `0.45`, Top P `0.9`, output limit `2200` and reasoning effort `low`. A model overriding temperature with `0.2` and effort with `high` still uses the task’s Top P and output limit. Settings apply to this life across conversations. In-flight requests keep their original parameters. Repeat affected task tests and model comparisons after changing the values they used.

| Setting | Range and purpose |
| --- | --- |
| Temperature | 0–2. Lower values generally concentrate the output distribution. |
| Top P | 0–1. Limits cumulative probability mass considered for sampling. |
| Output limit | 1–131072 tokens, subject to model and experiment limits. |
| Reasoning effort | Choose a supported level for the selected model or enter a custom level for a compatible gateway. |
| Timeout | 1–600 seconds. |

Aionema shows the configured request parameters. Some providers restrict sampling in specific modes. For example, [DeepSeek thinking mode](https://api-docs.deepseek.com/guides/thinking_mode/) ignores temperature. See [OpenAI reasoning](https://developers.openai.com/api/docs/guides/reasoning/), [Gemini thinking](https://ai.google.dev/gemini-api/docs/thinking) and [Qwen’s compatible API](https://www.alibabacloud.com/help/en/model-studio/qwen-api-via-openai-chat-completions).

<a id="task-models"></a>

## Choose models for vision and retrieval

In **Models → Add service**, save a model ID, API base and credentials under a distinct name. In the task panel, select a service for each task and run a test. Review the returned model, preview, latency, usage and dimensions before applying the selection. Tests send synthetic samples to the selected service and may incur charges.

| Task | Sample | Interfaces |
| --- | --- | --- |
| Vision | A 128 × 128 PNG of a red circle on blue | OpenAI Responses, image-capable Chat Completions, Qwen, DeepSeek Flash vision models and Gemini |
| Text embeddings | `A red circle on a blue square.` | OpenAI, compatible services or Qwen at `/embeddings`, and Gemini `embedContent` |
| Image embeddings | The same PNG | Compatible services with the vLLM multimodal extension, or Gemini `gemini-embedding-2` |

For OpenAI-compatible servers, specify the API base, such as `http://127.0.0.1:8000/v1`. The image embedding endpoint must accept `messages` containing an `image_url` at `/embeddings` and return `data[0].embedding`. Use a probe to verify the model. [vLLM documentation](https://docs.vllm.ai/en/v0.13.0/serving/openai_compatible_server/) · [Gemini embeddings](https://ai.google.dev/gemini-api/docs/embeddings)

Each Life stores three independent assignments. A failed test preserves the previous binding. Retest and apply affected tasks after editing a service or changing its effective parameters. Tests use synthetic samples. Live visual memory requires separate deployer authorization and uses **Vision**, with optional **Text embeddings** and **Image embeddings**. Ethos5M keeps its own fixed encoder.

<a id="visual-memory"></a>

## Authorize visual memory and budget calls

Assign **Planning & replies** and apply **Vision**. The deployer can then enable **Models → Visual memory**. Apply **Text embeddings** for **Text semantic search** or **Image embeddings** for **Similar image search**. The two options are independently authorized. Review the named services, direct message access and daily limit, tick the authorization box and save. [Try a screenshot and inspect the evidence](chat.en.md#visual-memory)

| Service | What it receives | How Aionema uses it |
| --- | --- | --- |
| Vision | A static PNG, JPEG or a PNG converted locally from static WebP in an authorized message | Extracts a description, visible text, category, tags and uncertain details. A plain description alone appears as **Unclassified**. |
| Planning & replies | Authorized conversation context plus up to three observations from the same chat, including uncertain details, captions and source information | Aionema prioritizes the current image observation and explicit quote. When recall is permitted, earlier same-file, visually similar or text-based matches can fill the remaining slots. |
| Text embeddings (optional) | Description, visible text, category, tags and up to 500 characters of the caption. When recall is permitted and the chat has an index, eligible text messages in that chat can be sent as queries. | Adds semantic matches to keyword recall. Queries are limited to 8192 UTF-8 bytes. Aionema keeps embeddings of picture text in the local index and discards query vectors after use. |
| Image embeddings (optional) | The image from an authorized message, after its description is ready | Stores an image vector locally for recall on image turns and the library’s **Find similar images** action. Both compare existing vectors in the current chat. With no available image vector for the query, image-based matching uses identical files. |

**Waiting time.** Before planning, Aionema waits up to 3.5 seconds for image processing or 0.9 seconds for a text query vector. The service timeout and total reply time are separate. The planner uses the evidence available at that point, including keyword matches when semantic search is unavailable and recall is permitted. A background description can become searchable later without triggering a second reply. Busy workers, an exhausted budget or a failed request can leave the current image without a description.

**Usage and fees.** Daily processing and historical rebuilds share each Life’s call allowance of 1–10,000, defaulting to 100 per UTC day. Describing a new image costs one call. Each embedding task can use another, and a later text query can use one more. Within the same chat and authorization, identical files can reuse descriptions and image vectors even when captions differ. Reusing a text vector also requires an identical caption. Other chats process their own copies. Aionema reserves a call before sending a request, so failures can count. Tests and chat planning are separate. Check the provider’s bill for actual charges. Select **Refresh** to see picture, text vector and image vector counts, calls today and failures.

**Changing services or access.** Replacing the planner binding or invalidating an authorized vision or text embedding service ends the previous authorization and clears the visual index. Disabling visual memory, changing direct message access or toggling text semantic search also clears the index and keeps the original images. Changing the authorized image embedding service or turning off **Similar image search** clears only image vectors. Changing effective task parameters can invalidate a service. Retest and apply the affected tasks, then authorize the new setup for future messages. The daily limit can be adjusted without clearing the index. Calls already used that day still count.

<a id="visual-rebuild"></a>

### Historical rebuild recipients and fees

The rebuild preview lists authorized services and models, the maximum inputs for each service, the maximum calls and today’s remaining allowance. Vision receives original images that need descriptions. If enabled, Text embeddings receives visual records that need vectors, including descriptions, visible text, categories, tags and up to 500 characters of the caption. If enabled, Image embeddings receives original images that need image vectors. The rebuild calls only these indexing services. Ordinary chat can use the published index under its existing permissions.

The job reserves one unit of allowance per request. Reuse can lower that count. The job waits when the allowance runs out. Resuming an interrupted job or retrying failed items may send another request and incur a charge. The job rechecks source validity and permissions and skips invalid sources. Changes to authorized services or access invalidate the old job. Authorize the new settings and preview again. Cancelling discards staged entries. Content already sent remains subject to each provider’s retention policy. [Rebuild steps](chat.en.md#visual-rebuild)

<a id="visual-corrections"></a>

### Index effects of a visual correction

Saving, simulating and applying a correction run locally. Applying it makes the revised words searchable, removes the old text vector and keeps the image vector for the original file. If **Text semantic search** is already authorized, use **Rebuild historical index** to include the corrected message in the preview. Authorize the rebuild separately to send the corrected text to the text embedding service. Later ordinary model requests can use the corrected observation under the chat’s existing permissions. Each correction applies to one source message, so other messages with identical image bytes keep their own records. [Correction steps](chat.en.md#visual-corrections)

A source withdrawal clears its local visual record and correction history. Withdrawing visual memory authorization, changing a service in a way that invalidates that authorization, or clearing the entire visual index also clears its local correction histories. Changing only the image embedding service clears image vectors and keeps the text records and their histories.

<a id="switch-model"></a>

## Change the model for a life

1. Sign in as an administrator. Open **模型服务** and save the profiles you want to compare. For the first binding, select **使用此服务** to connect directly, or **先模拟比较** to compare first. The selected room supplies the comparison evidence. Choosing a different room leaves the active binding unchanged.
2. On the candidate service, choose **比较后切换**. Select up to 32 entries or dispositions from this room and edit the four questions about commitments, memory, expression and refusal. You can leave the evidence selection empty. **预览检查点与输入** freezes a checkpoint and shows the selected labels, details, scores and questions. Preparing this view makes zero provider calls.
3. Inspect the input, then select **运行模拟**. Each external profile gets at most four requests. A local reference means four external requests in total. Two external profiles mean eight. Each call uses up to 256 output tokens, subject to the profile’s lower limit. Only the selected room’s displayed evidence and questions enter the comparison. All conversations continue on the current binding. Trial replies go to a simulated sender.
4. Choose a scenario to read the answers side by side, including silence, refusal or an alternative. **查看输入与指纹** shows the projected JSON and SHA-256. The result also records the returned model ID and reported token usage. Select **将主体模型切换到…** to apply the candidate to every conversation. A cancelled, expired or changed source requires a fresh preview. Unconfirmed requests stay recorded and are never issued a second time by a retry.

The comparison belongs to the login, sample room, profile generations and evidence versions that created it. Its authorization lasts up to 15 minutes. Return to the original sample room and select **查看比较** to reopen an applied comparison. Source withdrawal, correction and erasure can retire the underlying report.

![Operator comparing the current and candidate model on a learned expression](../../assets/screens/model-switch.png)

**Rollback and detachment.** Open **主体模型切换记录**. Choose the previous binding, or **恢复 v…** for an earlier profile generation that is still available. A rollback creates a new global binding version and retains the LifeId, personality and messages. **解绑模型** immediately detaches the provider across the life. Saving a replacement configuration or credential for the active profile also detaches its old generation. A binding change cancels unsent replies in all rooms and discards late answers from the previous model. Requests already sent may still incur charges.

## Configure a profile

Copy the example from the repository root. Set the model ID to one enabled for your account or loaded by your local server. The examples illustrate service configuration. Record the exact model used for an experiment.

```sh
cp docs/guides/providers.example.json providers.local.json
```

| Profile type | API base and request | Authentication |
| --- | --- | --- |
| `openai` | `https://api.openai.com/v1` + `/responses`, with `store: false` | Bearer key |
| `deepseek` | `https://api.deepseek.com` + `/chat/completions` | Bearer key |
| `qwen` | Use the Model Studio base for your workspace and key region, ending in `/compatible-mode/v1`. The client appends `/chat/completions`. | Bearer key |
| `gemini` | `https://generativelanguage.googleapis.com/v1beta` + `/models/{id}:generateContent` | `x-goog-api-key` header |
| `openai_compatible` | Your `base_url` + `/chat/completions`, including self-hosted services | Optional Bearer key |

Put the **name** of a local environment variable in `api_key_env` and set its value using your shell or secret manager. Each profile reads its own credential only when selected. The `local` example uses a keyless server. For hosted services, use HTTPS. Enter the API base, including its version or tenant prefix, and leave the operation suffix to the client. A Responses-compatible gateway can use `openai` with its own `base_url` and key variable.

Each profile accepts `max_output_tokens` (default 1024 per call), `timeout_seconds` (default 60) and optional `temperature`. Omit temperature for models that fix their own sampling settings. Chat Completions sends the output cap as `max_tokens` by default. Set `"chat_token_field": "max_completion_tokens"` when the selected service or model requires it.

To control reasoning on a supported model, add `"reasoning": {"effort":"low"}` to the profile. A Responses request carries that object directly. Compatible Chat Completions requests use `reasoning_effort`, and Gemini uses `thinkingConfig.thinkingLevel`. The decision metadata records the requested level. The service defines which levels each model supports.

Deadline-based scheduling reserves input and maximum output before admitting a generation. The Responses and Gemini adapters use their provider's input-count endpoints for the complete request. A Chat Completions host can supply a verified `RequestTokenizer` for its model and message template. When the selected service cannot count the request, strictly budgeted scheduling reports the missing capability. Manual replay and the invitation study use their own explicit call limits.

## Run the synthetic conversation

```sh
cargo run --locked -p aionema-research --bin aionema-replay -- --api providers.local.json openai
```

The final argument selects the profile name, such as `deepseek`, `qwen`, `gemini` or `local`. API mode runs the relevant-promise policy once with up to four requests. The selected provider’s rates apply to hosted calls. A first error ends the run. To reproduce the fixed baseline, omit everything after `aionema-replay`.

For each accepted decision, inspect `detail.model_call`. It records the profile, provider, requested and returned model ID, prompt template, sampling settings and service-reported token counts. A missing counter is `null`. Input bytes in `Totals` describe the native context. A provider refusal, truncated answer or HTTP error ends the run as a provider error. A native `decline` is a valid subject decision.

The public CLI contract tests use loopback HTTP for all five profile types. They check request paths, credentials, scoped inputs, usage, refusal and timeout handling. Account availability and model behavior depend on the selected live service. [Executable contracts](../../crates/aionema-research/tests/provider_cli.rs)

For account-specific endpoint and model details, consult the provider’s documentation. [OpenAI Responses](https://platform.openai.com/docs/api-reference/responses/create) · [DeepSeek API](https://api-docs.deepseek.com/) · [Alibaba Cloud Model Studio](https://www.alibabacloud.com/help/en/model-studio/compatibility-of-openai-with-dashscope) · [Gemini generateContent](https://ai.google.dev/api/generate-content)
