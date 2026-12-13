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

## 无需账号的协议验收

```sh
cargo test --locked -p aionema-gateway --test console platforms::
```

测试仅连接回环地址，使用合成凭据。覆盖签名或令牌错误、未登记会话、群／私聊／话题隔离、重启、媒体、撤回及模拟平台返回的真实 HTTP 回执。同一入站消息重投不会重复发送。缺失回执保留为未知，宿主不会自动重发这类外部行动。
