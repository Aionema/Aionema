<p align="center">
  <img src="assets/brand/aionema.svg" width="680" alt="Aionema 恒宇">
</p>

<h1 align="center">Aionema · 恒宇</h1>
<p align="center"><strong>A life of its own.</strong>　给予数字生命真正属于自己的完整一生。</p>

<p align="center">
  <a href="README.zh-CN.md">简体中文</a> · <a href="README.en.md">English</a> · <a href="docs/README.md">研究文档 / Research</a> · <a href="https://docs.aionema.chat/">ChatBot 手册</a>
</p>

[Beta RC.3 · 下载 / Downloads](https://github.com/Aionema/Aionema/releases/tag/v0.1.0-beta.rc.3) · [Docker Compose](compose.release.yaml) · [插件 SDK / Plugin SDK](https://github.com/Aionema/Aionema-SDK)

给它起名，写下性格、喜好和厌恶，再接入 QQ 或 Telegram。同一份人格延续在每个会话里，聊天原文按来源授权。外部 Planner 决定何时接话，Replyer 负责表达。你可以调整群聊合批、送审概率和记忆衰减，展开一条消息查看模型调用、工具和引用。

Give your Life a name, a personality and a few likes and dislikes. Connect QQ or Telegram. One personality carries across chats, with separate permissions for each source. An external planner decides when to join in. A replyer writes the message. Tune group batching, review probability and memory decay, then inspect the calls, tools and citations behind a turn.

## 规划与学习（开发版） / Planning and learning in development builds

- 在「学习设置 → 上下文与记忆」设置思考轮数上限，默认 8 轮，可选 1–32 轮。群聊短读、首次完整规划和重新规划都计入上限。到达上限仍需继续查找时，本次处理结束。最后一轮已选定的回复可由 Replyer 写完。
- 在「学习设置 → 学习与推荐」设置黑话与表达的推断门槛，默认每 3 条用例推断一次，可选 1–100。每个词条按同一会话中同一发言人的获准用例累计，同一消息只计一次。后台优先使用学习整理模型，没有单独绑定时沿用规划模型。每次推断单独计入用量。打开学习目录可查看出现次数、释义和用法。

- **Learning settings → Context & memory** sets the planning limit for every chat. The default is 8 rounds and the range is 1–32. A batch review, a full plan and each replan count separately. At the limit the host ends the turn if further lookup would be needed. The Replyer can finish a reply selected in the last round.
- **Learning settings → Learning & suggestions** sets how often to interpret recurring slang and expressions. The default is every 3 uses and the range is 1–100. Each entry counts distinct authorized messages from the same speaker in the same chat. A background call uses the Learner or, if unassigned, the Planner model. Each call is metered separately. Open the catalog to see counts, meanings and usage.

## WebUI 登录密码（开发版） / WebUI passwords in development builds

本版源码首次登录时，部署者使用账号 `deployer` 和首次启动时显示的令牌。配置了 `AIONEMA_ADMIN_TOKEN` 时，使用该变量的初始值。授权管理员使用自己的账号和邀请令牌。从 RC.3 升级后，请用原令牌重新登录。设置密码后才能进入管理台，初始令牌随即失效。

On first sign-in with this source build, use `deployer` and the token shown at first launch, or the initial value of `AIONEMA_ADMIN_TOKEN` if configured. Administrators use their own account names and invitation tokens. When upgrading from RC.3, sign in again with your previous token. Set a password to enter the console. This retires the token.

[修改与重置密码](README.zh-CN.md#webui-登录密码开发版) · [Change or reset a password](README.en.md#webui-passwords-in-development-builds)

## 开发版 · 导入和 GPU / Imports and GPU support

从 MaiBot 创建生命档案时，群聊显示群名，私聊显示对方的名字。同名会话各自保留。历史消息导入后即可回忆，原库没有收件时间的消息也不用逐条核实。升级后会自动补入先前待核实的记录，已撤销或擦除的内容保持原状。

When creating a Life from MaiBot, group chats use the group name and private chats use the contact name. Chats with identical names stay separate. Imported messages are available for recall immediately, even when the source has no receipt timestamp. Upgrading admits previously pending messages while preserving revocations and erasures.

Docker 支持 CUDA、ROCm、OpenCL 和 Intel oneAPI。Mac 上的容器可以通过本机服务调用 Apple MPS。[按设备配置 Docker 和检查计算结果](docs/guides/research.zh-CN.md#选择本机推理设备)。

Docker supports CUDA, ROCm, OpenCL and Intel oneAPI. Containers on a Mac can use Apple MPS through a local service. [Configure Docker and check the device](docs/guides/research.en.md#choose-a-local-inference-device).

## Beta RC.3 · 本次更新 / What’s new

### 图片理解与提示词 / Images and prompts

在「模型 → 分工 → 图片理解 → 输出 Token 上限」设置每次视觉调用的输出预算（1–131,072 tokens）。留空沿用模型设置，未配置时为 1,024 tokens。描述、图中文字和标签共用这份额度。上限过低可能导致模型返回不完整的 JSON。恒宇完整保留通过校验的描述，点击对话或引用串中的图片、表情包即可查看，无需再次调用模型。

进入「研究模式 → 系统 Prompt」，按分组调整本主体的外发提示词，包括规划、回复、短读、学习、看图、记忆、搜索、插件、反思和试测。可以预览草稿、单项恢复默认并一起保存。保存会影响所有会话。会话授权、工具权限和输出校验仍由宿主执行。

In **Models → Tasks → Image understanding → Output token limit**, set the budget for each vision response (1–131,072 tokens). Leave it blank to inherit the model settings, which default to 1,024 tokens. Descriptions, OCR and tags share the budget. A low limit may leave the JSON response incomplete. Aionema preserves valid descriptions in full. Click an image or sticker in a chat or reply thread to read it locally without another model call.

Open **Research mode → System prompts** to edit this Life’s outbound instructions for planning, writing, group review, learning, vision, memory, search, plugins, reflection and service tests. Preview drafts, restore individual defaults and save across chats. The host enforces source permissions, tool access and response validation independently.

### 会话控制与日志 / Chat controls and logs

「对话设置 → 处理新消息」与「适配器 → 来源与用量」即时同步。关闭后，平台会话只收消息，暂停规划、回复、自动学习和插件处理。重新开启后沿用本会话的设置，只处理新消息。

**Chat settings → Process new messages** stays in sync with **Sources & usage**. Turning it off keeps platform chats in receive-only mode and pauses planning, replies, automatic learning and plugins. Turning it back on applies the saved settings to new messages only.

进入「日志」，按记录类型和调用角色筛选，点击「导出日志」。默认下载保留期内所有匹配的调用摘要，也可以只下载当前显示的记录。选择纯文本（.log）便于阅读，选择 JSON Lines（.jsonl）便于逐条分析。仅部署者在开发者模式下可勾选附上仍有权查看的请求体和返回体。正文可能含聊天原文和系统指令。

In **Logs**, filter by entry type and role, then choose **Export logs**. Download summaries of all matching calls still retained or just the visible entries. Choose plain text (.log) for reading or JSON Lines (.jsonl) for analysis. Only the owner with Developer logging enabled can opt in to include accessible request and response bodies. These may contain private messages and system instructions.

### MaiBot 备份导入 / MaiBot import

首次创建生命档案时，点击「从 MaiBot 导入」，选择 WebUI 导出的 ZIP。恒宇会显示上传、数据库恢复、媒体检查、回放、写入和索引进度。ZIP 总大小和消息条数不设固定上限。请为临时副本和新档案预留磁盘空间。

创建时沿用当前人设，其他人设保存在工作室。群聊与私聊分开保留，图片和表情包进入本机媒体库。打开会话的「更多操作 → 查看导入记录」可翻阅原文和下载可用附件。

Choose **Import from MaiBot** and select a ZIP exported from the WebUI. Follow upload, database recovery, media checks, replay, writing and indexing in the console. There is no fixed cap on ZIP size or message count. Leave disk space for temporary copies and the new Life.

The current persona seeds the Life. Other personas stay in the studio. Chats remain separate and media has its own local library. In a chat, open **More actions → Imported history** to browse the original records and download available attachments.

### 对话修复 / Chat fixes

启用图片理解后，Planner 会等当前图片的识别结果，再决定如何回应。展开消息的「查看过程」，可以区分仅接收、主动沉默和回复格式错误。有人在群里介绍自己后，Planner 可以在其他获准的会话中按账号查询对方自报的姓名。

With vision enabled, the Planner waits for the current image description before deciding how to respond. Open **View steps** to distinguish a receive-only message, a choice to stay silent and a reply format error. After someone introduces themselves in a group, the Planner can look up their self-reported name by account in other authorized chats.

## 聊天与模型分工 / Chat and model roles

QQ 消息抵达时，对话会自动出现在侧栏。启用回复与学习后，可以给每个群设置独立的接话节奏。Planner 能按需查找同一个人在其他会话中获准使用的经历。表情包有自己的心情和释义，插件市场可按 MaiBot SDK 2.x 支持情况筛选。

QQ conversations appear in the sidebar on arrival. Enable replies and learning, then set the pace for each group. The Planner can consult a participant’s permitted experiences across chats. Stickers have moods and meanings of their own. Filter the plugin market by MaiBot SDK 2.x support.

**本机记忆检索 · Local recall**　启用 Ethos5M 后，可以把随附的 multilingual-e5-small 指定为文字向量模型，在本机检索语义相近的消息和图片描述。

With Ethos5M enabled, assign its multilingual-e5-small encoder to text embeddings. It can find related messages and image captions on your device.

**学习与搜索 · Learning and search**　为表达、黑话、人物、表情包和长期记忆指定学习整理模型。私聊和群聊中的 Planner 都可以按需搜索，读完结果再决定是否继续查找或交给 Replyer 撰写回答。

Assign a Learner to organize expressions, slang, profiles, stickers and long-term memories. In direct and group chats, the Planner can search the web, review the results and decide whether to refine the query or hand a draft to the Replyer.

## 数字生命研究 · Digital life research

恒宇是用 Rust 构建的数字生命研究平台。你可以从同一个检查点出发，改变一段记忆或一种态度，比较主体的选择，并追溯每个决定用到的证据。

Aionema is a Rust platform for digital life research. Branch from one checkpoint, vary a memory or disposition, and trace each decision back to its evidence.

[MemoryRanker4M · 记忆选择](docs/guides/research.zh-CN.md#memory-ranker4m) · [Local inference](docs/guides/research.en.md#memory-ranker4m) · [Model weights](https://huggingface.co/Kohaku2580/Aionema-MemoryRanker4M)

## 本地研究示例 · Replay a decision offline

一个月前，有人答应带红色星图，随后改成了蓝色。今天再问起这件事，谁会接话？在这个使用固定策略的离线示例里，`MentionsOnly` 跳过了这条没有点名的提问，`Relevant` 找到了更正记录。

A month ago, someone promised to bring a red star chart, then changed it to blue. In this offline fixture, `MentionsOnly` skips the unaddressed question. `Relevant` finds the correction.

```sh
cargo run --locked -p aionema-research --bin aionema-replay
```

准备 Rust 1.85+ 和 C 编译器。在仓库根目录运行，查找 `chart-question` → `correction` → `mock/chart-question`。合成事件、固定模型输出与模拟回执均在本地处理。

Run from the repository root with Rust 1.85+ and a C compiler. The replay uses synthetic events, fixed model outputs and a simulated sender.

## 许可与贡献 · License and contributions

恒宇采用 [GNU AGPLv3](LICENSE)（AGPL-3.0-only）。本项目拒绝借助 Anthropic 产品获取、二次开发或再分发恒宇，也不接受以此方式完成的贡献。范围包括 Claude、Claude Code，以及通过 API、编辑器、模型网关或自动化流程调用的 Anthropic 产品。这项协作规则不改变 AGPLv3 授予的权利。

[如何 Fork 和贡献](CONTRIBUTING.md) · [Agent 指南](AGENTS.md)　每次向 PR 分支推送前均须由人类审核，由人类亲自发起 PR。Agent 不得提交 PR，包括草稿。

Aionema is licensed under [GNU AGPLv3](LICENSE) (AGPL-3.0-only). The project rejects the use of Anthropic products to obtain, develop, modify or redistribute Aionema and declines contributions made that way. This includes Claude, Claude Code and Anthropic products accessed through APIs, editors, gateways or automation. This project policy leaves the rights granted by AGPLv3 unchanged.

[How to fork and contribute](CONTRIBUTING.md) · [Agent guide](AGENTS.md)　A human must review each push to a PR branch in advance and open the PR personally. Agents may never submit PRs, including drafts.

[实验指南](docs/guides/research.zh-CN.md) · [Research guide](docs/guides/research.en.md) · [ChatBot handbook](https://docs.aionema.chat/en/) · [AGPL-3.0-only](LICENSE)
