# 接入受信任的群聊适配器

[English](adapter.en.md) · [管理台使用指南](chat.zh-CN.md)

**每个 LifeId 共用一套配置和一条持续人格状态。** 首次绑定外部模型后，所有现有和未来的会话都使用它。模型切换与回退、学习与推荐设置、插件授权和 Ethos5M 启停都对整个主体生效。[比较模型](providers.zh-CN.md#switch-model)时只取指定会话的证据。

外部大语言模型负责每个获准的日常普通回合，决定是否参与并生成回答。即使 `addressed` 为 `false`，群消息也可能产生费用。调用失败时不使用本地话术代答。未绑定时桥接默认只接收普通消息并按设置在本机学习。源码查询、知识治理和[显式插件命令](plugins.zh-CN.md)由宿主处理。[人格与规划分工](ethos.zh-CN.md#live-personality)

群成员继续在聊天平台中交流。部署者控制的适配器负责核验平台事件，再将实际投递的消息交给恒宇。适配器与管理台分别使用各自的凭据。

1. 在宿主和适配器环境中设置随机的 `AIONEMA_GATEWAY_TOKEN`（至少 24 个字符）。修改后重启宿主。未设置时，群聊适配器入口关闭。
2. 管理员在「新建会话 → 群聊适配器」中填写平台账号、会话 ID 和群聊或私聊范围。登记仅授权这个来源的收发，已有的主体设置会立即适用。通过已认证的 `GET /api/state` 响应取得本机会话 ID。
3. 对每条已投递消息，适配器向 `/gateway/messages` 提交 JSON，使用 `Authorization: Bearer <adapter-token>`。消息编号与说话者 ID 使用平台稳定标识。可选的 `attachment` 为图片的 base64 数据，`platform_time` 为 Unix 毫秒时间。

```json
{"room":"ROOM_ID","id":"message-42","speaker":"user-17","display":"Mira","text":"追星是什么意思？","addressed":true}
```

当响应带有 `action` 时，将其中的文本及可选附件发送到原会话，此时状态为 `uncertain`。收到实际平台回执后，使用相同的适配器认证，将会话、原消息编号和平台回执提交至 `/gateway/receipts`。

```json
{"room":"ROOM_ID","id":"message-42","receipt":"platform-message-101"}
```

重复投递同一入站消息只会交接一次出站行动。遇到未知回执，应通过平台确认后对账。原文、附件、学习证据和插件业务数据仍按账号、群聊或私聊及具体来源核对权限。群聊适配器凭据只能用于聊天与回执，管理台的资料目录、模型设置和研究控制另行授权。跨机器连接使用 TLS。

[原生 QQ 与 Telegram 接入](platforms.zh-CN.md)

<a id="source-access"></a>

## 理解来源权限与回调结果

`alpha.25` 源码版通过[来源与用量](chat.zh-CN.md#source-access)管理权限。只收消息时，成功收件仍有 `event`，`action` 为空。停收时，`POST /gateway/messages` 返回 HTTP 200 和 `{"accepted":false,"reason":"source_disabled"}`。排队期间权限更新也可能返回 `source_changed`。这些结果表示该请求已跳过，不要重试或另行补投。已经交接的行动仍按原编号提交回执。

管理员可用现有管理台会话读取 `GET /api/sources`。向 `POST /api/sources/{room}` 提交当前 `life`、目标来源自己的 `version` 和 `mode`（`active`、`receive_only` 或 `disabled`）。沿用管理台的 `X-Aionema-Request: console` 请求头。若返回 409，重新读取后核对冲突。桥接令牌不能读取或更改这些授权。

<a id="topic-clues"></a>

## 没有明确引用的群消息

在 `alpha.25` 源码版，平台没有提供引用时省略 `reply_to`。保留原始账号、会话、群内话题和实际点名状态。不要用同名成员、相同词语或最近的消息补填引用。宿主在原有规划请求中提供[话题线索](chat.zh-CN.md#topic-clues)，不会据此更改桥接投递目标或点名状态。

<a id="reply-threads"></a>

## 通过桥接提交显式引用

`reply_to` 适用于源码开发版 `0.1.0-alpha.25`。当前公开下载版本为 `0.1.0-alpha.24`。

在 `POST /gateway/messages` 中可选传入 `reply_to`。引用成员原话时，用该原话的 `/gateway/messages` 响应给出的完整 `event`，并设置 `from_subject: false`。引用主体回复时，使用产生该回复的入站消息的同一个完整 `event`，待原会话的平台投递经 `/gateway/receipts` 确认后设置 `from_subject: true`。适配器需要保留平台消息 ID 与恒宇事件及发言方的对应关系。

```json
{
  "room": "ROOM_ID",
  "id": "message-43",
  "speaker": "user-18",
  "display": "Mira",
  "text": "今晚几点出发？",
  "addressed": false,
  "reply_to": {"event": "chat/ROOM_ID/message-42", "from_subject": false}
}
```

引用只可指向同一已登记来源的可用消息。跨会话、未知、待确认或已撤回等不可用目标会返回 HTTP 4xx。没有可核验的引用目标时，可仅提交当前消息。原请求重投时保留同一个 `id` 和引用，宿主沿用原记录。复用已接收消息的 `id` 并指向另一个可用目标时，返回 HTTP 409。需要修改引用并发送新消息时，用新的平台消息编号。

获准的外部规划使用当前消息和可用引用。同一来源内沿引用关系查找上文。引用主体已确认的回复可以触发点名规则，投递仍需通过现行授权和聊天节奏检查。[管理台查看话题](chat.zh-CN.md#reply-threads) · [原生平台引用与撤回](platforms.zh-CN.md#reply-threads)

<a id="initiative"></a>

## 轮询主动发言

`alpha.25` 源码版的自建桥接可在[管理员授权](chat.zh-CN.md#initiative)后，用已有适配器的 Bearer 凭据向 `POST /gateway/initiative` 提交 `{"room":"ROOM_ID"}`。每次只检查这一个桥接来源，选择短于机会有效期的轮询间隔。没有机会时 `event`、`action` 和 `status` 均为空；选择沉默也不会返回行动。

只有 `action` 非空时才投递一次。`reason` 为 `follow_up` 或 `commitment` 时按 `anchor` 找原平台消息并回复，`opening` 时在原会话和话题中直接发文字。[约定](chat.zh-CN.md#commitments)改期后，`anchor` 指向改期消息。同一句话中的多项约定可能共用 `anchor`，请按 `event` 去重。保存响应中的完整 `event`。平台确认后，向 `POST /gateway/receipts` 提交以下结构，用 `initiative` 代替普通入站的 `id`。

```json
{"room":"ROOM_ID","initiative":"initiative/00000000-0000-4000-8000-000000000001","receipt":"platform-message-102"}
```

同一机会只领取一次。若平台回执不确定，先对账。后续引用已确认的主动消息时，使用该 `event` 和 `from_subject: true`。

<a id="message-bursts"></a>

## 连续消息与在途重投

`alpha.25` 源码版启用[连续消息等待](chat.zh-CN.md#message-bursts)后，按平台收件顺序提交各条消息，每条使用独立的 `id`。允许多个请求同时在途，不必等前一条 HTTP 响应。保留每条消息的说话人账号、点名状态和引用方向。

- 等待中的同一请求重投会返回 `waiting: true`，`action` 与 `status` 均为空。继续等待原请求的结果。重投不会取得另一份回复或延长窗口。
- 已被后一句接替的草稿返回 `status: "suppressed"`，`action` 为空。只有实际收到 `action` 的请求才向平台投递一次。按该请求的原始 `id` 确认回执。回执待确认时按原流程对账。
