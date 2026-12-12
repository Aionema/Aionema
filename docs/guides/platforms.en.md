# QQ and Telegram adapters

[简体中文](platforms.zh-CN.md) · [Deployment](deploy.en.md) · [Generic bridge](adapter.en.md)

**Live chat requires a bound language model.** Without a binding, QQ, Telegram and the bridge receive messages and learn locally. Once bound, eligible group messages reach the provider even without a mention and can incur charges. The model may choose silence. Failed calls do not produce canned replies. [Personality and planning](ethos.en.md#live-personality)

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

## Verify without accounts

```sh
cargo test --locked -p aionema-gateway --test console platforms::
```

The tests use loopback addresses and synthetic credentials. They exercise invalid authentication, unregistered rooms, private/group/topic isolation, restart, media, recalls and actual mock action responses. The durable ledger suppresses a duplicate send when a webhook is retried. A missing platform receipt remains uncertain. The host does not automatically retry an uncertain external delivery.
