# 接入受信任的群聊适配器

[English](adapter.en.md) · [管理台使用指南](chat.zh-CN.md)

**日常对话需要绑定外部模型。** QQ、Telegram 和聊天桥接在未绑定时仅收件和本地学习。绑定后，即使没有点名，获准的普通群消息也会交给该模型判断是否回复，可能产生费用。调用失败不使用本地话术代答。[人格与规划分工](ethos.zh-CN.md#live-personality)

群成员继续在聊天平台中交流。部署者控制的适配器负责核验平台事件，再将实际投递的消息交给恒宇。适配器与管理台分别使用各自的凭据。

1. 在宿主和适配器环境中设置随机的 `AIONEMA_GATEWAY_TOKEN`（至少 24 个字符）。修改后重启宿主。未设置时，群聊适配器入口关闭。
2. 管理员在「新建会话 → 群聊适配器」中填写平台账号、会话 ID 和群聊或私聊范围。该操作授权这一个作用域。通过已认证的 `GET /api/state` 响应取得本机会话 ID。
3. 对每条已投递消息，适配器向 `/gateway/messages` 提交 JSON，使用 `Authorization: Bearer <adapter-token>`。消息编号与说话者 ID 使用平台稳定标识。可选的 `attachment` 为图片的 base64 数据，`platform_time` 为 Unix 毫秒时间。

```json
{"room":"ROOM_ID","id":"message-42","speaker":"user-17","display":"Mira","text":"追星是什么意思？","addressed":true}
```

当响应带有 `action` 时，将其中的文本及可选附件发送到原会话，此时状态为 `uncertain`。收到实际平台回执后，使用相同的适配器认证，将会话、原消息编号和平台回执提交至 `/gateway/receipts`。

```json
{"room":"ROOM_ID","id":"message-42","receipt":"platform-message-101"}
```

重复投递同一入站消息只会交接一次出站行动。遇到未知回执，应通过平台确认后对账。群成员的发言可形成带作用域的学习记录。群聊适配器凭据只能用于聊天与回执，管理台的资料目录、模型设置和研究控制另行授权。跨机器连接使用 TLS。

[原生 QQ 与 Telegram 接入](platforms.zh-CN.md)
