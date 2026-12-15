<p align="center">
  <strong>双语 · Bilingual</strong> &nbsp; / &nbsp; <a href="README.zh-CN.md">简体中文</a> &nbsp; / &nbsp; <a href="README.en.md">English</a>
</p>

<p align="center">
  <img src="assets/brand/aionema.svg" alt="Aionema 恒宇 · a four-pointed star and two crossing orbits" width="960">
</p>

<h1 align="center">A I O N E M A &nbsp;·&nbsp; 恒 宇</h1>

<p align="center">
  <strong>A life of its own.</strong><br>
  给予数字生命真正属于自己的完整一生。
</p>

<p align="center">
  <a href="docs/guides/chat.zh-CN.md">认识 Aster</a> · <a href="docs/guides/chat.en.md">Meet Aster</a>
  &nbsp;&nbsp;|&nbsp;&nbsp;
  <a href="docs/guides/research.zh-CN.md">复现实验</a> · <a href="docs/guides/research.en.md">Reproduce the study</a>
</p>

恒宇是一个独立的 Rust 数字生命研究平台。先和 Aster 聊天，再从它记得的一件事出发，让两段不同的经历继续发展。

Aionema is an independent Rust platform for digital life research. Chat with Aster, follow a memory back to its source, then watch two lives take different paths from the same starting point.

<p align="center">
  <a href="https://github.com/Aionema/Aionema/releases/tag/v0.1.0-alpha.24"><strong>下载预览版 · Download 0.1.0-alpha.24</strong></a>
  &nbsp; · &nbsp; <a href="docs/README.md">使用文档 · Docs</a>
  &nbsp; · &nbsp; <a href="https://github.com/Aionema/Aionema-SDK">插件开发 · Python SDK</a>
</p>

## 同一个约定，两段经历 · One promise, two histories

Aster 和弦月都记得你答应周六带上星图。后来，你只告诉 Aster 今晚去北坡观测，只告诉弦月明早在南岸集合。打开两个学习目录，就能看到它们从哪一刻开始拥有不同的记忆。

Aster and Crescent both remember your promise to bring a star chart on Saturday. Only Aster knows where to watch the sky tonight. Only Crescent knows where to meet in the morning. Open their catalogs side by side to see where their histories diverged.

![弦月和 Aster 的学习目录 · The two lives side by side](assets/screens/life-branches.png)

