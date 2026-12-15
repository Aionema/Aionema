# 复现星图基线实验

[English](research.en.md) · [文档首页](../README.md)

这个实验问的是，一句没有点名的邀请，能否在话题结束前抵达主体。两种注意策略接收同一组合成事件，共用受控时钟、事件顺序和每次模型调用的固定回答。主体只接收已投递且获得作用域授权的事件。

## 在管理台编辑研究分支

1. 用授权管理员身份登录，选择已有学习资料或图文索引的会话。进入「学习目录 → 开启研究模式」，填写实验名称。宿主冻结该作用域的检查点，研究权限绑定当前管理员登录会话，有效期 30 分钟。
2. 打开表达、黑话、表情包、人物画像或记忆，修改名称或内容，填写原因，再选择「保存到分支」。表情包可以替换图片，原生事实保持原查找键。详情里有来源消息、操作者与各版修订。
3. 选择「预览分支」查看组装后的模型输入。预览在本机完成。「调用模型一次」会把分支中获准的实验输入交给该 LifeId 绑定的外部模型，出站结果只产生模拟回执。退出研究会撤销分支写权限，日常聊天继续使用主线目录。
4. 需要把一项已保存的修订写入主线时，选择「预览主线修订」。系统暂缓该会话的相关写入，展示原内容与新内容。「取消并恢复写入」立即解除暂停，「提交到主线」在版本与 LifeId 核对通过后提交。预览最长有效 60 秒，退出研究会提前失效。若出现版本冲突，重新核对差异。主线保留 LifeId 与旧版历史。

![会话主线修订预览](../../assets/screens/research.png)

### 选择合适的分支

