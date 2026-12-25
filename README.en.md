<p align="center">
  <img src="assets/brand/aionema.svg" width="680" alt="Aionema 恒宇">
</p>

<h1 align="center">Aionema · 恒宇</h1>
<p align="center"><strong>A life of its own.</strong>　给予数字生命真正属于自己的完整一生。</p>

[Bilingual home](README.md) · [简体中文](README.zh-CN.md) · [ChatBot setup and use](https://docs.aionema.chat/en/)

[Download Beta RC.3](https://github.com/Aionema/Aionema/releases/tag/v0.1.0-beta.rc.3) · [Docker Compose](compose.release.yaml) · [Native plugin SDK](https://github.com/Aionema/Aionema-SDK)

Give your Life a name, a personality and a few likes and dislikes. Connect QQ or Telegram. One personality carries across chats, with separate permissions for each source. An external planner decides when to join in. A replyer writes the message. Tune group batching, review probability and memory decay, then inspect the calls, tools and citations behind a turn.

**Start chatting**　Choose a package or a container in the [deployment guide](https://docs.aionema.chat/en/deploy/). Create or import a Life at first sign-in and assign an external model service. Aionema supports OpenAI, compatible APIs, DeepSeek, Qwen and Gemini. Optional Ethos5M maintains the personality state.

## Development builds · Planning limits and language learning

- **Learning settings → Context & memory** sets the planning limit for every chat. The default is 8 rounds and the range is 1–32. A batch review, a full plan and each replan count separately. At the limit the host ends the turn if further lookup would be needed. The Replyer can finish a reply selected in the last round.
- **Learning settings → Learning & suggestions** sets how often to interpret recurring slang and expressions. The default is every 3 uses and the range is 1–100. Each entry counts distinct authorized messages from the same speaker in the same chat. A background call uses the Learner or, if unassigned, the Planner model. Each call is metered separately. Open the catalog to see counts, meanings and usage.

## WebUI passwords in development builds

On first sign-in with this source build, use `deployer` and the token shown at first launch, or the initial value of `AIONEMA_ADMIN_TOKEN` if configured. Administrators use their own account names and invitation tokens. When upgrading from RC.3, sign in again with your previous token. Set a password to enter the console. This retires the token.

Use at least eight characters with uppercase and lowercase letters, a digit and a symbol. Under **Web interface → Change password**, enter your current password and the new one. Saving signs that account out on every device. If you lose the password or initial token, run `aionema admin reset-password deployer` on the host with the original data directory selected. The command issues a one-use token. For another administrator, replace `deployer` with their account name.

## Development builds · Chat history and GPU support

When creating a Life from MaiBot, group chats use the group name and private chats use the contact name. Chats with identical names stay separate. Imported messages are available for recall immediately, even when the source has no receipt timestamp. Upgrading admits previously pending messages while preserving revocations and erasures.

The planner can look up imported conversations, expressions, terminology and profile notes across chats for the same Life. Global and multi-chat entries live in the studio. Terms without definitions remain candidates. Entries archived or marked as non-slang in the source stay in the archive. The preview explains which records were imported, archived or skipped.

Docker supports CUDA, ROCm, OpenCL and Intel oneAPI. Containers on a Mac can use Apple MPS through a local service. [Configure Docker and check the device](docs/guides/research.en.md#choose-a-local-inference-device).

## New in Beta RC.3

### Images and prompts

In **Models → Tasks → Image understanding → Output token limit**, set the budget for each vision response (1–131,072 tokens). Leave it blank to inherit the model settings, which default to 1,024 tokens. Descriptions, OCR and tags share the budget. A low limit may leave the JSON response incomplete. Aionema preserves valid descriptions in full. Click an image or sticker in a chat or reply thread to read it locally without another model call.

Open **Research mode → System prompts** to edit this Life’s outbound instructions for planning, writing, group review, learning, vision, memory, search, plugins, reflection and service tests. Preview drafts, restore individual defaults and save across chats. The host enforces source permissions, tool access and response validation independently.

### Chat controls and logs

**Chat settings → Process new messages** takes effect immediately and stays in sync with **Sources & usage**. Turning it off keeps platform chats in receive-only mode and disables the composer for local chats. It cancels pending replies and commitments and revokes proactive messaging. Turning it back on applies your existing instructions and review probability to new messages only. For a disabled source, restore receiving in **Source access** first.

In **Logs**, filter by entry type and role, then choose **Export logs**. Download summaries of all matching calls still retained or just the visible entries. Choose plain text (.log) for reading or JSON Lines (.jsonl) for analysis. Only the owner with Developer logging enabled can opt in to include accessible request and response bodies. These may contain private messages and system instructions.

### MaiBot import

Choose **Import from MaiBot** and select a ZIP exported from the WebUI. Follow upload, database recovery, media checks, replay, writing and indexing in the console. There is no fixed cap on ZIP size or message count. Leave disk space for temporary copies and the new Life.

The current persona seeds the Life. Other personas stay in the studio. Chats remain separate and media has its own local library. In a chat, open **More actions → Imported history** to browse the original records and download available attachments.

### Chat fixes

With vision enabled, the Planner waits for the current image description before deciding how to respond. Open **View steps** to distinguish a receive-only message, a choice to stay silent and a reply format error. After someone introduces themselves in a group, the Planner can look up their self-reported name by account in other authorized chats.

## Chat and model roles

- **Conversations**　New QQ chats appear automatically in receive-only mode. Enable replies and learning, then set review probability, batch size and maximum wait for each group. Queue messages while the console prepares a reply, or switch the Planner or Replyer directly.
- **Recall and stickers**　The Planner can consult a participant’s permitted experiences across chats and decide how to respond. Photos and stickers are handled separately. Edit a sticker’s mood and meaning, or preview which records will be erased when clearing or deleting a chat.
- **Local recall**　With Ethos5M enabled, assign its multilingual-e5-small encoder to text embeddings. It can find related messages and image captions on your device.
- **Learning**　Assign a Learner to distinguish expressions from slang, infer meanings in context and organize profiles, stickers and long-term memories in the background. The Planner handles learning by default.
- **Web search**　Choose Tavily, Keenable or DeepSeek under Tasks. In direct and group chats, the Planner decides when to search and whether to refine the query. Expand a turn to see the tool calls, model usage and stop signal.
- **Plugin marketplace**　Filter plugins by MaiBot SDK 2.x support. Each detail page shows documentation, versions, permissions and supported interfaces.

## Digital life research

Aionema is a Rust platform for digital life research. Branch from one checkpoint, vary a memory or disposition, and trace each decision back to its evidence.

[MemoryRanker4M](docs/guides/research.en.md#memory-ranker4m) can preview which memories fit the current turn. Inspect why it stopped or let it choose supporting material alongside required evidence. Conversations share one personality while source permissions govern access to the original text.

## Run the first offline experiment

A month ago, someone promised to bring a red star chart, then changed it to blue. In this offline fixture, `MentionsOnly` skips the unaddressed question. `Relevant` finds the correction.

With Rust 1.85+ and a C compiler, run this from the repository root.

```sh
cargo run --locked -p aionema-research --bin aionema-replay
```

Find `chart-question`, follow `evidence` to `correction` and check the simulated receipt `mock/chart-question`. Both runs use the same synthetic events and fixed model outputs. Next, inspect the inputs for a matched study that masks a memory, its resulting disposition, or both.

## License and contributions

Aionema is licensed under [GNU AGPLv3](LICENSE) (AGPL-3.0-only). The project rejects the use of Anthropic products to obtain, develop, modify or redistribute Aionema and declines contributions made that way. This includes Claude, Claude Code and Anthropic products accessed through APIs, editors, gateways or automation. This project policy leaves the rights granted by AGPLv3 unchanged.

[How to fork and contribute](CONTRIBUTING.md) · [Agent guide](AGENTS.md)　A human must review each push to a PR branch in advance and open the PR personally. Agents may never submit PRs, including drafts.

[Research and development](docs/README.md) · [Experiment guide](docs/guides/research.en.md) · [Source](crates/) · [AGPL-3.0-only](LICENSE)