**「星图改到后天上午九点寄，望远镜已经借到了。」** 两件约定，一件改期，一件完成。群里聊起别的事，Aster 依然能在约好的时间问起星图。在 `alpha.25` 源码版中，[让 Aster 分别跟进](docs/guides/chat.zh-CN.md#commitments)。

**“I’ll mail the chart on Friday at 9 am. I’ve already borrowed the telescope.”** One plan moves, the other is done. Aster can [follow up on each commitment](docs/guides/chat.en.md#commitments) even after the chat moves on. Available in the `alpha.25` source build.

**「北坡的云散了吗？」** 你说要去看看天气，Aster 决定再等等。如果你一直没回来，它可以过一会儿再问一句。聊天安静下来后，它也可以自己开个话题，或继续保持沉默。

`alpha.25` 源码版支持[主动发言](docs/guides/chat.zh-CN.md#initiative)、[等你说完再回](docs/guides/chat.zh-CN.md#message-bursts)和[引用旧消息接着聊](docs/guides/chat.zh-CN.md#reply-threads)。打开[发言记录](docs/guides/chat.zh-CN.md#participation)，可以看出 Aster 选择了沉默、赶上免打扰，还是平台尚未确认送达。

**“Did the clouds clear over North Ridge?”** You stepped out to check the sky. Aster chose to wait. If you haven’t come back, Aster can check in later. When the chat goes quiet, Aster can start a new conversation or leave the moment undisturbed.

In the `alpha.25` source build, [allow proactive messages](docs/guides/chat.en.md#initiative), [give people time to finish](docs/guides/chat.en.md#message-bursts) or [pick up an earlier thread](docs/guides/chat.en.md#reply-threads). The [reply log](docs/guides/chat.en.md#participation) distinguishes a choice to stay silent from quiet hours or an unconfirmed delivery.

**「松林小径会结冰吗？」** 群里已经聊起了音乐会。你没点引用，Aster 也能从「松林小径」找回之前那段问路的对话。在 `alpha.25` 源码版里，点开[话题线索](docs/guides/chat.zh-CN.md#topic-clues)就能看到它参考了哪句话。

**“Does Pine Trail get icy?”** The group has moved on to concert tickets. Even without a quote, “Pine Trail” can lead Aster back to the directions you asked for earlier. Open [Topic clues](docs/guides/chat.en.md#topic-clues) in the `alpha.25` source build to see the connection.

**「这个群，先听听就好。」** 一边在星图社和大家聊天，一边在观测站群里只收消息、在本机学新词。用 `alpha.25` 源码版的[来源与用量](docs/guides/chat.zh-CN.md#source-access)查看各处的收件、模型调用和投递。两个群里的 Aster 共享同一个人格。

**“Just listen in this one.”** Aster can chat with the astronomy club while learning new expressions locally in the observatory group. Both chats share one personality. In the `alpha.25` source build, [Sources & usage](docs/guides/chat.en.md#source-access) shows what came in, how often the planner ran and what reached each chat.

**换了模型，还能找到以前的图吗？** 部署者可以选择一个会话，先在本机查看哪些服务会收到多少张图、最多调用几次，再决定要不要补建。任务能暂停，图片撤回后也会从待处理列表移除。[重建历史索引](docs/guides/chat.zh-CN.md#visual-rebuild)

**Changed models and want to find old pictures?** Choose a chat and check how many pictures or captions each service would receive before approving the batch. You can pause the job. Withdrawn images leave the queue. [Rebuild the index](docs/guides/chat.en.md#visual-rebuild)

**「海报上写的是七点，怎么记成了九点？」** 在研究分支里改正识别文字，看看 Aster 下一次会读到什么。确认差异后再写入主线，原图和当时的配文都还在。[修订图文记忆](docs/guides/chat.zh-CN.md#visual-corrections)

**“The poster said seven. Why did Aster remember nine?”** Correct the text on a research branch and preview what Aster would see. Review the changes before applying them to daily chat. The original picture and caption stay intact. [Correct visual memory](docs/guides/chat.en.md#visual-corrections)

**「这是上次那张图吗？」** 在图文记忆里选一张图，恒宇先查相同文件，再用你选的图片向量模型找相似画面。两类结果分开标注，可以回到各自的原消息核对。[在图片库中查找](docs/guides/chat.zh-CN.md#visual-memory)

**“Is this the picture we saw last time?”** Select a picture to find identical files first. An optional image embedding model can also find similar pictures. Each match has its own label and links back to the original message. [Search by image](docs/guides/chat.en.md#visual-memory)

**「上次那张海报写的是几点？」** 启用图文记忆后，Aster 可以读出新图里的文字。聊过别的话题，再问起集合时间，它能在同一会话里找回海报。管理员可以对照原图、配文和识别结果。[试试图文记忆](docs/guides/chat.zh-CN.md#visual-memory)

**“What time did that poster say?”** With visual memory enabled, Aster can read a new poster and find it again in the same conversation after the topic has changed. Administrators can check the original image, caption and recognized text side by side. [Try visual memory](docs/guides/chat.en.md#visual-memory)

**聊天与学习。** 表达、黑话、表情包、人物画像和记忆都有出处。部署者与授权管理员可按会话查看和检索，群成员通过聊天平台互动。QQ 和 Telegram 已通过本地协议验收，实群试点待指定。[聊天指南](docs/guides/chat.zh-CN.md) · [平台接入](docs/guides/platforms.zh-CN.md)

**Chat and learning.** Inspect the source of a phrase, a sticker, a profile or a memory. Administrators set learning and recommendation preferences independently for the whole life. Members use their existing chat clients. QQ and Telegram have passed local protocol tests. [Chat guide](docs/guides/chat.en.md) · [Platform adapters](docs/guides/platforms.en.md)

**新的生命，独立的身份。** 每个分支都有自己的 LifeId，记录父主体和分叉点。本机模拟对话只写入分支。要研究改变记忆的效果，可以在限时研究会话中修订条目，预览实际模型输入。[独立生命分支](docs/guides/chat.zh-CN.md#life-branches) · [研究模式](docs/guides/research.zh-CN.md)

**A separate identity.** Each new life has a LifeId, a parent and a recorded fork point. Local simulation keeps new conversations on that branch. For controlled edits to a memory, use a time-limited research session and inspect the resulting model input. [Life branches](docs/guides/chat.en.md#life-branches) · [Research mode](docs/guides/research.en.md)

**同名也能分清。** 两位群友都叫小星。问「我答应过什么」，Aster 按发言账号找回各自的承诺。只问「小星」时，它可以先问你指的是哪一位。[多人对话示例](docs/guides/chat.zh-CN.md#speaker-recall)

**Two people, one name.** When two members share a display name, Aster can recall each person’s own promise. Ask about the shared name and it can ask which person you mean. [Group chat example](docs/guides/chat.en.md#speaker-recall)

**让管理台适合你的习惯。** 中英文随时切换，浅色和深色各有一套自定义配色，也可跟随系统。[语言与外观](docs/guides/chat.zh-CN.md#appearance)

**识图和检索各用合适的模型。** 分别试测视觉理解、文字向量和图片向量，用固定样本比较输出与用量。为不同任务设定温度和思考力度，也能为单个模型微调。[模型分工](docs/guides/providers.zh-CN.md#task-models) · [参数设置](docs/guides/providers.zh-CN.md#parameters)

**同一个人格，走进不同的聊天。** 私聊里的一件开心事，可以改变 Aster 在群里说话时的心情。它在所有群聊和私聊里共享同一条人格状态，原始对话仍按来源和授权取用。模型、学习策略和插件只需为这个 LifeId 配置一次。

**Make the console your own.** Switch between English and Chinese, follow your system theme or create separate palettes for light and dark modes. [Language and theme](docs/guides/chat.en.md#appearance)

**Choose a model for each task.** Test vision, text embeddings and image embeddings separately. Set temperature and reasoning effort by task, then fine-tune individual models. [Assign models](docs/guides/providers.en.md#task-models) · [Tune parameters](docs/guides/providers.en.md#parameters)

**One life across conversations.** A good moment in a private chat can shape Aster’s mood in a group. One personality state spans the conversations, while access to their original messages follows source permissions. Choose models, learning settings and plugins once per LifeId.

## 插件市场 · Plugin marketplace

**「我们攒了多少颗星？」** 启用星光插件后，Aster 可以自己查这个群的计数，再用自己的话回答。换个群，星星分开数，插件只装一次。[在 `alpha.25` 源码版试用规划工具](docs/guides/plugins.zh-CN.md#planner-tools)

**“How many stars have we collected?”** With Starlight enabled, Aster can check the count for this chat and answer in its own words. Install once and each chat keeps its own stars. [Try planner tools in the `alpha.25` source build](docs/guides/plugins.en.md#planner-tools)

**「刚才说好几点集合？」** [`/catchup`](docs/guides/plugins.zh-CN.md#plugin-history) 用两句话回顾这个群的近况，区分已经约好的事和还在讨论的建议。用 [`/fieldnote`](docs/guides/plugins.zh-CN.md#model-service) 整理沿途的观察，再把每天的记录用 [`/sparkline`](docs/guides/plugins.zh-CN.md#command-images) 画成一张折线图。

**“What time did we agree to meet?”** [`/catchup`](docs/guides/plugins.en.md#plugin-history) recaps the chat in two sentences, separating plans from suggestions. Use [`/fieldnote`](docs/guides/plugins.en.md#model-service) to jot down what you see along the way and [`/sparkline`](docs/guides/plugins.en.md#command-images) to plot your daily counts.

**给 Aster 写一条新命令。** 用独立的 [Aionema-SDK `0.2.0-alpha.1`](https://github.com/Aionema/Aionema-SDK) 在本机[写一条 Python 命令](https://github.com/Aionema/Aionema-SDK/blob/main/docs/guide.zh-CN.md)，把它和运行模块打成一个文件，导入 [`alpha.25` 源码版](docs/guides/plugins.zh-CN.md#native-package)就能试用。还可以[筛选记忆与学习提案](docs/guides/plugins.zh-CN.md#catalog-filters)、润色回复、[订阅收件与回执](docs/guides/plugins.zh-CN.md#subscriptions)。

在[插件市场](docs/guides/plugins.zh-CN.md)按 [MaiBot 1.3、1.4 和 SDK 版本](docs/guides/plugins.zh-CN.md#maibot-versions)查找插件，也可[固定开发分支的某次提交](docs/guides/plugins.zh-CN.md#development-branches)再试用。[兼容层](docs/guides/plugins.zh-CN.md#maibot-rpc)在本机运行，每个插件可用[独立的 Python 依赖](docs/guides/plugins.zh-CN.md#dependencies)。授权一次即可用于整个人格。

**Give Aster a new command.** Use the standalone [Aionema-SDK `0.2.0-alpha.1`](https://github.com/Aionema/Aionema-SDK) to [write your first Python command](https://github.com/Aionema/Aionema-SDK/blob/main/docs/guide.en.md). Test it locally, bundle it with its runtime and [import one file into the `alpha.25` source build](docs/guides/plugins.en.md#native-package). You can also [filter memories and learning proposals](docs/guides/plugins.en.md#catalog-filters), edit replies and [observe messages and receipts](docs/guides/plugins.en.md#subscriptions).

Search the [marketplace](docs/guides/plugins.en.md) by [MaiBot 1.3, 1.4 or SDK version](docs/guides/plugins.en.md#maibot-versions), or [pin a development commit](docs/guides/plugins.en.md#development-branches) before trying a branch-only plugin. The [adapter](docs/guides/plugins.en.md#maibot-rpc) runs locally. Each plugin can use [its own Python packages](docs/guides/plugins.en.md#dependencies). Enable it once for the whole Life.

![恒宇插件市场 · Aionema marketplace](assets/screens/plugins.png)

## 让人格状态可以复验 · Inspect persistent personality

**人格如何延续，下一句话由谁决定？** [Ethos5M](https://huggingface.co/Kohaku2580/ethos-5m-open-v0.1.0) 首次启用时自动下载，在本机维护随经历变化的人格状态。每轮日常对话，外部大语言模型结合人格摘要和获准的记忆，决定怎么回应，也可以保持沉默。[启用持续人格](docs/guides/ethos.zh-CN.md#live-personality) · [查看八项读数](docs/guides/ethos.zh-CN.md#state-readout) · [选择分支的人格起点](docs/guides/chat.zh-CN.md#branch-personality) · [用同一条邀请比较两种状态](docs/guides/research.zh-CN.md#personality-study) · [离线研究](docs/guides/ethos.zh-CN.md#raw-text)

**What changes from one conversation to the next?** [Ethos5M](https://huggingface.co/Kohaku2580/ethos-5m-open-v0.1.0) downloads on first use and maintains an evolving personality state locally. Every live turn goes to the external language model, which considers the personality summary and authorized memories, plans a response and may choose silence. [Enable persistent personality](docs/guides/ethos.en.md#live-personality) · [View eight readings](docs/guides/ethos.en.md#state-readout) · [Choose a branch starting state](docs/guides/chat.en.md#branch-personality) · [Try one invitation with two states](docs/guides/research.en.md#personality-study) · [Offline research](docs/guides/ethos.en.md#raw-text)

**换台机器，接着聊。** 从生命档案恢复相同的 LifeId、记忆和旧对话。选择附带人格延续信息后，还能在同版本的另一台机器上重建 Ethos5M 状态。[单文件恢复](docs/guides/import.zh-CN.md#personality-continuation)

**Take Aster with you.** One file restores the same life, memories and conversations on another host running this alpha. Include the optional replay index to reconstruct the room’s Ethos5M state locally. [Restore a life](docs/guides/import.en.md#personality-continuation)

## 星空下的约定 · A promise under the stars

> “Who has the chart?”<br>
> “I have the blue chart.”

一个月前，Aster 在群里答应带一张红色星图，随后更正了颜色。今晚没人点它的名。在恒宇的合成群聊里，那句更正让一个普通提问与它有关。你可以跟着这条线索，从群里的原话，一直看到模拟发送器的回执。

Aster promised the group a red star chart, then corrected the color. A month later, a question arrives without a mention. In Aionema’s synthetic chat, the corrected promise brings that question to Aster’s attention. Follow the evidence from the original message to the simulated reply.

## 认识恒宇 · Meet Aionema

如果同一个数字主体经历了不同的事，下次还会做出同样的选择吗？

If the same digital mind had lived through something different, would it make the same choice?

- **重启之后，还是它。** 再次打开数据库，同一个 LifeId 带着两版承诺回来。<br>
  **A familiar life after a restart.** Reopen the database and find the same LifeId, the original promise and its correction.
- **沉默也有来由。** 一次是 Aster 主动谢绝，一次是群友已经回答，还有一次邀请从未送达。<br>
  **Silence has a history.** Aster declines one invitation. A group member answers another question first. A third message never reaches Aster.
- **私下的约定留在私聊。** 同一张星图出现在两段对话里。群聊回答引用群里的证据。<br>
  **Private promises stay private.** Two conversations mention the same chart. Only the group’s own evidence reaches the group reply.

## 它还会唱吗？ · Would Aster still sing?

从同一个检查点分出五条支线，各自听到同一句邀请。你能分别拿走被取笑的经历、由此形成的态度，或一段等长的无关记忆，再让模型重新选择。每次接受、拒绝、沉默和替代提议都有自己分支里的记录。

Give five branches of one checkpoint the same invitation. Hide the experience of being laughed at, the attitude it formed, or an unrelated memory of equal length. Follow each fresh choice to the evidence the model could actually see.

## 还来得及开口吗？ · Is there still time to reply?

群友追问星图时，两句话可以合成一次机会。如果有人先作答，或提问已被撤回，排队中的回复就会失效。直接邀请也允许 Aster 选择沉默。用同一段合成群聊，可以比较只看点名、逐批判断和按承诺提名。

A follow-up about the chart belongs to the same conversation. Aster can consider both messages together, stay quiet when invited, and drop a queued reply when someone else answers. Compare three attention policies on the same stream and token budget.

## 睡眠中的记忆 · Memory during sleep

反思作业可以整理有来源的原话，也可以提出假设、想象或自传叙述。主线只会按当前来源取回核验过的摘录。撤回证据后，相关作业和派生索引会失效。

Aster can revisit a promise while asleep. An extract can be recalled with its source. A counterfactual or imagined scene stays in its own record. Background work can be cancelled while it is running.

## 一句听来的话能走多远？ · Where can a claim travel?

在私聊告诉 Aster「潮灯是指值夜结束的信号」，再到群里问潮灯的含义。Aster 会判断是否转述，能注明这只是听来的说法。管理员可在「知识与关系」查看出处、决定理由，以及一项预测后来有没有应验。

Tell Aster what a tide lantern means in a private conversation. Ask about it in a group. Aster can carry the meaning across, qualify what it heard or keep it to itself. Open the knowledge view to follow the decision back to the original observation.

## 两个观察者 · Two observers

南站教会北站一个夜班用语。北站能在下次提问时找回这句话，也能说明它从哪里听来。两位观察者有独立账本。科研工具可以重放一个月的合成会话，比较哪些回答找回了证据、用了多少计算预算。

One observer learns a watchword from another. Both keep their own history. Replay the same month with two retrieval policies and trace each delivered answer to the evidence available to its speaker.

## 从这里开始 · Start here

| 想做什么 · What brings you here? | 简体中文 | English |
| --- | --- | --- |
| 一键安装或使用 Docker · Install on Windows, macOS or Linux | [部署指南](docs/guides/deploy.zh-CN.md) | [Deployment guide](docs/guides/deploy.en.md) |
| 交给部署助手 · Ask an assistant to install Aionema | [部署 Prompt](docs/guides/deploy-prompt.zh-CN.md) | [Deployment prompt](docs/guides/deploy-prompt.en.md) |
| 用一份文件找回同一主体 · Restore the same life from one file | [生命档案](docs/guides/import.zh-CN.md#life-archive) | [Life archives](docs/guides/import.en.md#life-archive) |
| 换机后延续人格 · Resume personality on a new host | [可选人格延续](docs/guides/import.zh-CN.md#personality-continuation) | [Continue Ethos5M](docs/guides/import.en.md#personality-continuation) |
| 预览并带入 MaiBot 旧资料 · Review legacy profiles, phrases and memories | [旧档导入](docs/guides/import.zh-CN.md) | [Archive import](docs/guides/import.en.md) |
| 比较样本并切换主体模型 · Compare samples and switch the model for a life | [模型切换](docs/guides/providers.zh-CN.md#switch-model) | [Switching guide](docs/guides/providers.en.md#switch-model) |
| 体验聊天回放，保存并唤醒 Aster · Watch the conversation and reopen a saved life | [聊天机器人用户指南](docs/guides/chat.zh-CN.md) | [Chat companion guide](docs/guides/chat.en.md) |
| 比较两种提名策略，复核证据和成本 · Compare attention policies and audit their evidence and cost | [科研使用指南](docs/guides/research.zh-CN.md) | [Research guide](docs/guides/research.en.md) |
| 换用自己的模型 · Replay with your model service | [模型服务接入](docs/guides/providers.zh-CN.md) | [Model providers](docs/guides/providers.en.md) |

星图群聊现可交给 OpenAI、DeepSeek、通义千问 Qwen、Google Gemini 或自托管兼容接口。每次选择都能查到所用模型和服务报告的 token 用量。

Bring your own OpenAI, DeepSeek, Qwen, Gemini or OpenAI-compatible endpoint to the same conversation. Each decision carries the model identity and the usage returned by the service.

**研究预览 · Research preview.** 默认回放使用合成事件、固定模型选择和模拟发送器。The default replay runs locally with synthetic events, fixed model choices and a simulated sender.

[文档 · Docs](docs/README.md) · [源码 · Source](crates) · [反馈 · Issues](https://github.com/Aionema/Aionema/issues)

Aionema 恒宇 · [GNU Affero General Public License v3.0 only](LICENSE)
