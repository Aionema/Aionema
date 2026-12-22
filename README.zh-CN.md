<p align="center">
  <img src="assets/brand/aionema.svg" width="680" alt="Aionema 恒宇">
</p>

<h1 align="center">Aionema · 恒宇</h1>
<p align="center"><strong>A life of its own.</strong>　给予数字生命真正属于自己的完整一生。</p>

[双语首页](README.md) · [English](README.en.md) · [ChatBot 安装与使用](https://docs.aionema.chat/)

[下载 Beta RC.2](https://github.com/Aionema/Aionema/releases/tag/v0.1.0-beta.rc.2) · [Docker Compose](compose.release.yaml) · [原生插件 SDK](https://github.com/Aionema/Aionema-SDK)

给它起名，写下性格、喜好和厌恶，再接入 QQ 或 Telegram。同一份人格延续在每个会话里，聊天原文按来源授权。外部 Planner 决定何时接话，Replyer 负责表达。你可以调整群聊合批、送审概率和记忆衰减，展开一条消息查看模型调用、工具和引用。

**开始聊天**　从[部署手册](https://docs.aionema.chat/deploy/)选择安装包或容器。首次登录后创建生命档案，也可以导入已有档案。在管理台绑定外部模型服务，支持 OpenAI、兼容接口、DeepSeek、通义千问和 Gemini。可选的 Ethos5M 维护人格状态。

## main 分支的会话控制与日志

在「对话设置」切换「处理新消息」，立即同步到「适配器 → 来源与用量」。关闭后，平台会话只收存消息，管理台本地会话停用输入框。待发回复和约定会取消，主动发言需重新授权。开启后只处理新消息，原有提示词和送审概率保留。已停收的来源请先在「来源权限」恢复收件。

进入「日志」，按记录类型和调用角色筛选，点击「导出日志」。默认下载保留期内所有匹配的调用摘要，也可以只下载当前显示的记录。选择纯文本（.log）便于阅读，选择 JSON Lines（.jsonl）便于逐条分析。仅部署者在开发者模式下可勾选附上仍有权查看的请求体和返回体。正文可能含聊天原文和系统指令。

## main 分支的 MaiBot 备份导入

首次创建生命档案时，点击「从 MaiBot 导入」，选择 WebUI 导出的 ZIP。恒宇会显示上传、数据库恢复、媒体检查、回放、写入和索引进度。ZIP 总大小和消息条数不设固定上限。请为临时副本和新档案预留磁盘空间。

创建时沿用当前人设，其他人设保存在工作室。群聊与私聊分开保留，图片和表情包进入本机媒体库。打开会话的「更多操作 → 查看导入记录」可翻阅原文和下载可用附件。收件情况不明确的消息须经管理员核实后才可用于回答。

## main 分支的对话修复

启用图片理解后，Planner 会等当前图片的识别结果，再决定如何回应。展开消息的「查看过程」，可以区分仅接收、主动沉默和回复格式错误。有人在群里介绍自己后，Planner 可以在其他获准的会话中按账号查询对方自报的姓名。

## Beta RC.2 更新

- **收件和回复**　QQ 新对话自动出现在侧栏，初始仅接收。启用回复和学习后，可以分别调整各群的送审概率、合批条数与等待时间。管理台支持连续发送，切换规划或回复模型可直接生效。
- **回忆和表情**　Planner 能按需查找同一个人在其他会话中获准使用的经历，自主决定如何回应。图片与表情包分开处理，可以编辑表情的心情和释义。清空或删除会话前可预览涉及的消息和记忆。
- **本机检索**　启用 Ethos5M 后，可以把随附的 multilingual-e5-small 指定为文字向量模型，在本机检索语义相近的消息和图片描述。
- **学习整理**　可以为表达、黑话、人物画像、表情包和长期记忆单独分配模型。它会结合上下文推断黑话含义，在后台整理获准的消息。默认由 Planner 负责学习。
- **联网搜索**　在模型分工中选择 Tavily、Keenable 或 DeepSeek。私聊和群聊都由 Planner 判断搜索时机、查阅结果并按需追查。管理台会显示各轮工具、模型用量和停止信号。
- **插件市场**　按 MaiBot SDK 2.x 支持情况筛选插件，在独立详情页查看说明、版本、权限和可用接口。

## 数字生命研究

恒宇是用 Rust 构建的数字生命研究平台。你可以从同一个检查点出发，改变一段记忆或一种态度，比较主体的选择，并追溯每个决定用到的证据。

[MemoryRanker4M](docs/guides/research.zh-CN.md#memory-ranker4m) 可以先在本机预览哪些记忆适合本轮对话。你可以检查它为什么停下，或让它在必要证据之外选择补充材料。多人对话共享同一份人格，原文按来源授权。

## 运行第一个离线实验

一个月前，有人答应带红色星图，随后改成了蓝色。今天再问起这件事，谁会接话？在这个使用固定策略的离线示例里，`MentionsOnly` 跳过了这条没有点名的提问，`Relevant` 找到了更正记录。

安装 Rust 1.85 或更高版本和 C 编译器，在仓库根目录运行。

```sh
cargo run --locked -p aionema-research --bin aionema-replay
```

找到 `chart-question`，沿着 `evidence` 查看 `correction`，再核对模拟回执 `mock/chart-question`。两次回放使用相同的合成事件和固定模型输出。下一步可在同一检查点遮蔽经历或态度，检查实验输入。

## 许可与贡献

恒宇采用 [GNU AGPLv3](LICENSE)（AGPL-3.0-only）。本项目拒绝借助 Anthropic 产品获取、二次开发或再分发恒宇，也不接受以此方式完成的贡献。范围包括 Claude、Claude Code，以及通过 API、编辑器、模型网关或自动化流程调用的 Anthropic 产品。这项协作规则不改变 AGPLv3 授予的权利。

[如何 Fork 和贡献](CONTRIBUTING.md) · [Agent 指南](AGENTS.md)　每次向 PR 分支推送前均须由人类审核，由人类亲自发起 PR。Agent 不得提交 PR，包括草稿。

[研究与开发](docs/README.md) · [实验指南](docs/guides/research.zh-CN.md) · [源码](crates/) · [AGPL-3.0-only](LICENSE)
