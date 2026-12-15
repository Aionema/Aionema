# 插件市场与 Python SDK

[English](plugins.en.md) · [文档首页](../README.md) · [部署指南](deploy.zh-CN.md) · [聊天指南](chat.zh-CN.md)

适用于 `main`、`0.1.0-alpha.25` 和原生 Python SDK `0.1.0-alpha.25`（Python 包版本 `0.1.0a25`）。可以先用内置的 **Starlight 星光** 测试计数命令，从市场直装已验证的 MaiBot 插件，或用[四个聊天钩子的示例](#试用四个聊天钩子)修改普通聊天回复。

## 安装和启用

使用**部署者令牌**登录[本机管理台](http://127.0.0.1:8787)，唤醒主体，退出研究模式，打开「插件」。页首显示当前人格的名称和 LifeId。插件由部署者管理。

**一份配置适用于这个人格的全部群聊和私聊，包括以后加入的会话。** 每个会话分别保存插件数据，发送时按来源核对权限。

安装后插件默认停用。启用时核对版本和所需权限，勾选授权。插件通过独立的 Python 进程运行，可访问恒宇系统账号拥有权限的文件和网络。启用聊天钩子后，下一轮普通聊天就会使用它。

运行插件和安装 MaiBot 插件需要 **Python 3.10 或更新版本**。Docker 镜像已包含 Python。原生部署从 `PATH` 查找解释器，也可以将 `AIONEMA_PLUGIN_PYTHON` 设为解释器的绝对路径。更换解释器后重启服务。

<a id="dependencies"></a>

## 为每个插件准备独立的 Python 依赖

`alpha.25` 源码版给每个安装版本单独的包目录。同一个人格里的两个插件可以使用同名库的不同版本。没有额外依赖的插件可以直接核对权限并启用。

1. 部署者打开插件详情，查看「独立 Python 依赖」中的包名和版本范围。安装插件后仍处于停用状态。准备依赖需要当前插件解释器装有 pip 22.2 或更新版本。
2. **离线安装**时，在启动恒宇前将 `AIONEMA_PLUGIN_WHEELHOUSE` 设为专用 wheel 目录的绝对路径。放入当前系统和 Python 对应的 wheel，包括间接依赖，点「准备本机依赖」。本机模式缺包时会停止。未配置本机目录时，可在详情中勾选本次访问 PyPI 的许可，点「从 PyPI 准备依赖」。联网准备会向包索引查询所需包并下载匹配的 wheel。
3. 展开「查看已安装的包」，核对版本、来源、各 wheel 的 SHA-256。确认这个人格的插件权限后启用。准备失败时原环境保留。更换解释器、文件缺失或校验失败时，停用插件后点「重新准备依赖」。
4. 新版在准备依赖和授权后生效。原生插件回退时可复用保留的上一版本环境。卸载会清理当前和已留存的依赖目录。插件的依赖与其他版本分开加载，进程仍使用宿主账号的文件和网络权限。

**用指南针做离线练习。** 在 `sdk/python` 下执行以下命令。[构建脚本](../../sdk/python/examples/compass/build_wheels.py)会在新目录中生成首方示例库的两个版本和一个间接依赖。[插件清单](../../sdk/python/examples/compass/manifest.json)选择 1.x，[处理函数](../../sdk/python/examples/compass/plugin.py)在输入 `45` 时返回 `NE`。

```sh
python3 examples/compass/build_wheels.py compass-wheels
python3 -m aionema_plugin check examples/compass
python3 -m aionema_plugin run examples/compass --wheelhouse compass-wheels --text 45
python3 -m aionema_plugin pack examples/compass -o compass.aionema-plugin
```

把新目录的绝对路径设为上述环境变量，再启动恒宇，导入生成的包，搜索 `demo.compass`。准备本机依赖、授权并启用后，在聊天里发送 `/compass 45`。

**清单格式。** 在原生清单里用 `"dependencies":[{"type":"python_package","name":"aionema-example-bearing","version_spec":">=1.0,<2","local_only":true}]`。可省略版本范围，`local_only` 限制该依赖只能从本机准备。支持最多 16 个不同的包名和常用版本比较符。兼容层也读取 [MaiBot v2 的 Python 包依赖](https://docs.maibot.chat/develop/plugin/manifest)，插件间依赖另行处理。

只接受 wheel。源码构建、VCS、直接 URL、安装命令和系统工具不在此流程内。每次准备最多 120 秒，解析结果最多 128 个包，单环境上限 256 MiB 和 30,000 个目录项。依赖的导入名不同于包名时，兼容层只映射已知名称。

## 用 Starlight 区分聊天和调试

1. 在「插件 → 市场」搜索 `starlight`，无需同步上游目录。打开「查看详情」，核对来源 Aionema、ID `aionema.starlight` 和版本 `0.1.0-alpha.25`。
2. 点击「安装」。可调整问候语 `greeting`、每次增加的数量 `step` 和是否显示计数 `show_count`，再点「保存主体配置」。首次试用可保留默认值。
3. 核对回复、读写插件数据和日志权限，勾选授权，点击「授权并启用」。
4. 回到「会话」，在一个新的管理台聊天会话中发送下面的完整命令。

```text
/aionema.starlight:starlight Mira
```

使用默认配置时，第一次回复为「你好，Mira！ ✦ 1」，再次发送新消息，计数变为 2。另一个新会话已可直接使用同一份配置，计数从 1 开始。

打开「插件 → 已安装 → 查看详情 → 调试组件」，选择一个组件，填入模拟输入，点击「运行一次」。调试使用手工输入、已保存的配置和**临时空存储**。组件在本机运行，结果只显示在预览区，结束时丢弃临时数据。

| 组件 | 模拟输入 | 默认配置下的结果 |
| --- | --- | --- |
| 命令 `starlight` | `Mira` | 问候并显示 1，日志记录计数更新 |
| 工具 `count` | 留空 | 返回 0，即使真实聊天已累计星星 |
| 事件 `observe` | `A synthetic observation` | 只输出日志 `Chat observation received.` |

聊天命令可用 `/插件ID:命令名 参数`。已启用的命令名唯一时，也可以直接输入 `/starlight Mira` 或 `/birthday`。重名或命令名为宿主保留的 `source`、`knowledge` 时请用完整命令。明确的插件命令由宿主直接分派，跳过普通聊天钩子。工具和未指定订阅类型的事件可在调试面板手工运行。正式接入外部平台时，须为主体绑定外部模型，并确认来源会话有发送权限。[平台接入](platforms.zh-CN.md)

<a id="command-images"></a>

## 用命令返回一张图

在聊天里发送 `/sparkline 4 7 6 12 10 16`，查看带有首尾数值的折线图。[Sparkline 示例](../../sdk/python/examples/sparkline/plugin.py)只使用 Python 标准库，在本机绘图。输入 2 至 32 个数字，用逗号或空格分隔。

从 `alpha.25` 源码根目录运行以下命令。`--image-out` 将图片写入新文件，终端输出大小和 SHA-256。再次运行时换一个文件名。

```sh
cd sdk/python
python3 -m aionema_plugin run examples/sparkline --text "4 7 6 12 10 16" --image-out chart.png
python3 -m aionema_plugin pack examples/sparkline -o sparkline.aionema-plugin
```

导入并启用 `demo.sparkline`。打开「调试组件」，输入 `4 7 6 12 10 16`，点「运行一次」。预览只在调试面板显示。发到会话时，图片和说明属于同一次投递。管理台在收到确认后显示图片。该图片不会自动进入表情目录或触发识图。

- 在[清单](../../sdk/python/examples/sparkline/manifest.json)声明 `send.image`，在命令函数中返回 `Image(encoded_bytes, caption="4 → 16")`。附加说明文字还需要 `reply` 权限。返回 `Image(encoded_bytes, kind="emoji")` 时声明 `send.emoji`。
- 每条命令最多一张图片。PNG、JPEG、GIF 或 WebP 原始文件不超过 2 MiB，宽高各不超过 4096 像素。SDK 检查文件头和大小，宿主还会解码并校验。只传编码后的文件字节，不传路径或网址。
- [MaiBot v2](https://docs.maibot.chat/develop/plugin/api-reference) 可使用 `await self.ctx.send.image(image_data, stream_id)` 或 `await self.ctx.send.emoji(emoji_data, stream_id)`，其中图片是标准 Base64，目标使用命令的 `stream_id`。表情作为图片投递。返回值表示已接收候选，实际送达以「发言记录」为准。
- QQ 使用 OneBot 图片段。Telegram 按格式上传照片、动画或文档，说明文字按 Telegram 的 1024 个 UTF-16 代码单元限制处理。凭据及部署步骤见[平台接入](platforms.zh-CN.md)。[图片投递验收](research.zh-CN.md#command-images)

<a id="plugin-history"></a>

## 回顾刚才的对话

群里刚刚约好周六去北坡，后来又讨论了在哪集合。启用 [Catch up 示例](../../sdk/python/examples/catchup/plugin.py)后，发送 `/catchup`。它读取本会话最近最多 12 条可用文字，请[当前人格的模型](#model-service)用两句话区分已定的安排和仍在讨论的建议。如果没有历史或模型，它保持沉默。

从 `alpha.25` 源码根目录开始，用自己的模拟对话和回答试运行。

```sh
cd sdk/python
python3 -m aionema_plugin run examples/catchup --history '[{"role":"user","text":"周六去北坡看星星。"},{"role":"assistant","text":"七点在桥边集合怎么样？"}]' --model-response "周六去北坡，集合时间和地点待确认。"
python3 -m aionema_plugin pack examples/catchup -o catchup.aionema-plugin
```

导入并启用 `demo.catchup`，打开「调试组件」。在「模拟对话」切换成员或主体角色，增加、修改或移除消息，再填入模拟模型回答。点「运行一次」查看结果。这里仅使用填写的样本，不读取会话。要用真实模型，请到「会话」发送命令，生成时可能产生费用。

| [清单权限](../../sdk/python/examples/catchup/manifest.json) | 命令可用的接口 |
| --- | --- |
| `message.get_recent` | `ctx.message.get_recent(limit=20, hours=24, include_replies=True)` 每条命令可读取一次。按原顺序返回只读元组。每条含角色 `role`、正文 `text`、本机记录时间 `at_ms`（Unix 毫秒）。 |
| `message.build_readable` | `ctx.message.build_readable(rows)` 在本地将上述文字排成对话。须同时声明读取权限。 |

- **范围。** 仅当前来源和话题，截止到触发命令之前。可请求 1 至 100 条，最多返回过去 24 小时内的 32 条、合计 16 KiB。只包含普通消息和确认送达的回复。停收、只收期间的内容、导入存档、命令、保密或撤回内容、被更正的旧文及失去依据的回复都不进入窗口。接口省略账号标识与附件。消息正文可能含人名等个人信息。
- **来源变更。** 「发言记录」显示插件读到的条数和其中的主体回复数。宿主将这些来源关联到命令结果及插件存储。撤回会使依赖它的待发内容和存储失效。若同时授予生成权限，插件可把取到的文字交给已绑定的模型。[核对撤回与擦除](research.zh-CN.md#plugin-history)
- **MaiBot v2。** 兼容 [历史消息接口](https://docs.maibot.chat/develop/plugin/api-reference)中的 `await self.ctx.message.get_recent(chat_id, limit=20)` 和 `await self.ctx.message.build_readable(rows)`。使用宿主传给命令的 `chat_id`，仅接受当前会话。可用 `filter_mai=True` 排除主体回复。每条含 `processed_plain_text`、时间戳和调用内临时编号。格式化只处理已读取的列表，使用角色代替真实昵称。全局查询和任意时间范围查询未接入。

<a id="model-service"></a>

## 用一条命令整理观察笔记

在 `alpha.25` 源码的 [Field note 示例](../../sdk/python/examples/fieldnote/plugin.py)里，输入 `/fieldnote 河面上掠过两只雨燕`。插件将斜杠命令后的文字和一条写作要求交给当前人格的规划模型，取回一行观察记录。模型只收到插件组装的提示，恒宇不会自动附上聊天记录或人格档案。

先用模拟回答试运行。命令从仓库根目录执行。

```sh
cd sdk/python
python3 -m aionema_plugin run examples/fieldnote --text "两只雨燕，河面上" --model-response "河面上有两只雨燕。"
python3 -m aionema_plugin pack examples/fieldnote -o fieldnote.aionema-plugin
```

导入包并启用 `demo.fieldnote`。在「调试组件」里输入观察内容和模拟模型回答，即可预览命令结果。要得到实际回答，在「模型服务」[绑定规划模型](providers.zh-CN.md#switch-model)，到「会话」发送完整命令。这个示例在没有绑定模型或输入为空时保持沉默。聊天命令可能产生模型费用，调试和 SDK 的 `run` 使用模拟模型。

| [清单权限](../../sdk/python/examples/fieldnote/manifest.json) | 命令中的用法 |
| --- | --- |
| `llm.get_available_models` | `ctx.llm.get_available_models()` 返回一个模型 ID 的列表，尚未绑定时返回空列表。 |
| `llm.generate` | `ctx.llm.generate(prompt, model="", temperature=None, max_tokens=None)` 最多调用一次。模型名留空或填写当前绑定的 ID。 |
| `reply` | 把 `result["response"]` 或处理后的文本作为回复候选返回，最多 4096 个 UTF-8 字节。 |

`prompt` 可以是字符串，也可以是 1 至 32 项 `role` 与 `content` 组成的列表。首项可用 `system`，其余用 `user` 或 `assistant`，最后一项须为 `user`。正文合计最多 16 KiB。温度可选 0 至 2，输出上限只能调低。其余参数沿用模型配置。生成结果正文最多 16 KiB。宿主只提供模型 ID 和生成文本，凭据留在宿主。模型服务超时单独计算，插件本身限时 5 秒。

兼容层支持 [MaiBot v2 的模型接口](https://docs.maibot.chat/develop/plugin/api-reference)中的这两种调用。使用 `await self.ctx.llm.get_available_models()` 或 `await self.ctx.llm.generate(...)`，在 `_manifest.json` 中分别声明用到的方法。生成成功时，`success` 为真，`model` 和 `model_name` 都是绑定的模型 ID，`reasoning` 为空字符串。模型权限只对显式命令生效。钩子、订阅和规划工具无法再次请求生成。

宿主检查命令及其插件存储的来源。明确要求保密的内容不会通过这条接口发给模型。授权、配置或来源在请求期间变更时，旧结果会失效。严格调度还需要可用的计数器和足够额度。打开「发言记录」核对模型调用与最终投递，或[复现计量实验](research.zh-CN.md#model-service)。

<a id="planner-tools"></a>

## 让模型自己查一次工具

`alpha.25` 源码版支持原生规划工具。部署者在「插件」里确认该版本的权限后，同一个人格的所有会话都能使用插件，各来源的业务数据独立保存。

1. 绑定[日常规划模型](providers.zh-CN.md)，安装并启用上面的星光插件。先发 `/starlight Mira`，再用普通消息问「我们这里攒了多少颗星？请查一下星光计数」。模型可以选择 `count`，用当前会话的计数回答，也可以不调用工具。
2. 打开「会话 → 发言记录」，查找工具名、处理状态、模型调用次数及已知 tokens。调用成功时，第一次请求决定查什么，第二次把结果交给同一模型决定怎样回复或保持沉默。两次请求可能分别计费。插件返回的文字不会直接发到群里。
3. 在另一个会话询问，检查计数是否独立。调试面板始终使用临时空存储，因此预览 `count` 仍返回 `0`。需要停止自动使用时，停用插件即可。

**用参数写一个工具。** 打开 `sdk/python`，对照[距离换算清单](../../sdk/python/examples/units/manifest.json)和[处理函数](../../sdk/python/examples/units/plugin.py)，在本机运行下列命令。

```sh
python3 -m aionema_plugin check examples/units
python3 -m aionema_plugin run examples/units --kind tool --name convert_distance --arguments '{"value":5,"unit":"km"}'
python3 -m aionema_plugin pack examples/units -o units.aionema-plugin
```

第二条命令输出的 `text` 应为 `3.11 mi`。导入生成的包，搜索 `demo.units`。安装并授权后，在「调试组件」里选 `convert_distance`，用 `{"value":5,"unit":"km"}` 试算。调试只在本机执行工具。要试用模型续答，在聊天里问「请用距离换算工具查一下，5 公里是多少英里？」

- 在清单中声明 `planner_tool`，给 `kind: "tool"` 组件填写 `parameters`。零参数写 `[]`。组件还可以用 `argument_example` 提供符合参数声明的调试样例，管理台会自动填入，日常请求不附带样例。省略参数声明的旧工具和目前兼容层的工具仍只供手动调试。
- 每个工具最多 12 个参数。每项填写唯一的 `name`、`kind`、`description` 和布尔值 `required`。名称以小写字母开头，最多 48 个小写字母、数字或下划线。说明最多 200 个 UTF-8 字节。支持 `text`（最多 1024 字节）、`integer`（64 位有符号）、`number`（有限数值）和 `boolean`。参数对象最多 4096 字节，不能有额外字段。
- `@plugin.tool("convert_distance")` 从 `ctx.arguments` 读参。工具获得插件配置和已授权的本插件、本来源存储快照，`ctx.text` 为空。返回非空文本，最多 4096 个 UTF-8 字节。工具调用不能提交存储变更或日志。只读约束适用于宿主接口，Python 进程仍具有运行账号的文件和网络权限。
- 普通聊天按插件 ID 和组件名排序，最多提供 32 个工具，描述和参数清单合计上限 32 KiB。个人回忆、保密消息、使用跨会话共享资料的回合、平台控制命令和定时发言不提供工具。参数不合法、执行失败、授权变更、预算不足或重复请求工具时，本轮停止。[规划与计量验收](research.zh-CN.md#planner-tools)

## 在市场直装 MaiBot 插件

1. 点击「同步 MaiBot 目录」。恒宇从 [Mai-with-u/plugin-repo](https://github.com/Mai-with-u/plugin-repo) 同步公开元数据。可以在本机按名称、ID、作者、描述或标签搜索。
2. 选择来源「MaiBot」，点击「仅兼容」，搜索 `birthday` 或「生日」。找到「生日快乐，麦麦」，核对「规划前提示」标记和 ID `github.sodacodesave.birthday-plugin`。
3. 点击「安装」。恒宇获取固定提交的清单、原始 `plugin.py` 和受支持的同目录模块，在本机检查后安装，默认停用。无需运行 MaiBot 服务、手工下载 ZIP 或改写源码。
4. 设置 `birthday_month` 和 `birthday_day`，核对插件自身的 `plugin_enabled` 开关，保存配置并授权启用。回到「会话」发送下面的命令，查询生日和提醒状态。

```text
/github.sodacodesave.birthday-plugin:birthday
```

要预览生日提醒，可在测试主体上把日期设为当天，将 `birthday_prompt_template` 设为 `Star Day {month}/{day}`，保存后在「调试组件」里选「规划前提示」，输入一条模拟消息。生日当天的普通聊天会把提示放入 `chat.plugin_hints` 交给外部规划模型，宿主在系统指令中注明这些提示仅供本轮参考。模型仍可选择沉默，插件不会定时主动发送生日消息。

### 已验证的上游版本

下表链接指向用合成输入验证过的原始提交。兼容标记只覆盖该版本列出的行为，其他版本须分别核对。

| 搜索词和原始版本 | 管理台标记 | 可复现的行为 |
| --- | --- | --- |
| [生日快乐，麦麦 1.1.0](https://github.com/SodaCodeSave/MaiBot-Birthday-Plugin/blob/f6a9cb489595a29ad10ea3827923cf94b4d4d06f/plugin.py) | 规划前提示 | `/birthday` 查询生日。另一个钩子在生日当天追加规划提示。 |
| [不要只说不干 1.0.4](https://github.com/cateyemizuki/cateye_filter_assistant/blob/0b119fba7b00eb3cea8947cc4df239110a421a2d/plugin.py) · [filter_core.py](https://github.com/cateyemizuki/cateye_filter_assistant/blob/0b119fba7b00eb3cea8947cc4df239110a421a2d/filter_core.py) | 历史筛选 | 打开 `plugin_enabled` 和 `filter_strip_assistant_messages`。调试输入 `user,assistant,user,assistant`，仅按角色隐藏下标 `[1,3]` 的助手回复，原始记录保留。 |
| [属于是猎杀者 1.0.1](https://github.com/MorphieEndless/maibot-shuyushi-slayer/blob/3547ba6093206f26da53d219064efa470825f085/plugin.py) | 发送前处理 | 设置 `slayer_kill_ratio` 为 `1.0`，调试输入 `属于是，积分成功`，得到 `积分成功`。清除概率可设为 0 至 1。 |
| [恕我直言 · Side Reply Channel 0.2.0](https://github.com/yufei-pan/maibot-side-reply-channel/blob/068cb989a7eb0ac5ef71ac956b52cc9e536f2346/plugin.py) | 工具模拟 | 选择 `side_reply` 工具并输入 `Mira`，只预览文本候选。不会获得真实平台回执或写入主线聊天历史。 |

同步失败时可继续查询上次成功同步的本机目录。若找不到某个版本，取消「仅兼容」查看原因。「可检查」的条目可以点击「检查并安装」。「可试运行」表示静态检查通过，组件行为仍待本机验证。「未验证」「不兼容」「已撤下」仅展示信息。成功同步后，若已安装的上游版本、提交或来源不再匹配可用条目，恒宇会停用该安装。

兼容层支持部分 v2 声明、嵌套配置和同目录相对导入，最多 8 个附加 Python 模块。每个源文件不超过 128 KiB，源码合计不超过 512 KiB。安装后可在详情中核对附加文件名和 SHA-256。已映射的阻塞式钩子包括 `maisaka.planner.before_request` 对应角色筛选，`maisaka.replyer.before_request` 对应规划提示，`maisaka.reply.before_post_process` 或 `maisaka.replyer.before_post_process` 对应回复后处理，`send_service.before_send` 对应发送前文本处理。可用组件以安装详情为准。[清单中的 Python 包](#dependencies)可按版本独立准备。插件间依赖、私有宿主接口、专用数据库、其他钩子、平台适配器和 WebUI 扩展不在此范围。每次调用使用独立进程，模块内存和计时器不会跨调用保留。

对已支持的阻塞式 [MaiBot 钩子](https://docs.maibot.chat/develop/plugin/hooks)，省略或留空名称时使用方法名。两个文本处理阶段都可返回 `{"action":"abort"}` 来停止后续处理并拦截回复。`custom_result` 中的原因不会发到聊天里。正数 `timeout_ms` 可缩短异步处理函数的等待时间，整个进程仍受宿主 5 秒上限约束。异常按恒宇宿主规则处理。只读订阅见[事件订阅](#subscriptions)。

## 管理已有安装

| 操作 | 对该主体的影响 |
| --- | --- |
| 保存配置、停用、重新启用 | 所有会话统一变更，各来源会话的插件业务数据保留。停用后自动钩子和手工调试均停止。 |
| 更新 | 在「可更新」核对新版权限。更新采用新版默认配置，停用插件并清理各会话的插件业务数据。 |
| 回退原生插件 | 有上一版本时可恢复其代码和配置。插件保持停用，业务数据重新开始。 |
| 卸载 | 在详情点「卸载」并二次确认，移除该主体的安装及其各会话的插件业务数据。 |

更新或回退后须重新检查配置和权限，再明确启用。若版本或授权发生变化，请点「重新读取」后核对。

## 开发原生插件

在仓库或一键包的解压根目录执行以下命令。SDK 的检查和打包使用 Python 标准库，可直接在 [sdk/python](../../sdk/python/) 中运行。若系统使用 `python` 作为命令名，请确认它指向 Python 3.10 或更新版本。

```sh
cd sdk/python
python3 -m aionema_plugin new hello --id demo.hello
python3 -m aionema_plugin check hello
python3 -m aionema_plugin pack hello -o hello.aionema-plugin
python3 -m aionema_plugin check hello.aionema-plugin
python3 -m aionema_plugin run hello.aionema-plugin --kind command --name hello --text Mira
```

`new` 生成 `manifest.json` 和 `plugin.py`。`check` 与 `pack` 静态核对清单、语法和组件，不导入插件。打包时使用新的输出文件名。`run` 会执行代码，生成的示例返回 `Hello, Mira!`。在「插件 → 导入原生包」选择 `hello.aionema-plugin`，点「导入本机目录」，搜索 `demo.hello`，安装并授权后用 `/demo.hello:hello Mira` 测试。

原生包使用 UTF-8 JSON，包含 `manifest` 和 `code`，导入上限为 **512 KiB**，单个 Python 源文件上限为 128 KiB。新插件从 `0.1.0-alpha.1` 开始。同一 ID 的代码或清单改变后须提高版本号，例如 `0.1.0-alpha.2`。自建插件应使用自己的 ID，避开保留的 `aionema.` 前缀和已验证的上游 ID。

参照 Starlight 的[清单](../../sdk/python/examples/starlight/manifest.json)和[处理函数](../../sdk/python/examples/starlight/plugin.py)。清单格式为 `aionema.plugin.v1`，组件须与 `@plugin.command`、`@plugin.tool`、`@plugin.event` 或 `@plugin.hook` 注册的同步函数一一对应。

```sh
python3 -m aionema_plugin check examples/starlight
python3 -m aionema_plugin run examples/starlight --name starlight --text Mira --config '{"greeting":"Hello","step":3}'
python3 -m aionema_plugin run examples/starlight --kind tool --name count --storage '{"count":"3"}'
python3 -m aionema_plugin run examples/starlight --kind event --name observe --text "A synthetic observation"
```

每条命令独立运行。工具 `count` 返回的 `3` 来自显式传入的 `--storage`。命令从 `ctx.text` 获取输入，规划工具从 `ctx.arguments` 读取参数。配置支持 `text`（最多 1024 个 UTF-8 字节）、`integer`（32 位有符号整数）、`boolean`、`number`（有限数值）和 `strings`。用同名方法读取，例如 `ctx.config.number("keep_ratio")` 和 `ctx.config.strings("blocked_terms")`。字符串数组在处理函数中为只读元组。管理台中用 JSON 字符串数组填写，如 `["[draft]","[internal]"]`，填 `[]` 清空。每个数组最多 64 项，每项最多 256 个 UTF-8 字节。完整配置最多 16 个字段，JSON 合计最多 128 KiB。

| 能力 | 用法和限制 |
| --- | --- |
| `send.image` · `send.emoji` | [命令最多回复一张图片](#command-images)。有说明文字时另需 `reply`。 |
| `message.get_recent` · `message.build_readable` | [读取当前会话的近期文字，在本机排成对话](#plugin-history)。 |
| `llm.get_available_models` · `llm.generate` | [在显式命令里调用已绑定的模型](#model-service)。按用到的方法分别声明权限。 |
| `planner_tool` | 允许带 `parameters` 的原生工具返回只读结果给外部模型。此结果无需 `reply` 权限。 |
| `reply` | 命令、手动工具或事件返回文本候选。输入和返回文本分别最多 4096 个 UTF-8 字节。 |
| `storage` | 通过 `ctx.storage` 提交字符串键值，最多 32 项，每个值最多 1024 字节，合计最多 16 KiB。 |
| `log` | 通过 `ctx.log(...)` 记录调试信息，每次最多 8 条，每条最多 512 字节。 |

<a id="catalog-filters"></a>

## 哪些记忆拿来回答，哪些提案留到以后？

在 `alpha.25` 源码版，部署者可以分别筛选本轮检索结果和外部模型的学习提案。比如，保留「试用词」的原始释义，暂时不从目录推荐它，同时跳过带有「猜测」字样的模型提案。

1. 进入 `sdk/python`，查看示例的[清单](../../sdk/python/examples/filters/manifest.json)和[处理函数](../../sdk/python/examples/filters/plugin.py)。运行下面的命令。两个模拟都返回 `"omit":[0]`。
2. 在「插件 → 导入原生包」中导入 `filters.aionema-plugin`，搜索 `demo.filters`。安装后核对两项权限，授权给当前人格。
3. 在「调试组件」里选「检索筛选」，点「运行一次」。默认保留「星门」，跳过「试用词」。切到「学习筛选」，可以看到「蓝潮 · 猜测是夜班」被跳过。可编辑、增加或移除模拟条目。调试不会写入学习目录。
4. 实际聊天时，在「发言记录」查看每组保留数。学习提案仍需经过宿主最终核对，保留数可能高于实际写入数。

```sh
python3 -m aionema_plugin check examples/filters
python3 -m aionema_plugin pack examples/filters -o filters.aionema-plugin
python3 -m aionema_plugin run examples/filters --kind filter_recall --candidates '[{"kind":"jargon","basis":"observation","label":"Sandbox","detail":"Temporary room"}]'
python3 -m aionema_plugin run examples/filters --kind filter_learning --candidates '[{"kind":"jargon","basis":"inference","label":"Blue tide","detail":"Tentative term"}]'
```

| 钩子及同名权限 | 本轮可见的内容 | 返回结果的作用 |
| --- | --- | --- |
| `filter_recall` | 当前来源获准推荐的目录条目和整理结果，同一条目的同一版本只出现一次，合计最多 9 项 | 从本轮规划的两处列表同时移除该条目。原有目录和获准聊天历史保留，已移除的表情不能发送。 |
| `filter_learning` | 最多 4 项已经核对原文的模型提案，来源类型为 `inference`，不含表情。人物和记忆的内容取自原话。 | 只跳过指定的模型提案。明确释义、重复表达、原始自述等本机自动学习仍按[人格学习设置](chat.zh-CN.md#catalog-settings)执行。 |

`ctx.candidates` 是只读元组。每项含 `kind`、`basis`、`label` 和 `detail`，其中标签和内容可能包含当事人的原话。筛选调用不另传聊天全文、账号字段、媒体、账本编号或插件存储。返回 `None` 保留全部，返回 `HookResult(omit=(0, 2))` 跳过第 1、3 项。序号从 0 开始，必须递增且不能重复。同一阶段按 `order`、插件 ID 和组件名依次执行，后一个组件只看前一个留下的候选。空列表不触发日常筛选。

筛选器不能添加、改写、排序、写入存储或输出日志。执行失败或返回无效时，跳过本轮对应列表，保留其他处理环节。[研究对照](research.zh-CN.md#catalog-filters)

## 试用四个聊天钩子

在 `sdk/python` 目录下查看 [demo.hooks 清单](../../sdk/python/examples/hooks/manifest.json)和[四个处理函数](../../sdk/python/examples/hooks/plugin.py)，再运行下面的独立模拟。命令使用合成输入，无需启动恒宇服务。

```sh
python3 -m aionema_plugin check examples/hooks
python3 -m aionema_plugin pack examples/hooks -o hooks.aionema-plugin
python3 -m aionema_plugin run hooks.aionema-plugin --kind filter_history --roles '["assistant","user","assistant"]'
python3 -m aionema_plugin run hooks.aionema-plugin --kind before_plan --text 'Ready?'
python3 -m aionema_plugin run hooks.aionema-plugin --kind after_reply --text 'Assistant: Ready!'
python3 -m aionema_plugin run hooks.aionema-plugin --kind before_send --text '[draft] Ready!'
python3 -m aionema_plugin run hooks.aionema-plugin --kind before_send --text 'Ready!' --group-id 7 --config '{"muted_groups":["7"]}'
```

导入 `hooks.aionema-plugin`，搜索并安装 `demo.hooks`，核对「聊天钩子」和「组件」后在测试主体上授权启用。使用默认设置，在「调试组件」中逐行试跑下表。管理台的角色序列用英文逗号分隔，命令行使用 JSON 数组。只有命令行模拟可以指定群号。

| 执行阶段和所需同名权限 | 处理函数可见的输入 | 管理台模拟输入及预览结果 |
| --- | --- | --- |
| 1. 历史筛选 `filter_history` | `ctx.roles` 最多包含 64 个 `user` 或 `assistant` 角色，`ctx.text` 为空。 | 输入 `assistant,user,assistant`，隐藏第一条助手消息，界面显示「第 1 条（下标 0）」。示例默认保留最近一半的助手消息，向上取整。 |
| 2. 规划前提示 `before_plan` | `ctx.text` 为当前消息。每个处理函数可向外部规划模型追加一条提示。 | 输入 `Ready?`，追加 `Answer the question first.`。日常聊天使用本地模拟模型时跳过此阶段。 |
| 3. 回复后处理 `after_reply` | `ctx.text` 为拟回复的文本。 | 输入 `Assistant: Ready!`，得到 `Ready!`。 |
| 4. 发送前处理 `before_send` | `ctx.text` 为当前待发文本。普通群聊还提供 `ctx.group_id`，私聊和管理台调试时为 `None`。 | 输入 `[draft] Ready!` 时拦截，输入 `Ready!` 时保留原文。最后一条命令行示例只对指定群号拦截该文本。 |

注册时直接写出阶段和名称，例如 `@plugin.hook("before_send", "guard_send", order=10)`。在清单中填入相同的 `kind`、`name`、`order` 和一段 `description`，并在 `capabilities` 中声明 `before_send`。同一阶段先按整数 `order` 从小到大执行（−100 至 100，默认 0），相同则依次按插件 ID 和组件名排序。历史筛选读取上一轮筛选留下的角色，文本处理读取上一个组件修改后的草稿。命令行可用 `--name` 指定同一阶段中的某个组件。

- 返回 `HookResult(omit=(0, 2))`，可在本轮模型看到的历史中隐藏下标 0 和 2 的助手消息。下标从 0 开始，须严格递增。用户消息和原始账本保持不变。
- 在 `alpha.25` 源码版，`filter_history` 一旦隐藏任一条历史，宿主就会移除这轮规划的整组[话题线索](chat.zh-CN.md#topic-clues)。模型返回的候选序号随之失效。
- 规划提示返回字符串或 `None`。宿主按顺序追加非空白提示，每条最多 4096 个 UTF-8 字节，合计最多 8 KiB。提示只用于当前请求，不成为记忆证据。
- 两个文本处理阶段都可以返回 `None` 保留原文、返回字符串改写，或返回 `HookResult.block()` 终止后续处理并拦截整条回复。非空草稿不能改为空白。钩子的输入文本以及这两个阶段的输出文本分别最多 16 KiB。

### 在普通聊天中核对效果

在使用本地模拟的全新测试主体上，打开「会话」发送 `Hello`，先确认问候语以「你好，我是」开头。把 `demo.hooks` 的 `blocked_terms` 设为 `["你好，我是"]` 并保存，再发送一条新的 `Hello`，钩子应拦下这句问候。恢复 `["[draft]","[internal]"]` 或停用插件后再试一次。配置对该主体所有会话生效。外部模型会自行选择措辞。

自动钩子只处理已唤醒主体在获准发送的来源会话中的普通消息。明确命令、已撤回或已被更正替代的输入、保密消息和离线影子都跳过这条路径。钩子能影响本轮模型看到的内容和回复草稿，不能直接修改主线人格、学习或记忆，不能选择媒体、改变目标、主动发言或把沉默改成回复。即使同一插件中的命令有存储权限，钩子也不能读取或写入插件存储。记录日志须声明 `log`。

每次调用**限时 5 秒**。历史筛选或规划提示准备失败时停止本次请求。目录筛选失败时跳过对应候选列表。回复处理失败时，宿主不会把未经处理的草稿发出去。交付前会再次核对授权、插件版本和已启用的钩子，停用或重新配置可能使正在处理的回复失效。若出现意外沉默，可先停用相关插件，核对配置，再用合成输入复现。不要在配置、示例或日志中放入真实凭据和私聊资料。

<a id="subscriptions"></a>

## 订阅新消息和投递回执

想知道恒宇收到了多少条消息、哪些回复已送达，可以安装 [demo.observer](../../sdk/python/examples/observer/plugin.py)。在 `sdk/python` 下打包并分别模拟两种事件。

```sh
python3 -m aionema_plugin pack examples/observer -o observer.aionema-plugin
python3 -m aionema_plugin run examples/observer --kind message_observed --audience direct --text "星"
python3 -m aionema_plugin run examples/observer --kind delivery_recorded --platform local --status delivered
```

导入、安装并授权后，在管理台「会话」发送 `Hello`。回到插件详情的「事件订阅」，点「重新读取」。如果本次回复已送达，两个组件应各多一次完成记录。调试面板的合成调用单独显示日志，运行统计只计自动事件。

| 订阅类型与同名权限 | 触发时机 | 处理函数收到的数据 |
| --- | --- | --- |
| `message_observed` | 获准的普通消息首次入账 | `ctx.text` 为本条原文，最多 16 KiB。没有附件或历史。 |
| `delivery_recorded` | 一次发送有了结果，或待确认的投递收到确认 | `ctx.event.status` 是 `uncertain`、`delivered`、`rejected` 或 `suppressed`。正文为空。 |

用 `@plugin.event("watch", on="message_observed")` 注册处理函数。在[清单](../../sdk/python/examples/observer/manifest.json)中声明同名组件和权限。两个订阅的 `ctx.event` 都含平台、会话类型和两个不透明编号。`message_id` 关联当前授权版本中同一条消息的多次事件，`id` 区分收件和各次状态变化。`uncertain` 表示结果未知。之后确认送达，会再收到一次 `delivered`。重复入站与重复确认不会重复通知。

订阅以只读方式在后台执行，处理函数返回 `None`。要改写或拦截回复，请使用聊天钩子。显式命令、保密或已撤回的输入跳过订阅。队列最多等待 128 次调用，执行前复核来源和授权。队满时丢弃新任务，重启后接收新事件。管理台按本次启动和当前授权版本汇总完成、失败与丢弃次数。

兼容层可识别显式订阅 `EventType.ON_MESSAGE` 的非拦截处理器。`EventType.AFTER_SEND` 和观察模式的 `send_service.after_send` 只接收已送达状态。仅接入使用上述字段的处理器。参考 [MaiBot 事件](https://docs.maibot.chat/develop/plugin/event-handlers)和 [Hook](https://docs.maibot.chat/develop/plugin/hooks)。