研究分支保留同一个 LifeId，在选定会话的检查点上对照资料或模拟输入，操作权限随研究会话到期。独立生命分支会给子主体分配新 LifeId。比较父子差异时，记录两个 LifeId、分叉修订、人格起点、来源版本、后续对话和撤销记录。[创建独立生命分支](chat.zh-CN.md#life-branches)

要让子主体延续父检查点，父主体完整的有效人格序列必须全部来自所选本机会话，并由创建者本人选中的获准条目完整覆盖。只要序列还含其他会话或他人提供的观察，就不能用部分资料代表父状态。使用「Ethos5M 初态」可以直接从模型初态起步。[选择人格起点](chat.zh-CN.md#branch-personality)

<a id="source-access"></a>

## 区分停收、只收和临时暂停

从空库创建同群不同话题的两条合成来源。保持同一人格与同一模型，在一个话题切换三种权限，对比另一个话题的收件、学习目录、模型请求及回执。单独暂停自动回复作为对照。

```sh
cargo test --locked -p aionema-runtime --features ethos5m --lib access::
cargo test --locked -p aionema-gateway --features ethos5m --test console -- sources:: disabled_onebot_source
```

只收时本机可学到表达，外部调用与投递不增加。暂停时仍有外部规划。停收时不取图片，旧回执与撤回仍有效。在途撤权并立即恢复后，旧结果仍应失效。严格调度的预留量、服务报告的 tokens 和已确认的投递分别核对。 [查看来源权限](chat.zh-CN.md#source-access)

<a id="participation"></a>

## 核验日常聊天节奏与回执

在 `0.1.0-alpha.25` 开发源码的仓库根目录运行合成测试。用例使用临时主体、回环模型和模拟平台凭据。

```sh
cargo test --locked -p aionema-runtime --lib store::participation::
cargo test --locked -p aionema-gateway --test console participation::
```

用「会话 → 发言记录」把原消息、规划选择和投递结果对应起来。限速或每日额度拦下的未点名消息应保留收件和外部规划次数，记录显示拦截原因。点名例外、群内跨话题共用额度、私聊独立间隔可从同一组回环用例对照。同一入站消息重投沿用原记录，模型和发送器各自的调用数保持不变。

对账时区分模型婉拒、平台拒收与回执未知。模型已经选了回复且宿主在投递前拦下时，记录标为「已拦下回复」。可信桥接可以在会话暂停后确认一项已经移交的动作，使同一条记录从待确认更新为已投递。核对今日用量时使用 UTC 日，另记服务未报告完整 token 用量的尝试。

验证写权限时，分别检查同一个 LifeId 的版本、已撤销的登录、活动研究分支和模型在途期间的设置变更。研究会话仍在使用对应授权时，切换到另一个会话也无法修改日常全局节奏。关闭研究模式并刷新后再修改。[管理台用法](chat.zh-CN.md#participation) · [HTTP 合成用例](../../crates/aionema-gateway/tests/participation/mod.rs)

<a id="catalog-filters"></a>

## 区分目录筛选、原文理解和新增学习

以下合成用例从 `alpha.25` 源码运行。网关用例需要可用的 Python 3.10 或更新版本，以实际启动[示例筛选器](plugins.zh-CN.md#catalog-filters)。

```sh
cargo test --locked --offline -p aionema-runtime --lib filter_projections
cargo test --locked --offline -p aionema-gateway --features ethos5m --test console plugins::filters
```

- 把同一个黑话条目加入整理结果。对比筛选器停用和启用时外部模型收到的 `chat.learned`、`consolidated`、`chat.history`。一次筛选同时移除前两处的同一版本，仍可看到获准的原话。研究分支修订提交后，下一轮使用新版本。
- 分别关闭自动学习和目录推荐，检查收件时与提交时的设置。虚构出处、超出范围和被关闭类别的模型提案不会交给筛选器。原文里明确说出的定义仍由本机按设置学习。
- 对照管理台的检索保留数、提案保留数、实际写入和投递结果。验证隐藏的表情不能凭历史摘要发出，重启不会丢失策略，擦除移除依赖该消息的学习条目。

<a id="maibot-rpc"></a>

## 验证兼容插件的通信与授权

在源码根目录用 Python 3.10 或更新版本执行本机实验。

```sh
python3 -B -S -m unittest discover -s crates/aionema-gateway/python
cargo test --locked --offline -p aionema-gateway --features ethos5m --lib web::plugins
```

[兼容桥](plugins.zh-CN.md#maibot-rpc)采用 [MaiBot 1.3.19 的帧格式](https://github.com/Mai-with-u/MaiBot/blob/c6429547af711555e3d4d1b8d04b413572cb616c/src/plugin_runtime/transport/base.py)和 [1.4.9 消息结构](https://github.com/Mai-with-u/MaiBot/blob/8bcdd666dc6e490b41cadf0dd31532882bdea623/src/plugin_runtime/protocol/envelope.py)中的共有字段。前四个字节为大端消息长度。数据限于字符串键、数值、布尔值、空值、列表和映射，图片使用 Base64。静态分析单独读取源码，无需执行插件。

对比 1.3 和 1.4 的注册声明、健康检查与实际命令。让命令依次读取历史、生成文本，并验证另一个钩子独立拦截发送。再核对错误请求编号、重复键、非法长度、服务失败与未确认关停。结果只适用于已映射的组件和本地通信子集。

<a id="command-images"></a>

## 验证插件图片投递

在 `alpha.25` 源码根目录使用 Python 3.10 或更新版本，运行 `cargo test --locked --offline -p aionema-gateway --features ethos5m --test console -- plugins::images platforms::plugin_image`。

[折线图命令](plugins.zh-CN.md#command-images)用同一串数字生成 PNG。比较调试前后媒体库、管理台送达图片、另一来源的查询、表情目录和档案恢复副本。擦除命令后检查原会话已无法读取图片。重复向本机 OneBot 与 Telegram 端点提交同一入站事件，两个模拟平台各收到一次图片和说明。

<a id="plugin-history"></a>

## 检查插件回顾的取材范围

在 `alpha.25` 源码根目录运行以下本机用例。第二项需要 Python 3.10 或更新版本。

```sh
cargo test --locked --offline -p aionema-runtime --lib store::plugins::tests
cargo test --locked --offline -p aionema-gateway --features ethos5m --test console plugins::history
```

先在只收模式记下一条消息，开放收发后再记一条。只有第二条可用。让插件保存派生值，并用第二次命令读回。撤回原文后，检查存储清空、待发内容失效。对照 [Catch up](plugins.zh-CN.md#plugin-history) 的试运行、首次命令和重复收件。模拟模型应只收到本来源的问候与已送达回复。擦除问候后，回顾及其派生回复不再出现在时间线上。

<a id="model-service"></a>

## 核对显式命令的模型用量

在 `alpha.25` 源码根目录使用 Python 3.10 或更新版本，运行 `cargo test --locked --offline -p aionema-gateway --features ethos5m --test console plugins::generation`。样本使用临时主体、[Field note 命令](plugins.zh-CN.md#model-service)和本机模拟模型。

1. 先调试再发送同一事件两次，对照 OpenAI Responses、兼容 Chat Completions 和 Gemini。调试零请求，重复事件合计一次生成。发言记录分别显示插件生成和投递结果。
2. 在模拟模型响应前停用再启用插件。原调用仍计 16 个 token，旧结果被丢弃。对照明确要求保密的命令，后者没有模型请求。
3. 将每日总额设为 140。第一次预留输入 12 和最多输出 128，按实耗 16 结算。剩余 124 不足以支持同样的第二次生成。计数请求与生成分开核对。

<a id="planner-tools"></a>

## 分开核对工具选择和续答

在 `alpha.25` 源码目录运行下面的离线用例。网关用例需要本机有 Python 3.10 或更新版本才能实际执行插件。测试使用临时主体、真实 Python 进程和回环服务。

```sh
cargo test --locked --offline -p aionema-runtime --features ethos5m --lib store::tools::tests
cargo test --locked --offline -p aionema-gateway --features ethos5m --test console plugins::tools
```

1. 对照 OpenAI Responses、兼容 Chat Completions 和 Gemini。三种协议都使用恒宇的 JSON 规划约定。首轮 `chat.tools` 给出工具声明，模型用 `{"choice":"tool","tool":1,"arguments":{}}` 选择第一个零参工具。第二轮只带所选工具的 `chat.tool_result`，保留原始问题，不再提供工具清单。
2. 核对第一次请求、只读执行、第二次请求与最终选择。第二次可以沉默。工具结果和参数只在本轮中传递，宿主保存调用元数据与来源依赖。续答不接收模型提出的学习、知识或约定写入。对比不使用工具时的一次普通请求。
3. 严格调度先结算首轮，再按带实际结果的请求计算续答预留。合成样本首轮实耗 6，续答预留 17，整轮额度 23 可继续，22 会停止。两次请求分别占用当日与群调用额度。通过「发言记录」和「来源与用量」对照重复收件、执行失败、授权变更和撤回。模拟用例验证流程，真实模型能否正确选用工具需另测。[使用指南](plugins.zh-CN.md#planner-tools)

<a id="commitments"></a>

## 核验约定的时间和归属

在 `alpha.25` 源码版运行下方[主动发言用例](#initiative)。比较同一句话两项同时到期、其中一项改期、同名异账号、撤回原话和管理员取消。观察时间使用宿主时钟。普通规划请求里的 `chat.commitments` 仅包含本来源当前账号可更新的约定，定时规划只带本次选中的一项。

- 在同一次普通规划中，模型可提出最多 4 项变更。新增的 `item` 和时间短语 `when` 取自本条原文。更新按本轮列表从 1 起的序号指定。观察模型把任务和时间配错、只摘录部分日期、虚构事项、保留歧义时的差别。每个来源保留至多 64 条记录，每个账号同时最多 12 项可更新的约定。
- 对照常规和严格调度。在领取后、模型生成前撤权，核对计数请求和生成请求均被阻止。再对照生成后、投递前取消。区分主动额度、真实模型调用和已确认送达。脚本模型能检验流程，识别准确率仍需真实模型另测。

<a id="initiative"></a>

## 复核主动发言的时机与依据

用本机合成对话对照两条轨迹。第一条从 `wait` 开始，重启后仍可针对同一条原话跟进。第二条从已确认的文字回复或 `silence` 开始，闲置后可以开场。两条轨迹的下一次规划都允许沉默。

```sh
cargo test --locked -p aionema-runtime --features ethos5m --lib initiative
cargo test --locked -p aionema-gateway --features ethos5m --test console initiative
```

核对 `question.kind.type = initiative`、原事件 `anchor`、`reason` 及截止时间。定时事件没有新成员原文，也不会新增 Ethos5M 观察。模型使用当前获准的人格状态。跟进只看引用话题，开场读取同一会话的近期可用发言。对照撤回、撤权、其他成员已回答、UTC 日界、双进程竞争和档案恢复。平台样本均使用本机模拟账号，不能据此推断真实群的打扰程度。 [主动发言设置](chat.zh-CN.md#initiative)

<a id="message-bursts"></a>

## 复核连续消息与投递

用固定时钟验证决策后等待、重启和提前领取，再用本机回环服务重叠提交三条消息。核对三次规划、前两条被拦下和最后一次交接。比较同名不同账号、不同论坛话题、点名状态或引用方向不同的情况。停用等待作为对照。

```sh
cargo test --locked -p aionema-runtime --lib participation::tests::burst
cargo test --locked -p aionema-gateway --test console burst_wait
```

[查看聊天设置](chat.zh-CN.md#message-bursts)

<a id="topic-clues"></a>

## 对照无引用续接与明确引用

在 `alpha.25` 源码版运行合成用例。回环模型按脚本选择候选，适合核验模型看到了什么、系统怎样处理选择。真实模型的判断准确率需要单独测量。

```sh
cargo test --locked -p aionema-runtime --features ethos5m --lib -- dialogue:: topic
cargo test --locked -p aionema-gateway --features ethos5m --test console threads::topics
```

- 在同一群插入 13 条无关消息，比较复用关键词、仅用代词和直接引用三种追问。核对同名不同账号、另一个话题、平台重投和签名撤回。记录规划次数、历史内容和[话题线索](chat.zh-CN.md#topic-clues)。
- 无引用时，宿主在同一来源最近 120 条可用发言中，每条取前 512 个字符做匹配。相邻汉字、英文词、账号续说和近期话题可提供最多 3 个候选，共用 12 条历史的上限。纯同义改写可能漏检。缺少线索时沿用近期上下文。
- 在同一次外部规划中，`chat.topic` 提供候选。响应顶层的 `topic` 可以用从 1 起的整数选择，用 `"new"` 表示换题或用 `"unclear"` 保留歧义。选择不会写成平台引用。另测撤回候选后重启，确认旧选择不再影响后续规划。

<a id="reply-threads"></a>

## 核验显式引用与话题上下文

在 `0.1.0-alpha.25` 开发源码运行以下用例。当前公开下载版本为 `0.1.0-alpha.24`。测试使用临时主体、回环模型和签名 OneBot 模拟事件。

```sh
cargo test --locked -p aionema-runtime --lib dialogue::
cargo test --locked -p aionema-gateway --test console threads::
```

外部模型收到的 `chat.referenced` 是直接引用。`chat.history` 最多 12 条，在插入无关讨论后仍应保有引用链的可用上文。核对完整 `event`、`from_subject` 和原发言者 `speaker`。同一事件可有成员原话与已确认投递的主体回复两种记录。相同显示名的成员仍有各自的发言者 ID。

`chat.thread.resolution` 为 `linked` 时引用链可用，`partial` 表示目标可用但上文有缺口，`unavailable` 表示目标不可用。`truncated` 标记超过历史上限。维护者也可通过管理员会话请求 `GET /api/rooms/{room}/thread?event=<event>&from_subject=<true|false>`，核对锚点和最多 50 条话题记录。

用例复核跨会话、未知、待确认或已经擦除的目标被拒。同一请求重投沿用原记录，修改引用后复用原消息编号会冲突。签名 OneBot 撤回后的新消息仍可收件，外部上下文排除已撤回原文。[HTTP 合成用例](../../crates/aionema-gateway/tests/threads/mod.rs)

<a id="visual-memory"></a>

## 复核图文回忆的来源和授权

在仓库根目录运行以下测试。管理台测试使用临时主体、合成图片和本机回环服务，分别模拟识图、文字向量、图片向量和规划。无需提供模型密钥或平台账号。

```sh
cargo test -p aionema-gateway --locked --test console visual::
cargo test -p aionema-runtime --locked --lib store::visual::
```

| 要核对的问题 | 可检查的结果 |
| --- | --- |
| 换个说法还能定位原图吗？ | 合成识图服务返回 `NORTH-417`。原图移出规划器的最近 12 条对话后，本地搜索 `rendezvous` 无匹配，聊天提问 `Which rendezvous venue?` 通过预设向量找回原始事件。核对规划输入的 `chat.pictures`、配文和回答依据中的事件 ID。 |
| 同图在两个群里会混用吗？ | 两个会话收到相同字节，图片摘要相同，识别记录、配文和事件各自独立。在另一会话用原事件 ID 查询应为空。 |
| 撤权和额度怎样影响结果？ | 识图请求发出后撤权，迟到结果不能写回。把每日上限降到已用次数以下，已有索引、关键词命中和当天用量仍保留。 |
| 原图撤回后，等待中的回复会怎样？ | OneBot v11 撤回通知会取消正在等识图结果的回合。运行时测试复核保密、更正、撤回，以及待发送回复的来源有效性。 |

这些样本预设了识别文本和向量，用来核对取证路径。评估真实模型时，单独记录服务版本、任务指纹、返回维数、调用计数、识别错误和检索命中。区分本轮规划实际收到的证据与之后才完成的索引。图文授权、重建任务与派生索引留在日常宿主。原生档案可携带符合条件的收件记录，恢复后需另行确认是否重建。[管理台测试](../../crates/aionema-gateway/tests/visual/mod.rs) · [账本测试](../../crates/aionema-runtime/src/store/visual/tests.rs) · [服务范围与等待时间](providers.zh-CN.md#visual-memory)

### 复核相似图片结果

在两个会话使用合成图片。第一个会话发送两次相同文件，配文各自不同，再发一张不同文件。第二个会话发送首个文件的副本。在第一个会话的首条记录点「查找相似图片」，或调用 `GET /api/rooms/{room}/pictures?similar=<event>` 核对事件 ID 与配文。本会话的重复文件标为 `same_file`，查询事件自身和另一会话的副本均应排除。

授权「图片相似检索」后，用预设向量分别覆盖余弦值 0.85 的阈值两侧。核对阈值以上不同文件的 `visual_similarity` 与 `similarity_milli`，确认查询期间供应商调用计数不变。单独停用图片检索后再次查询，同一文件结果、图片说明和文字向量仍保留。这个实验核对来源、阈值和授权。检索质量需要用已标注的图片对单独评估。

### 复核历史索引重建

在源码开发版 `0.1.0-alpha.24` 中运行定向合成用例。

```sh
cargo test -p aionema-gateway --locked --test console visual::rebuild::
```

- 授权前发送合成旧图，再从一个获准会话预览最近一张。确认预览、错误令牌和未确认请求均无模型调用。完成后核对本地检索、普通聊天回答依据中的原消息，以及重新预览显示的待补齐数量和调用上限均为零。
- 用两张仅需识图的旧图和一次每日额度触发等待。重启后提高额度并继续，核对已计次数保留，整批索引只在完成时可查。
- 暂扣本机视觉响应，取消后再放行。核对迟到结果未发布，重放先前的启动请求也无新调用。

这些用例核对授权、用量、发布时机和来源引用。识图准确率与真实检索质量需用独立样本评估。[历史重建操作](chat.zh-CN.md#visual-rebuild) · [HTTP 合成用例](../../crates/aionema-gateway/tests/visual/rebuild.rs)

<a id="visual-corrections"></a>

### 复核图文修订

在研究分支打开一张图片并保存修订后的图中文字。比较「主线历史」「分支历史」与「模拟预览」中的版本。预览只在本机读取所选来源及已保存的分支版本。确认「写入主线」前，日常搜索使用当前已发布的版本。[管理台操作](chat.zh-CN.md#visual-corrections)

```sh
cargo test -p aionema-gateway --locked --test console visual::corrections::
```

回环用例核对来源冻结、版本冲突与单独确认。确认后，检查新 OCR 的关键词命中、图片向量保留、旧文字向量清除，以及后续模型输入排除依赖旧版的回答。另核对同图来源的独立性，并验证取消预览、关闭分支或 OneBot 签名撤回后，确认凭证失效。[HTTP 合成用例](../../crates/aionema-gateway/tests/visual/corrections.rs)

<a id="personality-study"></a>

## 用同一条邀请比较两种人格状态

“大家准备周六去北坡看流星，你想一起来吗？” 如果让恒宇带着更早的人格状态再读一遍，哪些读数会改变？这个试验只比较本机 Ethos5M 的一步状态变化。它不调用语言模型，也不会把邀请发到会话。

1. 为测试主体[启用 Ethos5M](ethos.zh-CN.md#live-personality)。在打算研究的同一个会话中积累至少两条获准观察。日常消息由外部模型规划，可能产生费用。[日常状态面板](ethos.zh-CN.md#state-readout)显示该 LifeId 在所有会话中的累计观察数。
2. 在选定会话打开研究模式，命名并建立分支。选择「人格干预」，以这里显示的会话、检查点和观察数为准。对照只重放该会话在检查点内的获准观察，排除其他会话和检查点之后的新消息。
3. 选择「换入较早状态」，指定第 1 条观察之后的状态。点击「填入示例」，写明操作原因，勾选确认后运行。模拟消息限 1,024 个 UTF-8 字节，原因限 160 个字符。
4. 「变化」等于干预组减去对照组。展开「查看操作审计与回滚点」，重做时核对干预前状态、共用输入与对照组结果的 SHA-256。每次都从原检查点独立开始，上一轮干预不会叠加。

![同一个模拟邀请下的八项读数与差值](../../assets/screens/personality-study.png)

| 操作 | 模拟消息到达时改变什么 |
| --- | --- |
| 清零快权重矩阵 P | 清除先前的快权重，本步仍允许写入。 |
| 冻结慢层写入 | 本步慢层写入上限设为零，保留原值。 |
| 遮蔽情感层 a | 在这一步之前将情感层置零，其他层保持原值。 |
| 换入较早状态 | 使用指定观察之后的完整状态。序号从 1 开始，须早于最后一条。 |

两组使用同一条模拟邀请、所选会话的相同检索结果和零时间间隔。日常人格按账本顺序吸收所有会话的获准经历，因此本次隔离重放的读数可能与日常面板不同。读数未经校准，变化不能直接说明恒宇会接受或拒绝邀请。每个分支最多记录 32 次。记录保留操作人、原因、样本哈希、数值与状态哈希，模拟消息原文不落库。请勿在原因里复述私密内容。

退出研究后访问权失效，试验记录不随生命档案导出。来源撤回、保密或更正使观察前缀失效时，相关对照会清除。若授权或检查点已变化，重新进入日常模式核对后创建新分支。这些操作不会修改日常人格。

## 重跑与核对

在仓库根目录运行以下命令。构建需要 Rust 1.85 或更新版本，以及一个 C 编译器。首次取回已锁定的依赖，之后可离线执行。

```sh
cargo fetch --locked
cargo run --offline --locked -p aionema-research --bin aionema-replay
cargo test --offline --workspace --locked
```

星图合成样本 v1 的 SHA-256 为 `08d41c7b8d7fd50fb1ee5601afc836e145da2478940930708281154b0ef7195a`，涵盖出生资料、事件、环境动作和固定模型输出。每次出生分配新的 LifeId，同条件复跑时比较轨迹、证据 ID 和计数。[合成样本源码](../../crates/aionema-research/src/star_chart.rs)

| 策略 | 提名 | 门控过滤 | 模型调用 | 输入字节 | 拒绝 | 主动沉默 | 过期 | 模拟送达 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| MentionsOnly | 3 | 1 | 3 | 955 | 1 | 1 | 1 | 0 |
| Relevant | 4 | 0 | 4 | 1,552 | 1 | 1 | 1 | 1 |

输入字节按传给固定提供者的完整上下文序列化后计算。两次回放的环境侧都另有一条漏投记录。这里的过期来自群友抢先作答，原先排队的回复因此失效。

## 核验一次选择

1. 在 `Relevant` 的输出里找到 `chart-question` 对应的 `nominated` 和 `decision`。证据列表包含提问本身和 `correction`，后者是群内承诺的第二版。
2. 沿着 `receipt` 找到模拟回执 `mock/chart-question`。私聊约定用了相同的查找键，属于另一段会话。群聊决策的证据只包含群消息。
3. 沿着 `timing` 找到 `answered`。Aster 已经准备好回复，随后 `already-answered` 抵达，取消了这次发送。环境侧的 `lost` 代表一次漏投，在主体侧没有轨迹。
4. 比较两行 `Totals`。按承诺提名，多出的一次调用和一次送达都属于未点名的提问。本次固定输出对照测量注意与发送路径。研究记忆改变后模型会怎样选择，需要对变化后的上下文重新推理。

## 核验重启后的身份与记忆

```sh
cargo run --offline --locked -p aionema-research --bin aionema-ledger -- birth study.db
cargo run --offline --locked -p aionema-research --bin aionema-ledger -- inspect study.db
```

出生时使用新的文件名。两个进程应报告相同的 LifeId，版本均为 5。查询有效时间 2，在记录时间 3 可见红图承诺，在记录时间 5 可见蓝图更正。该版本也存有原生检查点。存储契约测试覆盖了早期检查点重开、两个实例竞争、慢模型返回过时结果、租约过期，以及发送中断后的对账。[存储契约测试](../../crates/aionema-research/src/ledger_tests.rs)

## 改变一段经历，再听一次回答

Aster 喜欢私下唱歌，曾在公开表演时被观众取笑。一条带证据的评价形成了对公开演唱的负面态度。样本还记录了它对自主选择表演时机的重视。评分范围为 −100 至 100，单条经历的贡献上限为正负 20 点。采纳评价前，宿主会检查证据与当前版本。

先查看同一检查点上的五个分支。此命令无需模型调用。

```sh
cargo run --locked -p aionema-research --bin aionema-study -- --dry-run
```

完整组保留所选状态，三个干预组分别遮蔽经历、派生态度或两者，等长对照组遮蔽一条无关记忆。JSON 计划列出两个邀请措辞的证据版本、遮蔽项、输入大小与指纹。私聊历史和本地溯源信息只在研究者侧可见。

用已配置的服务运行下列命令，五组各接受两种措辞，每个措辞独立采样两次，总计 20 次推理。发送器使用模拟回执。JSON 报告包含合成检查点、每次选择、模型身份、token 用量、回执、各组相对完整组的接受率差值及 Newcombe 95% 区间。用 `length_control` 核对服务实际返回的输入 token 数，每组结果对应这个模型在该样本上的四次观察。

```sh
cargo run --locked -p aionema-research --bin aionema-study -- --api providers.local.json openai > singing-report.json
```

## 在同一笔预算下比较群聊时机

```sh
cargo run --locked -p aionema-research --bin aionema-attention
```

对照使用两个群的同一条带标签合成事件流，分别测试仅点名、逐批 Planner、按有效承诺提名。同话题的追问合成一次机会。在两档每日在线预算下，三种策略各自共用相同的时限、持久存储、热索引、群级调用和未点名回复限额。本地参考 Planner 直接以序列化 UTF-8 字节为词元，整项对照无需托管模型。

先用 `timely_decisions` 和 `labeled_opportunities` 查看及时进入决策的比例，再看主动沉默、实际送达、每千条误插话和 P95 决策延迟。预算报告列出各会话保留的事件字节、热话题索引字节、在线用量与独立后台账本。检查点副本另有存储上限。存储报告还测量 SQLite 数据页、WAL 和研究记录的大小，实际文件字节随运行环境变化。

生命时钟分别记录墙钟、逻辑版本与有效实例租约见证的活动时间。休息、睡眠及暂停都会撤销发送租约。重启后离线间隔不计入活动时长。归档主体须先恢复到暂停状态，终结运行须核对 LifeId。

## 对获准证据运行反思

在日常会话的「学习目录 → 反思作业」里选择来源与类型，输入主题并加入队列。「本地规则运行」无需 API。「调用模型一次」使用主体绑定的外部服务，输入限于这项作业获准使用的资料。活跃或睡眠状态可运行作业，在途任务被取消或来源变化时，结果会被拒绝。暂停后不接纳新作业。

可用 `AIONEMA_REFLECTION_INTERVAL_SECONDS` 开启定期本地维护。每次唤醒最多处理一个会话，同一组来源版本只巩固一次，重启也不会重复生成。维护使用本地规则，主体暂停时停止作业。

以下命令在同一组合成证据上比较「最近两段」与按来源和修订优先的巩固策略，同时运行反事实、想象与自传作业。报告包含来源原话、输出层、作业耗时、输入输出字节和可取得的 token 用量。

```sh
cargo run --locked -p aionema-research --bin aionema-reflect
```

在命令末尾追加 `-- --api providers.local.json openai`，可用选定服务重新推理四次。普通召回可取用与当前来源完全一致的摘录；解释、假设、虚构和自传叙述分别标记。

部署机上的 `aionema erase-event ROOM_ID EVENT_ID LIFE_ID` 会永久擦除所选证据、受影响的事实历史、派生记录与检查点。请核对三个标识再执行。账本保留散列墓碑防止旧消息重投，并报告 SQLite WAL 清理状态。已导出的副本及外部备份须在相应存储端另行处理。

[接入自己的模型服务重新推理](providers.zh-CN.md)

## 复核社会关系与世界预测

运行 `cargo test --locked -p aionema-runtime store::social::tests` 验证消息更正、版本复核和跨会话擦除。运行 `cargo test --locked -p aionema-gateway --test console` 验证授权消息、模型实际收到的字段、严格同意、重启和多模态反馈。实验使用临时账本、本地模型服务和模拟平台投递。

「知识与关系」保留关系方向和平台、账号、成员编号。信任、亲近、熟悉度分别保存证据。当发言人承诺「我下一条发图」，可以用这位发言人接下来实际发来的图文检验预测。其他账号或成员发图不会产生验证结果。对外动作另有送达预测，平台确认后才将未知回执记作送达。管理员还可以基于某条观测，预测该成员下一条消息的类型。到期未收到对应观测，结果保持未知。

<a id="two-observers"></a>

## 两个观察者的长期实验

使用预览包内的 `aionema-society`，或运行 `cargo build --release --locked -p aionema-research --bin aionema-society --features wasm-controller`。每个条件下从空库创建两个同名主体，各有 LifeId、SQLite 账本、会话授权和每日预算。频道只传递获准的话语，对方写入观察后才产生送达回执。重启后可用这条观察核对丢失的回执。

```sh
aionema-society --days 7
aionema-society --days 30 --seed 41
aionema-society --wasm examples/recall-policy.wasm --days 7
aionema-society --continuity-plan
```

合成事件包括每周更正、群内传言、普通聊天入口中的私聊资料提问，以及对另一位主体所教用语的召回。单独的交班样本允许往返投递三次，随后关闭路径。监督训练使用另外三个房间的 18 条合成标签。逻辑回归依据四项可见特征和偏置决定是否请求长期记忆。宿主复核作用域与每次推理预算。固定对照始终请求获准的长期资料。

| 模拟时间，种子 41 | 固定策略，有据送达／机会 | 学习策略，有据送达／机会 | 参考 token，固定／学习 |
| --- | --- | --- | --- |
| 7 天 | 30／35 | 31／35 | 82,648／83,707 |
| 30 天 | 122／150 | 123／150 | 389,197／376,737 |

有据送达要求内容符合当时有效的合成资料、决定记录引用指定证据，且对方账本实际收到回答。两个 30 天条件下，均未记录无依据回答，计量输入中均未出现受保护的私聊标记。本地参考模型按每个 UTF-8 字节一个 token 计量。JSON 提供训练及事件流指纹、各主体预算、数据库与 WAL 字节数、轮末队列、局部延迟分位数及可取得的进程 RSS。切换种子可让两组以同样顺序重排独立机会。

**Wasm 检索建议。** 源码构建通过 `--features wasm-controller` 启用。导出函数为 `aionema_retrieve_v1(i32) -> i32`，低四位依次表示点名、话题、召回词和社交词。返回 0 跳过、1 请求检索。宿主在新实例中分别计算 16 种输入，每次限 10,000 个燃料单位、一页 64 KiB 内存和 16 个表元素。模块没有主机导入，在线判定使用生成的建议表并保留模块哈希。预览包示例位于 `examples/`，源码中位于 `docs/guides/`。[示例源码](recall-policy.wat) · [编译好的示例](recall-policy.wasm)

**跨模型对照。** `--continuity-plan` 先构造两条分支，全程本地运行。实网复验需在本机配置中选择两个不同的模型绑定，每次输出上限设为 256 或更低。下列命令对每个模型各发送四个合成场景，按场景交替先后次序。报告保存输入指纹、服务返回的模型 ID 和用量、各自选择、模拟回执及主线修订号。分别读取更正后的承诺、用语释义、自由表演选择及私聊标记。配置与原始结果留在本机。[模型配置](providers.zh-CN.md)

```sh
aionema-society --compare-models providers.local.json reference candidate
```

**真实经过时间。** `--days` 使用加速的实验时钟。测量机器上的实际运行时长时，为每次实验指定独立目录。7 天对应 604800 秒，30 天对应 2592000 秒，下面示例每 6 小时运行一轮合成会话。前台进程将周期、资源样本及两个 LifeId 写入本机。

```sh
aionema-society --soak study-week --duration-seconds 604800 --cycle-seconds 21600
aionema-society --soak-status study-week
aionema-society --soak-resume study-week
aionema-society --soak-stop study-week
```

可从第二个终端查看或停止。进程意外中断后，恢复命令重新打开原主体，核对未知回执，记录中断轮次和遗漏的运行窗口。显式停止会暂停两位主体并结束该次实验。报告列出实际测到的进程时间、最大采样间隔及完整窗口是否连续观测。上表仅报告加速回放结果。

在「模型服务」选择一个会话提供获准样本，再点「比较后切换」。更换取样会话只会更换实验资料。比较期间所有会话继续使用当前绑定。确认切换、回退或解绑会影响该 LifeId 的所有现有和未来会话，结果写入「主体模型切换记录」。[比较和切换模型](providers.zh-CN.md#switch-model)

通过文件导入进行对照时先保存源文件 SHA-256、来源命名空间、目标 LifeId、会话映射和预览回执。归档资料的依据类型是 `inherited`，导入事件与亲历消息分别计数。逐条原文、语义摘要和人物主张应分别报告。[离线回放与导入](import.zh-CN.md)

原始实例迁移请分别报告已有收件凭据、待管理员核实、已核实、已撤销及被擦除的条目。核实版本与旧平台所记时间是两个独立的量。受其影响的研究检查点和旧结果需要重新取样。

## 对照目录推荐与原始上下文

黑话学习和推荐开关按 LifeId 生效。两个群不能分别保存同一主体的不同开关值。要做对照，可在测试主体上固定输入，分别记录改动前后的设置版本、取样会话和模型输入。检查 `chat.learned` 的推荐条目，以及 `chat.history` 或当次引用里的获准原文。关闭推荐后，模型仍可能从原话理解词义。要研究擦除一段经历的效应，可在获准检查点分支里声明干预对象，并核对关联证据。[人格学习设置](chat.zh-CN.md#catalog-settings)

对照旧主体的多个封存快照时，记录来源登记键、LifeId、操作员声明水位、文件与逻辑快照指纹。只读影子中的有据旧消息沿用 `continued` 归属，外部资料继续标记为继承。影子不参与真实平台投递。[离线身份延续](import.zh-CN.md#offline-continuity)

用同一段合成交班对话试两次。第一次允许后续事件检索开头的约定，第二次关闭该事件的 `remember`。对照检索来源、各帧候选排名和分差，可能出现排名不变的结果。记录权重及文本绑定摘要、事件顺序和动作掩码。此实验不改写日常主体。[原文与预编码推理](ethos.zh-CN.md#raw-text)

生命档案保留日常主体及其获准的历史。复现实验时记录原始 LifeId、账本修订、档案摘要与恢复结果，并在目标账本新建研究会话。[单文件恢复](import.zh-CN.md#life-archive)
