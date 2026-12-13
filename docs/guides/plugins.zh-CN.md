# 插件市场与 Python SDK

[English](plugins.en.md) · [文档首页](../README.md) · [部署指南](deploy.zh-CN.md) · [聊天指南](chat.zh-CN.md)

适用于 `main` 和 `0.1.0-alpha.19`。首次使用可先在管理台试用内置的 **Starlight 星光**，无需同步上游目录。

## 先核对主体和权限

使用**部署者令牌**登录[本机管理台](http://127.0.0.1:8787)，唤醒主体，退出研究模式，打开「插件」。普通管理员和离线影子没有插件管理入口。先核对页首的主体名称和 LifeId。

**安装、授权、启停、配置、更新、回退和卸载都对这个 LifeId 的所有现有和未来会话生效。** 切换聊天会话不会改变插件列表。群聊和私聊各自保留业务数据，发送权限也分别核对。

**只运行你信任的代码。** 插件在部署机上的独立 Python 进程中执行。进程分离不提供安全沙箱，代码仍可能访问系统账户可读写的文件和网络。请核对来源、版本、代码和所需权限。兼容标记只说明接口支持范围。导入和安装都不执行插件代码，安装后默认停用。

所有插件运行时都需要 **Python 3.10 或更新版本**。Docker 镜像已包含 Python。原生部署会从 `PATH` 查找解释器，也可以在启动恒宇前将 `AIONEMA_PLUGIN_PYTHON` 设为解释器可执行文件的绝对路径。更换解释器后重启服务。找不到 Python 时仍可安装兼容插件，启用和调试需要可用的解释器。

## 用 Starlight 区分聊天和调试

1. 在「插件 → 市场」搜索 `starlight`，打开「查看详情」，核对来源 Aionema、ID `aionema.starlight` 和版本 `1.0.0`。
2. 点击「安装」。可调整问候语 `greeting`、每次增加的数量 `step` 和是否显示计数 `show_count`，再点「保存主体配置」。首次试用可保留默认值。
3. 核对回复、读写插件数据和日志权限，勾选信任当前版本，点击「授权并启用」。
4. 回到「会话」，在一个新的管理台聊天会话中发送下面的完整命令。

```text
/aionema.starlight:starlight Mira
```

使用默认配置时，第一次回复为「你好，Mira！✦ 1」，再次发送新消息，计数变为 2。另一个新会话已可直接使用同一份配置，计数从 1 开始。

打开「插件 → 已安装 → 查看详情 → 调试组件」，选择组件，填入模拟输入，点击「运行一次」。每次调试都使用主体已保存的配置和**临时空存储**。恒宇不把聊天原文或会话中的插件数据交给调试调用，不向聊天发送结果，也不提交本轮存储修改。调试仍会执行本机代码。

| 组件 | 模拟输入 | 默认配置下的结果 |
| --- | --- | --- |
| 命令 `starlight` | `Mira` | 问候并显示 1，日志记录计数更新 |
| 工具 `count` | 留空 | 返回 0，即使真实聊天已累计星星 |
| 事件 `observe` | `A synthetic observation` | 只输出日志 `Chat observation received.` |

聊天命令可用 `/插件ID:命令名 参数`。已启用的命令名唯一时，也可以直接输入 `/starlight Mira` 或 `/birthday`。重名时请用完整命令。工具和事件通过手工模拟调用。正式接入外部平台时，须为主体绑定外部模型，并确认来源会话有发送权限。明确的插件命令由宿主直接分派。[平台接入](platforms.zh-CN.md)

## 在市场直装 MaiBot 生日查询

1. 点击「同步 MaiBot 目录」。恒宇从 [Mai-with-u/plugin-repo](https://github.com/Mai-with-u/plugin-repo) 同步公开元数据。搜索在本机完成。可按名称、ID、作者、描述或标签搜索，按来源、分类和兼容状态筛选，并按名称或已安装优先排序。
2. 选择来源「MaiBot」，点击「仅兼容」，搜索 `birthday` 或「生日」。找到「生日快乐，麦麦」，核对「命令兼容」和插件 ID `github.sodacodesave.birthday-plugin`。
3. 点击「安装」。恒宇直接获取并校验固定版本的上游清单和原始 `plugin.py`。无需运行 MaiBot 服务、手工下载 ZIP 或改写源码。
4. 设置月份和日期，保存配置并授权启用。回到「会话」发送下面的命令，查询配置的生日、提醒设置和当天是否匹配。

```text
/github.sodacodesave.birthday-plugin:birthday
```

已验证 [SodaCodeSave/MaiBot-Birthday-Plugin 1.1.0 的原始代码](https://github.com/SodaCodeSave/MaiBot-Birthday-Plugin/blob/f6a9cb489595a29ad10ea3827923cf94b4d4d06f/plugin.py)，固定提交为 `f6a9cb489595a29ad10ea3827923cf94b4d4d06f`。**只支持生日查询命令。** 「生日提醒状态」仅供查询。兼容层不运行生日提示 Hook，也不会向模型注入生日提醒。其他版本和其他插件需要分别验证。

同步失败时可继续查询上次成功同步的本机目录。若找不到该版本，取消「仅兼容」查看条目原因。未验证、不兼容或已撤下的条目不可直接安装。上游版本或文件校验值改变时，安装会停止。

### 其他 MaiBot 插件能直接用吗？

选择「可检查」可找到有固定发布提交、使用 v2 清单并符合当前接口范围的候选。点击「检查并安装」，恒宇会校对清单和提交，在本机静态分析单文件 `plugin.py`。通过后先保持停用。检查只确认可识别的接口，仍需部署者审阅代码并授权运行。插件可能被拒绝，界面会给出原因。

| 状态 | 可执行的操作 |
| --- | --- |
| 命令兼容 | 已核对指定发布版本的命令。例如生日查询。 |
| 工具模拟 | 只在调试面板中调用，结果不会发送到平台。 |
| 可检查 | 在安装之前检查入口、依赖、声明和可用组件。 |
| 可试运行 | 静态检查通过，需在本机确认组件行为。 |
| 未验证、不兼容或已撤下 | 仅展示信息。 |

已用 [Side Reply Channel 0.2.0](https://github.com/yufei-pan/maibot-side-reply-channel/blob/068cb989a7eb0ac5ef71ac956b52cc9e536f2346/plugin.py) 的原始工具做过本机模拟。搜索 `side_reply` 或「恕我直言」，在「调试组件」里输入 `Mira`，可看到候选文本和未发送说明。不会获得真实平台回执或写入主线历史。

通用兼容层支持可识别的命令、手工工具与非拦截事件、简单配置、日志和当前流文本候选。需要多文件依赖、额外 Python 包、专用数据库、私有宿主接口、自动注入 Hook、平台适配器或 WebUI 扩展的插件需要进一步适配。插件试验不运行真实平台动作。每次调用使用独立进程，模块内存和计时器不会跨调用保留。安装版本与上游目录失配时会停用该版本。

## 管理已有安装

| 操作 | 对该主体的影响 |
| --- | --- |
| 保存配置、停用、重新启用 | 所有会话统一变更，各来源会话的插件业务数据保留 |
| 更新 | 在「可更新」核对新版权限。更新采用新版默认配置，停用插件并清理各会话的插件业务数据 |
| 回退 | 有上一版本时可恢复其代码和配置。插件保持停用，业务数据重新开始 |
| 卸载 | 在详情点「卸载」并二次确认，移除该主体的安装及其各会话的插件业务数据 |

更新或回退后须重新检查配置和权限，再明确启用。若版本或授权发生变化，请点「重新读取」后核对。

## 开发原生插件

在仓库根目录执行以下命令。SDK 仅依赖 Python 标准库，可直接在 [sdk/python](../../sdk/python/) 中运行。若系统使用 `python` 作为命令名，请确认它指向 Python 3.10 或更新版本。

```sh
cd sdk/python
python3 -m aionema_plugin new hello --id demo.hello
python3 -m aionema_plugin check hello
python3 -m aionema_plugin pack hello -o hello.aionema-plugin
python3 -m aionema_plugin check hello.aionema-plugin
python3 -m aionema_plugin run hello.aionema-plugin --kind command --name hello --text Mira
```

`new` 生成 `manifest.json` 和 `plugin.py`。`check` 与 `pack` 静态核对清单、语法和组件，不导入插件。打包时使用新的输出文件名。`run` 会执行代码，生成的示例返回 `Hello, Mira!`。在「插件 → 导入原生包」选择 `hello.aionema-plugin`，点「导入本机目录」，搜索 `demo.hello`，安装并授权后用 `/demo.hello:hello Mira` 测试。

原生包使用 UTF-8 JSON，包含 `manifest` 和 `code`，导入上限为 **512 KiB**。同一 ID 的代码或清单改变后须提高三段式版本号，例如从 `1.0.0` 改为 `1.0.1`。自建插件应使用自己的 ID，避开保留的 `aionema.` 前缀和受支持的上游 ID。

参照 Starlight 的[清单](../../sdk/python/examples/starlight/manifest.json)和[处理函数](../../sdk/python/examples/starlight/plugin.py)。清单格式为 `aionema.plugin.v1`，组件须与 `@plugin.command`、`@plugin.tool`、`@plugin.event` 注册的同步函数一一对应。下列示例在命令行显式传入测试配置和存储。

```sh
python3 -m aionema_plugin check examples/starlight
python3 -m aionema_plugin run examples/starlight --name starlight --text Mira --config '{"greeting":"Hello","step":3}'
python3 -m aionema_plugin run examples/starlight --kind tool --name count --storage '{"count":"3"}'
python3 -m aionema_plugin run examples/starlight --kind event --name observe --text "A synthetic observation"
```

每条命令独立运行。工具 `count` 返回的 `3` 来自显式传入的 `--storage`。处理函数从 `ctx.text` 获取输入，从 `ctx.config` 读取文本、32 位有符号整数或布尔配置。只声明需要的能力。

| 能力 | 用法和限制 |
| --- | --- |
| `reply` | 返回文本候选。输入和返回文本分别最多 4096 个 UTF-8 字节 |
| `storage` | 通过 `ctx.storage` 提交字符串键值，最多 32 项，每个值最多 1024 字节，合计最多 16 KiB |
| `log` | 通过 `ctx.log(...)` 记录调试信息，每次最多 8 条，每条最多 512 字节 |

单次执行限时 5 秒。若没有预期结果，先核对解释器、组件名称、声明的能力和配置类型，再使用合成输入复现。不要在配置、示例或日志中放入真实凭据和私聊资料。
