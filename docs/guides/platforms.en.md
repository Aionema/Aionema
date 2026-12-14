# QQ and Telegram adapters

[简体中文](platforms.zh-CN.md) · [Deployment](deploy.en.md) · [Generic bridge](adapter.en.md)

**One LifeId shares a single configuration and evolving personality state across QQ and Telegram.** The first model binding covers all current and future conversations for that life. Switching or rolling back the model, changing learning or recommendation settings, granting plugin permissions, and enabling or disabling Ethos5M affect every conversation. [Model comparisons](providers.en.md#switch-model) use evidence only from the selected conversation.

Register each platform account, group or private conversation and topic separately. New conversations immediately use the life’s settings. Source permissions still govern original messages, attachments and plugin data. The external language model plans each authorized ordinary turn, decides whether to participate and writes any reply. Group messages can incur charges even without a mention. A failed call produces no canned reply. Without a binding, the host defaults to receiving ordinary messages and learning locally according to the settings. It handles source-code requests, knowledge controls and [explicit plugin commands](plugins.en.md) directly. [Personality and planning](ethos.en.md#live-personality)

The native host accepts OneBot v11 HTTP POST events and Telegram Bot API webhooks (10.5 reference). Operators see the learning catalog in the console. Members stay in their messaging clients. The contracts below were verified against local platform simulators, including process restart. A real-group pilot is a separate deployment step.

## QQ with a OneBot v11 adapter

Configure the Aionema process and restart it. The OneBot service supplies the QQ session.

| Variable | Value |
| --- | --- |
| `AIONEMA_ONEBOT_API_BASE` | HTTP action base of your OneBot service, including its prefix if any |
| `AIONEMA_ONEBOT_SELF_ID` | Numeric QQ account that receives the messages |
| `AIONEMA_ONEBOT_SECRET` | Shared secret for the adapter's HMAC-SHA1 callback signature |
| `AIONEMA_ONEBOT_ACCESS_TOKEN` | Bearer credential for outgoing HTTP actions, when required |
| `AIONEMA_ONEBOT_MEDIA_ORIGINS` | Optional comma-separated allowed image origins. Downloads omit action credentials and redirects. |
| `AIONEMA_ONEBOT_MEDIA_DIR` | Optional shared image directory for files returned by `get_image`. In containers mount it read-only and use the container path. |

In **新建会话**, choose **QQ · OneBot v11**, the QQ account, the exact group or contact ID, and the audience. Configure your adapter to post signed events to the host's `/platforms/onebot` route. The host checks the signature over the original request body and the receiving account before processing. It handles array and CQ-string text, mentions, replies, images, group/private messages and recalls.

Image bytes can arrive inline, from an allowed origin, or from the configured shared directory. Missing image bytes are marked unavailable. An outgoing message is confirmed only when `send_group_msg` or `send_private_msg` returns the platform message ID. [OneBot v11 HTTP callbacks](https://github.com/botuniverse/onebot-11/blob/d4456ee706f9ada9c2dfde56a2bcfc69752600e4/communication/http-post.md) · [Actions](https://github.com/botuniverse/onebot-11/blob/d4456ee706f9ada9c2dfde56a2bcfc69752600e4/api/public.md)

## Telegram Bot API

| Variable | Value |
| --- | --- |
| `AIONEMA_TELEGRAM_BOT_TOKEN` | Token issued for this bot. Its numeric prefix is the platform account ID. |
| `AIONEMA_TELEGRAM_WEBHOOK_SECRET` | The secret token also supplied to Telegram's `setWebhook` |
| `AIONEMA_TELEGRAM_USERNAME` | Bot username for recognizing textual @mentions |
| `AIONEMA_TELEGRAM_API_BASE` | Optional self-hosted or local-test Bot API base. The default is Telegram's official HTTPS origin. |

Choose **Telegram Bot API** in the new-conversation form. Register the numeric account and chat ID. For a forum topic also register its exact topic ID. Webhooks use `/platforms/telegram` and the `X-Telegram-Bot-Api-Secret-Token` header. Only this callback needs to be reachable by Telegram. The operator console can stay on loopback. Provision the webhook and its public HTTPS address when activating an authorized bot.

The host accepts delivered private, group and supergroup messages, including UTF-16 mention offsets, replies, photos and static stickers. It downloads bounded media through `getFile` on the configured service. Known sticker file IDs can be reused in their own scope. Animated and video sticker files are outside this image contract. Telegram privacy settings determine which events arrive. [Telegram webhooks](https://core.telegram.org/bots/api#setwebhook) · [File access](https://core.telegram.org/bots/api#getfile)

<a id="source-access"></a>

## Receive first, then allow replies

Choose **Receive only** in **New chat** to check account, chat and topic routing while inspecting local learning. When ready, open [Sources & usage](chat.en.md#source-access), select that source and save **Send & receive**. An adapter marked as configured has local settings for that account. Use callbacks and receipts to confirm actual delivery.

**Disabled** blocks new callbacks before fetching attachments. The host skips stale requests if permissions change while a callback is queued or a file is being fetched. Signed OneBot recalls still work. Telegram forum topics have separate access grants and share the group pacing quota.

<a id="participation"></a>

## Group pacing and platform receipts

In the `0.1.0-alpha.25` development console, sign in as an authorized administrator and select the registered chat or topic. Open **Chat pacing** or **Reply log**. The Life-wide policy applies to all of its chats. **Pause auto-replies** affects the selected source. Check that the platform delivered the incoming message to Aionema and that sending is authorized for the selected chat. [Set quiet hours, group limits and direct-chat intervals](chat.en.md#participation)

Recognized platform mentions and replies directed at the bot count as addressed messages for pacing. Ordinary unaddressed messages can reach the authorized external planner, including those whose replies the host later holds. The interval and UTC daily quota for unprompted group replies are shared by all topics in that group under the same account. The reply log shows the selected chat or topic.

**Delivery rejected** means the platform explicitly refused the send. **Delivery uncertain** means the host handed off the reply and lacks confirmation. The platform may already have sent it, and the attempt can count toward the group’s unprompted reply quota. A webhook retry preserves the original send attempt. A generic bridge can confirm that original action through `/gateway/receipts` even after pausing the chat. [Generic bridge contract](adapter.en.md)

A signed OneBot recall withdraws the source message and its derived evidence and removes the associated reply-log entry. Model requests already sent and any charges follow the provider’s terms. The receipt for a previously sent reply establishes its own delivery status.

<a id="initiative"></a>

## Follow-ups and openings on a platform

Check the destination account and chat under [Proactive messages](chat.en.md#initiative). The host checks connected QQ OneBot and Telegram chats without waiting for a second webhook. A follow-up quotes the original message or the latest update to a [rescheduled commitment](chat.en.md#commitments). An opening sends plain text and stays in the same Telegram forum topic. A missing adapter or a different configured account prevents delivery. Proactive group messages count against the unaddressed reply allowance. An uncertain handoff is never resent automatically.

<a id="message-bursts"></a>

## Consecutive messages on a platform

With the [follow-up wait](chat.en.md#message-bursts) enabled, QQ and Telegram callbacks can arrive while a draft is waiting. The host uses its own observation and planning times. Platform timestamps stay in the record. An adapter that sends requests strictly one at a time will usually submit the next message after the first reply has gone out. Allow time for planning, waiting and delivery in the callback timeout. Keep the original message ID on retries. [Bridge responses](adapter.en.md#message-bursts)

<a id="topic-clues"></a>

## When several conversations overlap

In the `alpha.25` source build, Aster can look for context within the same QQ group, Telegram group or forum topic when nobody tapped Reply. Picking up on Aster’s own words does not count as addressing Aster. If the group requires a direct invitation, mention Aster or reply to a delivered Aster message.

Administrators can use [Topic clues](chat.en.md#topic-clues) to locate a message and distinguish accounts with the same display name. Use the app’s reply action to specify the exact message.

<a id="reply-threads"></a>

## Quote a message in QQ or Telegram

Explicit reply-thread context is available in the `0.1.0-alpha.25` development source. The current public download is `0.1.0-alpha.24`.

Use the reply action in the messaging client to select a message. The host reads the platform message ID from a OneBot `reply` segment or Telegram’s `reply_to_message`. Within the same registered account, chat and topic, it resolves member quotes against received messages and Life replies against confirmed platform receipts. A reply to the Life can count as addressing it. Open **Related conversation** in the console to inspect resolved quotes.

If the quoted message never reached the host, was recalled, or is no longer accessible, the new platform message can still be received. The planner can read the new message and receives an unavailable status for the quote. Redelivery preserves the original message and send outcome. A signed OneBot recall withdraws the target and its derived evidence, so existing quotes can no longer expose the withdrawn text. [Console reply controls](chat.en.md#reply-threads) · [Generic bridge quote field](adapter.en.md#reply-threads)

## Verify without accounts

```sh
cargo test --locked -p aionema-gateway --test console platforms::
```

The tests use loopback addresses and synthetic credentials. They exercise invalid authentication, unregistered rooms, private/group/topic isolation, restart, media, recalls and actual mock action responses. The durable ledger suppresses a duplicate send when a webhook is retried. A missing platform receipt remains uncertain. The host does not automatically retry an uncertain external delivery.
