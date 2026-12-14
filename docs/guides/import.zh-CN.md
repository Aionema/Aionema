# 把旧档带进恒宇

部署者或授权管理员可以把旧资料放进指定会话，在群里问到一句黑话时追溯它的出处。恒宇将导入内容标为「旧档资料」。原始摘要、人物主张和历史图片均保留其来源类别。

<a id="life-archive"></a>

## 从一个文件恢复恒宇主体

一份档案对应一个 LifeId。[独立生命分支](chat.zh-CN.md#life-branches)留在原部署中。恢复父主体后，本机管理员可以按原会话权限查看历史。归档的消息不会自动成为新分支可继承的资料。

同一个 LifeId 的所有会话共用一套学习和推荐开关。档案会保留这些设置及各会话资料的来源。新机器需要重新绑定外部模型，按需为整个主体启用 Ethos5M。模型使用授权、增量缓存以及插件安装和运行授权均留在原部署。

1. 用部署者或已授权的管理员账号登录管理台，打开「生命档案」，下载当前主体的 `.lifebundle` 文件。
2. 在新机器的恒宇管理台打开同一入口，选择文件，点「恢复到本机」。只需要这一份文件，原设备可以离线。恒宇自动检查版本、大小、内部摘要和主体记录。
3. 恢复结果会显示 LifeId、本机目录、快照时间和账本修订。选择一个会话即可查看它的资料。若当前管理台运行的是另一个主体，恢复副本会放进数据目录下的 `recovered/<LifeId>/`。要继续与它聊天，用结果中的目录启动服务。

```sh
AIONEMA_DATA="/path/from/restore-result" AIONEMA_LISTEN="127.0.0.1:8788" ./aionema serve
```

新目录首次启动会在本机生成管理员访问令牌。管理台可传输 32 MiB 以内、展开后 64 MiB 以内的文件。更大的档案可用命令行，原生数据段上限为 256 MiB。恢复只需第一条命令。第二条用于直接从本机账本创建新文件，第三条可选，用于查看清单。

```sh
./aionema-import life-restore Aster.lifebundle
./aionema-import life-export /path/to/data/life.db Aster-backup.lifebundle
./aionema-import life-inspect Aster.lifebundle
```

只给文件时，命令行会在当前目录的 `aionema-restored/<LifeId>/` 创建数据目录。也可在文件名后带上目标数据目录。Windows 使用 `aionema-import.exe`，并用 PowerShell 设置 `$env:AIONEMA_DATA` 和 `$env:AIONEMA_LISTEN` 后运行 `.\aionema.exe serve`。

| 结果 | 本机行为 |
| --- | --- |
| `restored` | 按档案建立相同 LifeId 的新账本。 |
| `advanced` | 本机副本自上次恢复后未改动，档案内的历史记录证明是后续快照，原子更新到较新状态。 |
| `preserved` | 本机已有相同记录、后续修改、撤回或其他分歧时保留本机版本。页面显示的修订和时间取自实际保留的账本。 |

档案保存获准的主体状态、会话与记忆、媒体、来源和已知擦除标记。影子主体恢复后仍处于只读状态。日常模型的凭据、外部发送授权、待发动作、临时研究会话、独立的 Ethos 神经回放检查点及模型权重需要另外管理。原平台的账号与模型服务在目标机器重新配置。

在 `alpha.25` 源码版，恢复时保留「停收停发」。原已开放的外部来源恢复为「只收消息」。核对账号和话题后，在[来源与用量](chat.zh-CN.md#source-access)中恢复收发。主动发言需重新授权。

`.lifebundle` v1 采用可直接读取的 ZIP，持有文件的人可以读取其中的历史。请保存在私有目录。档案记录导出时的状态，原机后来发生的内容变更仅能由更新的档案带入。离线恢复不会令原机器下线。

![从一份合成档案恢复主体，并按会话查看资料](../../assets/screens/life-archive.png)

<a id="personality-continuation"></a>

### 换机后延续 Ethos5M 人格

在两台机器上使用相同的 alpha。不同 alpha 之间不保证档案或数据目录兼容。v1 和 v2 是本版的两种档案格式。

1. 在源机的「生命档案」勾选「附带 Ethos5M 延续信息」并下载。主体有合规观察可延续时得到 v2。默认不勾选或没有可用记录时得到 v1。
2. 在目标机选择文件恢复，原机可以离线。恢复结果会显示一条人格时间线及其涉及的会话数。按显示的目录启动恢复后的主体。此时 Ethos5M、外部模型和平台发送权均未自动启用。
3. 在「模型服务」为该 LifeId 重新[绑定外部模型](providers.zh-CN.md#switch-model)。如提示「比较后切换」，选择一个会话的获准资料进行比较。比较会单独调用所选服务，确认切换后所有会话共用该服务。
4. 打开「模型服务 → 持续人格 → 启用 Ethos5M」。在「档案中的人格状态」核对观察总数和模型指纹。使用匹配的 Ethos5M 和 E5 时，选择延续并点击「授权并启用」。**一次确认即可延续整个主体的跨会话轨迹**。使用公开版本时，首次启用可自动下载匹配文件。
5. 本机按账本顺序重放这些观察。每条观察使用原会话的元数据，检索也限定在原会话。重放不会把历史重新发送给语言模型或聊天平台。打开[八项状态读数](ethos.zh-CN.md#state-readout)查看结果。

若模型指纹不同，可以恢复原文件后重启，也可以选「从新状态开始（放弃此次延续）」。后者会放弃目标机器上该主体的整条待延续轨迹，原档案仍保留。

命令行在原有导出命令末尾追加选项。检查和恢复命令沿用上文。

```sh
./aionema-import life-export /path/to/data/life.db Aster-v2.lifebundle --with-personality
```

v2 在同一主体的档案中附加一份有序索引，包含获准观察的引用、模型绑定和校验摘要。已撤回、保密或被更正的旧观察不参与延续。延续后的私聊经历可能影响随后群聊中的情绪，私聊原文仍按来源和用途授权。模型权重、缓存、研究试验与发送凭据留在源机。两种档案都含私密历史，文件未加密。请仅在受信任的设备之间传递。不同机器的浮点结果可能略有差异。

## 在工作台预览

1. 打开「学习目录 → 从文件导入」并选择文件。网页单次接收 2 MiB 以内、至多 2,000 项的资料。较大的文件可用发行包中的本地命令。
2. 填写旧机器人名称，之后重导同一部署时沿用这个名称。逐个确认来源会话类型和恒宇目标会话。表达导出常缺少会话标识，此时由你辨认来源。不同私聊各自映射。未映射的条目可留待以后处理。
3. 展开「选择条目」调整此次范围。点击「预览导入结果」，恒宇会在目标账本的临时副本中执行一次完整回放。核对页列出目标、新增、仅存档、重复、冲突、撤下或待映射的记录。返回调整会使先前的确认失效。
4. 确认写入后，从结果打开目标会话的资料。查看条目可读到来源 ID 和文件 SHA-256。再次导入相同内容时保留同一个对象。本地规则引用旧档时会说明出处。该会话收到新消息后，回复下的「查看回答依据」展示这次决策仍可查阅的本会话资料，可定位到原消息。

![恒宇导入核对界面](../../assets/screens/import-review.png)

## 格式

以 MaiBot 1.4.9 的导出器和 WebUI 交换格式为参考。[固定版本](https://github.com/Mai-with-u/MaiBot/releases/tag/v1.4.9)

| 来源 | 可读取的内容 |
| --- | --- |
| 人设 JSON v1、含 JSON 代码块的文本 | 人设、行为、语言风格、群聊与私聊提示、备用风格和概率。 |
| 含人设的 `bot_config.toml` | 生效字段及保存的人设分开列出。其他配置区留在原文件中。 |
| 表达 JSON v1、黑话 JSON v1/v2 | 情境、风格、词条、释义及源状态。待判定的词条仅存档。明确的私聊来源只能映射到私聊。 |
| 知识级或完整级 `.amembundle` v1/v2 | 段落、实体、三元组，以及完整包中的情景、主张、人物画像和关联。v2 可含历史图片与描述。逐项校验文件和语义摘要。兼容向量列入清单，恒宇使用本地检索。 |
| WebUI 整机 ZIP v1 | 核对分项大小，读取其中的人设、语义包、已封存的 `data/MaiBot.db` 与有引用的图片。其他配置、插件和日志只登记清单。 |
| 已封存的实例目录（本地命令） | 读取主数据库、人设及受支持的图片引用。原消息、表达、黑话和人物各自保留来源。未知表名、不可识别载荷、缺图和范围歧义在预检中报告。 |

## 核实一条旧消息

管理员导入原始聊天后，打开目标会话的「学习目录 → 旧档核实」。缺少可靠收件记录的原文只保存在管理员档案中。资料搜索、聊天回答、模型输入和后台反思均排除这些原文。

1. 选择「待核实」，打开单条记录。对照发送者、来源实例、原记录 ID、原平台时间和文件指纹。原文与用于核对的来源保留在这个详情页。
2. 有依据确认旧主体收到该消息后，填写依据并选择「核实收件并允许引用」。恒宇登记管理员、时间、理由和版本。旧平台缺失的接收时间继续标为未知。被核实的是收件经过，正文中的看法和事实主张仍要分别判断。
3. 可在「已核实」中撤销并填写原因。本会话随后停止引用，相关待发动作、研究比较和依赖该条目的历史回答会失效。原件和审计在「已撤销」可查。已投递到外部聊天平台的副本遵循该平台的撤回机制。来源擦除另循独立治理入口，并清除派生物。

目录导入使用已停写并完成 SQLite checkpoint 的副本。非空 WAL 或回滚日志会阻止预检。已被人为单独复制、丢失日志的主文件无法证明其完整性。WebUI ZIP 和目录共用稳定的旧记录 ID。封存源和恒宇的目标数据目录分开保存。[可公开的合成备份](../../crates/aionema-migration/tests/fixtures/instance-v149.zip)

![已核实原始消息的管理员审计记录](../../assets/screens/receipt-review.png)

## 从命令行核对

在解压目录运行下列命令。Windows 使用 `aionema-import.exe`。输入文件和配置均留在本机。

```sh
./aionema-import inspect old.amembundle
./aionema-import inspect /path/to/sealed-maibot-instance
./aionema-import scopes /path/to/data/life.db
./aionema-import plan /path/to/data/life.db old.amembundle mapping.json
./aionema-import apply /path/to/data/life.db old.amembundle mapping.json RECEIPT
```

用本机输出填入 `life`、来源键及目标作用域，再把 `plan` 返回的 `impact.receipt` 填入最后一条命令。下面是「天文台」合成群的映射示例。

```json
{
  "life": "00000000-0000-4000-8000-000000000001",
  "namespace": "observatory-old",
  "routes": {
    "chat/stream-observatory": {
      "source_audience": "group",
      "to": {"platform":"console","account":"local","audience":"group","conversation":"天文台","topic":null}
    }
  }
}
```

`only` 限定条目键及其所需来源，`exclude` 明确排除条目。来源不全的依赖会列入待处理清单。已核实的旧人物 ID 可以在该来源的 `actors` 中映射到恒宇说话者 ID。显示姓名仅供辨认。

要用人设创建一个新的主体，准备含 `name`、`source`、`grants` 的恒宇出生配置，在新数据目录内运行 `aionema-import init life.db birth.json`。命令返回新 LifeId。为 `persona-library` 设置目标，在映射中添加来自 `inspect` 的 `birth_persona` 条目键，执行同样的预览与确认。启动管理台后，群聊与私聊分别使用对应指导。向已有活跃主体导入人设只作为其档案。线上账号交接另行管理。

<a id="offline-continuity"></a>

## 让多份备份沿用同一身份

选择「离线延续」时，操作员为旧部署和旧主体各指定一个稳定标识，并记录自己判断来源相同的依据。第一次确认建立 LifeId，后续封存快照复用同一登记。已核实收件的旧消息归属于旧主体历史，独立导入的知识保留各自出处，收件不明的记录继续留在管理员档案。

先使用 `aionema-import inspect` 查看包含主数据库的封存 ZIP 或实例目录。准备仅本机操作员可访问的登记目录。在 Unix 上可执行 `mkdir -m 700 custody`，Windows 使用当前用户有专用访问权限的目录。将下面的声明保存为 `declaration.json`。水位是你根据来源记录填写的非负整数，同一来源的新内容应使用更高水位。

```json
{"deployment":"observatory","source_id":"receiver-a","operator":"local-admin","evidence":"核对封存清单里的账号与实例编号。","watermark":125}
```

为首次登记创建 `rooms.json`，包含 `name` 和本指南前述格式的 `routes`。键取自该次预检的实际来源，值写明来源受众及本机目标。可用 `only` 和 `exclude` 选取条目。首次预览会列出新授予的只读会话，正式 LifeId 在确认后生成。

```sh
./aionema-import continuity-plan ./custody ./sealed.zip declaration.json rooms.json
./aionema-import continuity-apply ./custody ./sealed.zip declaration.json rooms.json RECEIPT
```

把预览给出的 `receipt` 代入第二条命令，回执有效 15 分钟。换一份备份时复用登记目录、`deployment` 和 `source_id`，再核对新水位、文件指纹、映射和冲突。提交结果不明时重新预览即可查回已有 LifeId。重复确认相同输入不会再写一份。擦除标记仍然生效。

用返回的 `data_directory` 打开影子工作台。下列示例为此工作台选择独立端口：

```sh
AIONEMA_DATA="/path/from/data_directory" AIONEMA_LISTEN="127.0.0.1:8788" ./aionema serve
```

管理员登录后可按会话查看旧资料、登记人和依据、最新水位与校验值。影子账本始终处于暂存状态。真实平台账号的停写、最终增量和发送权限移交需要单独办理。[合成备份示例](../../crates/aionema-migration/tests/fixtures/instance-v149.zip)

![离线影子工作台](../../assets/screens/continuity.png)
