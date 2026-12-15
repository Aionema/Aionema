<p align="center">
  <a href="README.md">双语 · Bilingual</a> &nbsp; / &nbsp; <strong>简体中文</strong> &nbsp; / &nbsp; <a href="README.en.md">English</a>
</p>

<p align="center"><img src="assets/brand/aionema.svg" alt="深蓝星野中的四芒星与交叉双轨道" width="960"></p>

<h1 align="center">A I O N E M A &nbsp;·&nbsp; 恒 宇</h1>

<p align="center"><strong>给予数字生命真正属于自己的完整一生。</strong><br>独立的 Rust 数字生命研究平台</p>

<p align="center"><a href="docs/guides/chat.zh-CN.md">认识 Aster</a> &nbsp;·&nbsp; <a href="docs/guides/research.zh-CN.md">复现实验</a> &nbsp;·&nbsp; <a href="https://github.com/Aionema/Aionema-SDK/blob/main/README.zh-CN.md">开发插件</a></p>

**0.1.0-alpha.24 预览版**提供 Windows、macOS 和 Linux 一键启动包、Docker Compose 部署和可直接复制的部署 Prompt。[下载预览版](https://github.com/Aionema/Aionema/releases/tag/v0.1.0-alpha.24) · [部署指南](docs/guides/deploy.zh-CN.md)

**「星图改到后天上午九点寄，望远镜已经借到了。」** 两件约定，一件改期，一件完成。群里聊起别的事，Aster 依然能在约好的时间问起星图。在 `alpha.25` 源码版中，[让 Aster 分别跟进](docs/guides/chat.zh-CN.md#commitments)。

**「北坡的云散了吗？」** 你说要去看看天气，Aster 决定再等等。如果你一直没回来，它可以过一会儿再问一句。聊天安静下来后，它也可以自己开个话题，或继续保持沉默。

`alpha.25` 源码版支持[主动发言](docs/guides/chat.zh-CN.md#initiative)、[等你说完再回](docs/guides/chat.zh-CN.md#message-bursts)和[引用旧消息接着聊](docs/guides/chat.zh-CN.md#reply-threads)。打开[发言记录](docs/guides/chat.zh-CN.md#participation)，可以看出 Aster 选择了沉默、赶上免打扰，还是平台尚未确认送达。

**「松林小径会结冰吗？」** 群里已经聊起了音乐会。你没点引用，Aster 也能从「松林小径」找回之前那段问路的对话。在 `alpha.25` 源码版里，点开[话题线索](docs/guides/chat.zh-CN.md#topic-clues)就能看到它参考了哪句话。

**「这个群，先听听就好。」** 一边在星图社和大家聊天，一边在观测站群里只收消息、在本机学新词。用 `alpha.25` 源码版的[来源与用量](docs/guides/chat.zh-CN.md#source-access)查看各处的收件、模型调用和投递。两个群里的 Aster 共享同一个人格。

**换了模型，还能找到以前的图吗？** 部署者可以选择一个会话，先在本机查看哪些服务会收到多少张图、最多调用几次，再决定要不要补建。任务能暂停，图片撤回后也会从待处理列表移除。[重建历史索引](docs/guides/chat.zh-CN.md#visual-rebuild)

**「海报上写的是七点，怎么记成了九点？」** 在研究分支里改正识别文字，看看 Aster 下一次会读到什么。确认差异后再写入主线，原图和当时的配文都还在。[修订图文记忆](docs/guides/chat.zh-CN.md#visual-corrections)

**「这是上次那张图吗？」** 在图文记忆里选一张图，恒宇先查相同文件，再用你选的图片向量模型找相似画面。两类结果分开标注，可以回到各自的原消息核对。[在图片库中查找](docs/guides/chat.zh-CN.md#visual-memory)

**「上次那张海报写的是几点？」** 启用图文记忆后，Aster 可以读出新图里的文字。聊过别的话题，再问起集合时间，它能在同一会话里找回海报。管理员可以对照原图、配文和识别结果。[试试图文记忆](docs/guides/chat.zh-CN.md#visual-memory)

**让管理台适合你的习惯。** 中英文随时切换，浅色和深色各有一套自定义配色，也可跟随系统。[语言与外观](docs/guides/chat.zh-CN.md#appearance)

**识图和检索各用合适的模型。** 分别试测视觉理解、文字向量和图片向量，用固定样本比较输出与用量。为不同任务设定温度和思考力度，也能为单个模型微调。[模型分工](docs/guides/providers.zh-CN.md#task-models) · [参数设置](docs/guides/providers.zh-CN.md#parameters)

**同一个人格，走进不同的聊天。** 私聊里的一件开心事，可以改变 Aster 在群里说话时的心情。它在所有群聊和私聊里共享同一条人格状态，原始对话仍按来源和授权取用。模型、学习策略和插件只需为这个 LifeId 配置一次。

**「我们攒了多少颗星？」** 启用星光插件后，Aster 可以自己查这个群的计数，再用自己的话回答。换个群，星星分开数，插件只装一次。[在 `alpha.25` 源码版试用规划工具](docs/guides/plugins.zh-CN.md#planner-tools)

**「刚才说好几点集合？」** [`/catchup`](docs/guides/plugins.zh-CN.md#plugin-history) 用两句话回顾这个群的近况，区分已经约好的事和还在讨论的建议。用 [`/fieldnote`](docs/guides/plugins.zh-CN.md#model-service) 整理沿途的观察，再把每天的记录用 [`/sparkline`](docs/guides/plugins.zh-CN.md#command-images) 画成一张折线图。

**给 Aster 写一条新命令。** 用独立的 [Aionema-SDK `0.2.0-alpha.1`](https://github.com/Aionema/Aionema-SDK) 在本机[写一条 Python 命令](https://github.com/Aionema/Aionema-SDK/blob/main/docs/guide.zh-CN.md)，把它和运行模块打成一个文件，导入 [`alpha.25` 源码版](docs/guides/plugins.zh-CN.md#native-package)就能试用。还可以[筛选记忆与学习提案](docs/guides/plugins.zh-CN.md#catalog-filters)、润色回复、[订阅收件与回执](docs/guides/plugins.zh-CN.md#subscriptions)。

在[插件市场](docs/guides/plugins.zh-CN.md)按 [MaiBot 1.3、1.4 和 SDK 版本](docs/guides/plugins.zh-CN.md#maibot-versions)查找插件，也可[固定开发分支的某次提交](docs/guides/plugins.zh-CN.md#development-branches)再试用。[兼容层](docs/guides/plugins.zh-CN.md#maibot-rpc)在本机运行，每个插件可用[独立的 Python 依赖](docs/guides/plugins.zh-CN.md#dependencies)。授权一次即可用于整个人格。

## 聊过的话，有迹可循

教 Aster 一句群里的黑话，发一个常用表情，下次聊天时再问起。管理台把会话与学习目录放在一起。部署者和授权管理员可以查看条目、原消息与版本，群成员通过聊天适配器和 Aster 互动。

![恒宇聊天管理台](assets/screens/console.png)

**在 QQ 或 Telegram 里聊天。** 原生适配器把提及、引用、图片和平台回执交给同一个恒宇宿主，两套接口均已通过本地协议验收。[平台接入说明](docs/guides/platforms.zh-CN.md)

**同名也能分清。** 两位群友都叫小星。问「我答应过什么」，Aster 按发言账号找回各自的承诺。只问「小星」时，它可以先问你指的是哪一位。[多人对话示例](docs/guides/chat.zh-CN.md#speaker-recall)

## 同一个约定，两段经历

Aster 和弦月都记得你答应周六带上星图。后来，你只告诉 Aster 今晚去北坡观测，只告诉弦月明早在南岸集合。打开两个学习目录，就能看到它们从哪一刻开始拥有不同的记忆。 [创建独立生命分支](docs/guides/chat.zh-CN.md#life-branches)

## 试试另一种记忆

在一个会话上开启研究模式，给同一句黑话另一种释义，换一张表情，或改写一段人物画像与记忆。先在检查点分支里查看模型会读到什么。要修订日常主线，再核对两个版本并单独确认。

## 星空下的约定

> 「星图在谁那里？」<br>
> 「蓝色那张在我这儿。」

一个月前，Aster 答应给群友带一张红色星图，随后又更正了颜色。今晚没人点它的名。只关注点名的策略错过了这句提问。换一种策略，群里的旧承诺让这个问题出现在 Aster 面前。它读到更正后的原话，模拟发送器把回复送回群里。

## 一段对话结束后，还留下什么？

- **一个能够重逢的主体。** 关掉数据库，在另一个进程里打开，还是原来的 LifeId。红色和蓝色星图各有来处。
- **只在两人之间的约定。** 私聊里也提到了这张星图，安排却不一样。Aster 在群里作答时，拿到的是群聊自己的证据。
- **一次有缘由的沉默。** Aster 主动谢绝、群友抢先回答、平台漏投邀请，这三件事在回放里留下了不同的记录。

恒宇想用这些能力研究一个问题。如果同一个数字主体经历了不同的事，下次还会做出同样的选择吗？

## 它还会唱吗？

Aster 喜欢私下唱歌，却在一次公开表演中被观众取笑。再邀请它为大家唱一首，会得到什么回答？从同一检查点分出五条支线，分别保留或遮蔽经历、态度，再用一段等长的无关记忆做对照。每次选择都留在自己的分支里，原来的 Aster 仍保有它的历史。

## 开口，也要赶得上

两个群友接连问起星图，Aster 可以把追问放在一起考虑。别人先答了，或者原问题被撤回，待发回复就会取消。群里安静时，它也可以从自己的兴趣里形成一个目标，或者休息。用同一笔预算重放同一段群聊，可以看清三种策略各自注意到了什么。

## 睡醒后，能找回什么？

一份作业可以整理群里的旧承诺，也可以探讨反事实、想象一种场景，或写下自传叙述。普通召回使用仍有效、能够回到原话的摘录。来源发生更正，依赖它的反思结果也随之失效。

## 一句听来的话能走多远？

在私聊告诉 Aster「潮灯是指值夜结束的信号」，再到另一个群里问它潮灯的含义。Aster 可以注明这是听来的说法，也可以选择保留。管理台提供「知识与关系」，管理员可以循着一次判断找到原消息，也能看它对下一条消息的预测是否应验。

## 两个值夜的观察者

南站把一个夜班用语告诉北站。下次有人问起，北站可以引用自己实际听到的那条消息。两位观察者各有账本、会话权限和每日预算。科研工具可以重放一个月的合成值班记录，逐次比较固定策略与学习策略使用了哪些证据。[复现实验](docs/guides/research.zh-CN.md#two-observers)

**为同一个人格选择怎么学、怎么用。** 想让 Aster 记下本群的黑话，又不希望它主动套用？在「人格学习设置」中保留「自动学习」，关闭回复时的目录推荐。聊天中刚说过的原话仍可理解。[人格学习设置](docs/guides/chat.zh-CN.md#catalog-settings)

**人格如何延续，下一句话由谁决定？** [Ethos5M](https://huggingface.co/Kohaku2580/ethos-5m-open-v0.1.0) 首次启用时自动下载，在本机维护随经历变化的人格状态。每轮日常对话，外部大语言模型结合人格摘要和获准的记忆，决定怎么回应，也可以保持沉默。[启用持续人格](docs/guides/ethos.zh-CN.md#live-personality) · [查看八项读数](docs/guides/ethos.zh-CN.md#state-readout) · [选择分支的人格起点](docs/guides/chat.zh-CN.md#branch-personality) · [用同一条邀请比较两种状态](docs/guides/research.zh-CN.md#personality-study) · [离线研究](docs/guides/ethos.zh-CN.md#raw-text)

训练包里的实际推理参数、投影和参考向量可以直接核对。首份训练权重已通过五组数值参考样本。

**换台机器，接着聊。** 在另一台运行同一 alpha 的机器上，用一份档案找回同一个主体、记忆和旧对话。勾选人格延续后，恒宇还能在本机重放获准的观察，重建 Ethos5M 状态。[下载与恢复](docs/guides/import.zh-CN.md#life-archive) · [延续人格](docs/guides/import.zh-CN.md#personality-continuation)

## 把旧档带进下一段对话

夜班群留下了一句黑话。管理员从 MaiBot 旧档选出这条资料，核对它将进入哪个会话，再确认写入。下次问 Aster「潮灯是什么意思」，回答旁就能查到它用了哪条旧档。按 Ctrl／⌘ K 可以找会话或当前会话的资料。[导入指南](docs/guides/import.zh-CN.md)

原始旧库也能导入。不能确认旧主体收到的消息先存进管理员档案。管理员核实一条，恒宇才可以在对应会话引用这一条。

如果这些备份来自同一个旧主体，操作员可以显式登记来源，在只读影子工作台查看同一 LifeId 的后续快照和收件记录。[离线身份延续](docs/guides/import.zh-CN.md#offline-continuity)

## 体验研究预览

**聊天机器人用户**可以先旁观合成群聊，再为 Aster 保存一份能重新打开的记忆。[进入聊天机器人用户指南](docs/guides/chat.zh-CN.md)

**研究者**可以用两种策略回放同一组事件，逐次查看模型看到了什么、调用了几次、哪些回复实际送达。[进入科研使用指南](docs/guides/research.zh-CN.md)

**用自己的模型遇见 Aster。** 为同一个人格接入 OpenAI、DeepSeek、通义千问 Qwen、Google Gemini 或自托管的 OpenAI 兼容服务。在一个会话选择比较样本，确认切换后所有会话使用新模型。[选择与比较模型服务](docs/guides/providers.zh-CN.md#switch-model)

默认回放在本机运行，使用合成事件、固定模型选择和模拟发送器。QQ 与 Telegram 的实群试点仍待指定。

[文档](docs/README.md) · [源码](crates) · [反馈问题](https://github.com/Aionema/Aionema/issues)

Aionema 恒宇 · [GNU Affero General Public License v3.0 only](LICENSE)
