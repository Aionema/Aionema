# Connect a trusted chat adapter

[简体中文](adapter.zh-CN.md) · [Operator guide](chat.en.md)

**Each LifeId has one configuration and one evolving personality state.** The first binding applies to all current and future conversations. Model switches and rollbacks, learning and recommendation settings, plugin permissions, and the Ethos5M switch apply to the whole life. [Model comparisons](providers.en.md#switch-model) use evidence only from the selected conversation.

The external language model plans each authorized ordinary turn, decides whether to participate and writes any reply. Group messages can incur charges even when `addressed` is `false`. A failed call produces no canned reply. Without a binding, the bridge defaults to receiving ordinary messages and learning locally according to the settings. The host handles source-code requests, knowledge controls and [explicit plugin commands](plugins.en.md). [Personality and planning](ethos.en.md#live-personality)

Group members keep chatting on their messaging platform. A deployer-controlled adapter authenticates platform events and forwards them to Aionema. The adapter has a different credential from the operator console.

1. Set a random `AIONEMA_GATEWAY_TOKEN` of at least 24 characters in the host and adapter environments. Restart the host after changing it. The bridge is disabled when the variable is absent.
2. As an administrator, choose **新建会话 → 群聊适配器**. Enter the platform account, conversation ID and audience. Registration authorizes messaging only for that source. The life’s existing settings apply immediately. Get its native room ID from the authenticated `GET /api/state` response.
3. For each delivered message, the adapter posts JSON to `/gateway/messages` with `Authorization: Bearer <adapter-token>`. Use a stable platform message ID and speaker ID. Optional `attachment` contains base64 image bytes, and optional `platform_time` is Unix milliseconds.

```json
{"room":"ROOM_ID","id":"message-42","speaker":"user-17","display":"Mira","text":"What does moonstep mean?","addressed":true}
```

When `action` is present, deliver its text and optional attachment to that conversation. The response is initially `uncertain`. After the platform confirms delivery, post the room, original message ID and actual platform receipt to `/gateway/receipts` with the same adapter authentication.

```json
{"room":"ROOM_ID","id":"message-42","receipt":"platform-message-101"}
```

Repeated ingress does not issue the same outbound action twice. Reconcile a lost acknowledgment using the platform's receipt. Access to original messages, attachments, learning evidence and plugin data still depends on the account, group or private conversation, and source. The adapter credential has no access to the learning catalog, model configuration or research controls. Use TLS when connecting across hosts.

[Native QQ and Telegram adapters](platforms.en.md)

<a id="source-access"></a>

## Source access and callback results

In the `alpha.25` source build, administrators manage access under [Sources & usage](chat.en.md#source-access). Receive-only inputs return an `event` and no `action`. For a disabled source, `POST /gateway/messages` returns HTTP 200 with `{"accepted":false,"reason":"source_disabled"}`. A permission change during queuing may return `source_changed`. Treat both as skipped inputs. Do not retry or replay them. Confirm earlier handoffs using their original IDs.

Administrators can read `GET /api/sources` with their console session. Send the current `life`, the target source’s own `version` and `mode` (`active`, `receive_only` or `disabled`) to `POST /api/sources/{room}` with the console’s `X-Aionema-Request: console` header. On HTTP 409, refresh and review the conflict. A bridge token cannot read or change source permissions.

<a id="topic-clues"></a>

## Group messages without a reply target

In the `alpha.25` source build, omit `reply_to` when the platform supplies no quote. Preserve the sender account, chat, forum topic and actual mention status. Omit the field even if a recent message shares a name or phrase. The host supplies [topic clues](chat.en.md#topic-clues) during the existing planning call. They leave the delivery target and mention status unchanged.

<a id="reply-threads"></a>

## Send an explicit reply through the bridge

The `reply_to` field is available in the `0.1.0-alpha.25` development source. The current public download is `0.1.0-alpha.24`.

Include optional `reply_to` in `POST /gateway/messages`. To quote a member’s message, use the full `event` returned by `/gateway/messages` for that message and set `from_subject: false`. To quote the Life’s reply, use the same full `event` for the inbound message that produced it. Set `from_subject: true` after confirming the reply’s platform delivery through `/gateway/receipts` for the original chat. Maintain the mapping from platform message IDs to Aionema events and their speaker side.

```json
{
  "room": "ROOM_ID",
  "id": "message-43",
  "speaker": "user-18",
  "display": "Mira",
  "text": "What time are we leaving?",
  "addressed": false,
  "reply_to": {"event": "chat/ROOM_ID/message-42", "from_subject": false}
}
```

The target must be an available message in the same registered source. An unavailable target, including a foreign, unknown, unconfirmed or withdrawn message, returns HTTP 4xx. If there is no verified target, the adapter can submit the current message on its own. Retry an unchanged request with the same `id` and quote to preserve the original record. Changing to another available quote on an accepted `id` returns HTTP 409. Use a new platform message ID for a new message or a different quote.

The authorized external planner can use the current message and its quote. The direct target and history linked to the same root stay within that source. Quoting the Life’s confirmed reply can count as addressing it. Delivery remains subject to send authorization and chat pacing. [View threads in the console](chat.en.md#reply-threads) · [Native platform replies and recalls](platforms.en.md#reply-threads)

<a id="initiative"></a>

## Poll for proactive messages

With [administrator authorization](chat.en.md#initiative) in the `alpha.25` source build, send `{"room":"ROOM_ID"}` to `POST /gateway/initiative` using the adapter’s existing Bearer credential. Poll each authorized bridge room separately, at an interval shorter than the opportunity window. With no opportunity, `event`, `action` and `status` are null. Silence also produces no action.

Deliver only a non-null `action`, once. For `reason` values `follow_up` and `commitment`, use `anchor` as the reply target. After a [reschedule](chat.en.md#commitments), the target is the update. Several commitments can share one anchor, so deduplicate by `event`. For `opening`, send plain text in the original conversation and topic. Retain the full returned `event`. After platform confirmation, post to `/gateway/receipts` using `initiative` in place of the ordinary inbound `id`.

```json
{"room":"ROOM_ID","initiative":"initiative/00000000-0000-4000-8000-000000000001","receipt":"platform-message-102"}
```

Each opportunity is claimed once. Reconcile an uncertain handoff before taking further action. To quote a confirmed proactive message, use its `event` with `from_subject: true`.

<a id="message-bursts"></a>

## Consecutive messages and concurrent retries

With the [follow-up wait](chat.en.md#message-bursts) enabled in the `alpha.25` source build, submit messages in platform order, each with a distinct `id`. You can have more than one HTTP request in flight. Preserve each speaker’s account ID, addressed status and quote direction.

- A duplicate while the original request is waiting returns `waiting: true` with null `action` and `status`. Wait for the original request to finish. A duplicate cannot collect a second reply or extend the window.
- A superseded draft returns `status: "suppressed"` and null `action`. Only the request that receives an `action` should deliver it, once. Confirm delivery with that request’s original `id`. Reconcile any uncertain handoff through the usual receipt flow.
