# QQ 与 Telegram 聊天接入

[English](platforms.en.md) · [部署指南](deploy.zh-CN.md) · [通用适配器](adapter.zh-CN.md)

**QQ 和 Telegram 上的同一 LifeId 共用一套配置和一条持续人格状态。** 首次绑定外部模型会覆盖该主体所有现有和未来会话。模型切换与回退、学习与推荐设置、插件授权和 Ethos5M 启停也对整个主体生效。[比较模型](providers.zh-CN.md#switch-model)时只取指定会话的证据。

请逐个登记平台账号、群聊或私聊及话题。新登记的会话立即使用主体设置，原文、附件和插件业务数据仍受各自的来源权限约束。外部大语言模型为每个获准的日常普通回合规划、决定是否参与并生成回答。未点名的群消息也可能产生费用。调用失败时不使用本地话术代答。未绑定时默认只接收普通消息并按设置在本机学习。源码查询、知识治理和[显式插件命令](plugins.zh-CN.md)由宿主处理。[人格与规划分工](ethos.zh-CN.md#live-personality)

原生宿主可接收 OneBot v11 HTTP POST 事件和 Telegram Bot API 10.5 webhook。管理员在管理台查看学习资料，群成员继续使用原聊天客户端。下列接口已用本地平台模拟器验收，包括进程重启。真实群组的投递试点单独安排。

## QQ 与 OneBot v11

在恒宇进程设置下列参数并重启。QQ 登录会话由你管理的 OneBot 服务提供。

| 环境变量 | 值 |
| --- | --- |
| `AIONEMA_ONEBOT_API_BASE` | OneBot HTTP 动作服务根地址，如有路径前缀则保留 |
| `AIONEMA_ONEBOT_SELF_ID` | 接收入站消息的 QQ 数字账号 |
| `AIONEMA_ONEBOT_SECRET` | 与适配器一致的 HMAC-SHA1 回调签名密钥 |
| `AIONEMA_ONEBOT_ACCESS_TOKEN` | 动作服务要求认证时使用的 Bearer 令牌 |
| `AIONEMA_ONEBOT_MEDIA_ORIGINS` | 可选的图片来源白名单，多个 origin 用逗号分隔。图片下载不携带动作凭据，不跟随跳转。 |
| `AIONEMA_ONEBOT_MEDIA_DIR` | 可选的共享图片目录，用于核验 `get_image` 返回的文件。容器中只读挂载，填写容器内路径。 |

在「新建会话」选择「QQ · OneBot v11」，填写 QQ 账号、确切群号或联系人 ID，并选择群聊或私聊。将 OneBot 配置为向恒宇 `/platforms/onebot` 提交带签名事件。宿主按原始请求体核验签名和接收账号。支持数组消息和 CQ 字符串中的文字、提及、回复、图片，以及群聊、私聊和撤回。

图片可以来自内联数据、允许的来源或共享目录。无法取得图片字节时会标记未获取。只有 `send_group_msg` 或 `send_private_msg` 返回平台消息 ID，才确认送达。[OneBot v11 HTTP 回调](https://github.com/botuniverse/onebot-11/blob/d4456ee706f9ada9c2dfde56a2bcfc69752600e4/communication/http-post.md) · [动作接口](https://github.com/botuniverse/onebot-11/blob/d4456ee706f9ada9c2dfde56a2bcfc69752600e4/api/public.md)

## Telegram Bot API

| 环境变量 | 值 |
| --- | --- |
| `AIONEMA_TELEGRAM_BOT_TOKEN` | 该测试机器人的 token，冒号前的数字为平台注册账号 ID |
| `AIONEMA_TELEGRAM_WEBHOOK_SECRET` | 与 Telegram `setWebhook` 中填写的 secret_token 相同 |
| `AIONEMA_TELEGRAM_USERNAME` | 用于识别群内文本 @提及的机器人用户名 |
| `AIONEMA_TELEGRAM_API_BASE` | 可选的自托管或本地测试 Bot API 根地址，默认使用 Telegram 官方 HTTPS 地址 |

「新建会话」选择「Telegram Bot API」，登记机器人账号和确切聊天 ID。论坛话题另填数字话题 ID。回调路径为 `/platforms/telegram`，校验 `X-Telegram-Bot-Api-Secret-Token` 请求头。只需让 Telegram 能够访问该回调，管理台可继续使用本机地址。启用被授权的测试机器人时再注册 webhook 和公共 HTTPS 回调地址。

宿主处理实际投递的私聊、群与超级群消息，识别 UTF-16 提及位置、引用、照片与静态贴纸。图片经配置的服务调用 `getFile` 并按额度下载，已知贴纸可在原作用域复用平台 file ID。动画与视频贴纸不属于当前图片契约。Telegram 群隐私设置决定哪些消息会投递。[Telegram webhook](https://core.telegram.org/bots/api#setwebhook) · [文件接口](https://core.telegram.org/bots/api#getfile)

<a id="source-access"></a>

## 先收件，再决定是否开口

在「新建会话」中选「只收消息」，可以先核对平台账号、会话和话题，并在管理台观察本机学习结果。准备好后打开[来源与用量](chat.zh-CN.md#source-access)，选中该来源，保存「正常收发」。连接状态表示宿主已载入匹配账号的配置，实际收发以平台回调和回执为准。

「停收停发」会在获取新附件前拦下回调。排队或获取附件期间权限发生变化时，宿主会跳过旧请求。OneBot 签名撤回仍可处理。Telegram 论坛中的每个话题单独登记，共用该群的接话额度。

<a id="participation"></a>

## 平台群聊节奏与回执

在 `0.1.0-alpha.25` 开发源码的管理台，用授权管理员账号选中准确登记的会话或话题，再打开「聊天节奏」或「发言记录」。节奏设置适用于该 LifeId 的全部会话。「暂停自动回复」只对当前来源生效。确认平台已把消息递交给恒宇，并核对当前会话的发送权限。[设置免打扰、群聊额度和私聊间隔](chat.zh-CN.md#participation)

平台确认的 @提及和指向机器人的引用回复可识别为点名，按点名规则判断发言资格。普通未点名消息也可进入获准的外部规划，包括最终因节奏被拦下的回复。群的主动接话间隔和 UTC 每日额度跨同一账号下该群的各话题合计，发言记录按所选会话或话题显示。

平台明确拒收时记录「投递被拒」。请求已交给平台、回执却无法确认时，记录「投递待确认」。它可能已经发出，并可占用群内主动接话额度。遇到 webhook 重投时保留同一次投递尝试。通用桥接能通过 `/gateway/receipts` 回报原动作的确认回执，对账也适用于已经暂停的会话。[通用桥接契约](adapter.zh-CN.md)

OneBot 签名撤回通知可撤销原消息及其派生证据，原消息的发言记录也会移除。已经发给外部模型的请求和费用仍按服务规则处理。平台是否收到先前的回复，由该回复自己的回执确认。

<a id="initiative"></a>

## 平台上的主动跟进和开场

在[主动发言](chat.zh-CN.md#initiative)里核对目的账号和会话。已连接的 QQ OneBot 与 Telegram 由宿主定时检查，无需收到第二条回调。跟进引用触发它的原消息，[约定](chat.zh-CN.md#commitments)改期后会引用改期消息。开场直接发送普通文字。Telegram 论坛中的开场仍发在原话题。绑定账号不匹配或平台适配器未启用时暂停执行。群聊中的主动发言计入未点名发言额度。尚未确认的投递不会自动重发。

<a id="message-bursts"></a>

## 平台如何处理连续消息

启用[连续消息等待](chat.zh-CN.md#message-bursts)后，QQ 与 Telegram 的消息回调可以在上一条等待期间进入。等待窗口以恒宇接收和规划的时间计算。平台消息时间只用于记录。若适配器会等到上一条 HTTP 请求完成才提交下一条，恒宇收到后一句时前一句通常已经送达。设置回调超时时间时要计入规划、等待及投递耗时。请保留原始消息编号以便安全重投。[桥接响应](adapter.zh-CN.md#message-bursts)

<a id="topic-clues"></a>

## 群里几件事同时聊

在 `alpha.25` 源码版，QQ 群或 Telegram 群里没点回复时，Aster 可以从当前群或论坛话题找上文。即使接上了 Aster 自己说过的话，也不会自动算作点名。群里只允许被点名时发言的话，请照常 @ 它或回复它已送达的消息。

管理员可从[话题线索](chat.zh-CN.md#topic-clues)定位原话。对照账号区分同名成员。要指定原话，优先使用客户端的回复功能。

<a id="reply-threads"></a>

## 在 QQ 或 Telegram 中引用消息

显式引用的话题上下文适用于源码开发版 `0.1.0-alpha.25`。当前公开下载版本为 `0.1.0-alpha.24`。

在原聊天客户端使用「回复」选中一条消息。恒宇从 OneBot 的 `reply` 段或 Telegram 的 `reply_to_message` 读取平台消息 ID。在同一已登记的账号、会话和话题内，宿主用收件记录找到成员原话，用已确认的平台回执找到主体回复。引用主体回复可按点名处理。在管理台点「相关话题」可查看已解析的引用。

目标未递交给恒宇、已撤回或已失去访问权限时，当前平台消息仍可收件。外部规划可读取本次新消息，引用状态为不可用。平台重投沿用原收件和投递结果。OneBot 的签名撤回会撤销目标及其派生证据，已有引用随该来源失效。[管理台引用操作](chat.zh-CN.md#reply-threads) · [通用桥接的引用字段](adapter.zh-CN.md#reply-threads)

## 无需账号的协议验收

```sh
cargo test --locked -p aionema-gateway --test console platforms::
```

测试仅连接回环地址，使用合成凭据。覆盖签名或令牌错误、未登记会话、群／私聊／话题隔离、重启、媒体、撤回及模拟平台返回的真实 HTTP 回执。同一入站消息重投不会重复发送。缺失回执保留为未知，宿主不会自动重发这类外部行动。
