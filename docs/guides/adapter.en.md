# Connect a trusted chat adapter

[简体中文](adapter.zh-CN.md) · [Operator guide](chat.en.md)

**Live chat requires a bound language model.** Without a binding, QQ, Telegram and the bridge receive messages and learn locally. Once bound, eligible group messages reach the provider even without a mention and can incur charges. The model may choose silence. Failed calls do not produce canned replies. [Personality and planning](ethos.en.md#live-personality)

Group members keep chatting on their messaging platform. A deployer-controlled adapter authenticates platform events and forwards them to Aionema. The adapter has a different credential from the operator console.

1. Set a random `AIONEMA_GATEWAY_TOKEN` of at least 24 characters in the host and adapter environments. Restart the host after changing it. The bridge is disabled when the variable is absent.
2. As an administrator, choose **新建会话 → 群聊适配器**. Enter the platform account, conversation ID and audience. This grants access to the chosen scope. Get its native room ID from the authenticated `GET /api/state` response.
3. For each delivered message, the adapter posts JSON to `/gateway/messages` with `Authorization: Bearer <adapter-token>`. Use a stable platform message ID and speaker ID. Optional `attachment` contains base64 image bytes, and optional `platform_time` is Unix milliseconds.

```json
{"room":"ROOM_ID","id":"message-42","speaker":"user-17","display":"Mira","text":"What does moonstep mean?","addressed":true}
```

When `action` is present, deliver its text and optional attachment to that conversation. The response is initially `uncertain`. After the platform confirms delivery, post the room, original message ID and actual platform receipt to `/gateway/receipts` with the same adapter authentication.

```json
{"room":"ROOM_ID","id":"message-42","receipt":"platform-message-101"}
```

Repeated ingress does not issue the same outbound action twice. Reconcile a lost acknowledgment using the platform's receipt. Member messages can contribute scoped observations. The adapter credential has no access to the learning catalog, model configuration or research controls. Use TLS when connecting across hosts.

[Native QQ and Telegram adapters](platforms.en.md)
