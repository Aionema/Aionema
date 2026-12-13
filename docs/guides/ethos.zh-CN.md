# Ethos5M 可选人格推理

**每个 LifeId 只有一个持续人格。** 默认使用结构化人格。启用 Ethos5M 后，本机按账本顺序把所有会话的获准观察纳入同一条人格轨迹。外部大语言模型负责每轮日常规划和回答。首次启用时可自动下载权重和 E5 快照，也可以使用已有模型。训练由独立环境负责。

<a id="live-personality"></a>

## 为主体启用 Ethos5M

例如，Aster 刚在私聊中收到一条消息，接着又在群里收到邀请。私聊经历可能改变它面对邀请时的情绪。每条观察保留原会话的群聊或私聊、回复关系等元数据，记忆检索按原始会话分开。群聊请求会带上更新后的人格摘要，**不会因为共享人格而自动附带私聊原文**。外部模型根据获准上下文决定是否发言，也可以选择等待、婉拒、沉默或休息。

1. 使用[官方一键包或 Docker](deploy.zh-CN.md)启动恒宇，无需提前安装权重。源码构建请启用 `aionema-gateway/ethos5m`。
2. 打开「模型服务」，核对 LifeId，在「规划与回答」下[绑定外部模型](providers.zh-CN.md#switch-model)。绑定覆盖该主体所有现有和未来会话。**每条符合条件的普通消息都可能产生一次推理费用，包含未点名的群消息。**
3. 在「持续人格」点「启用 Ethos5M」。核对主体、外部模型、授权范围和费用，勾选确认后点「授权并启用」。一次授权即可覆盖全部会话。只有获准的日常管理员能操作，请先退出研究分支。
4. 在两个已获准的测试会话中各发一条新消息。回到「模型服务」，查看「累计获准观察」和「查看授权与版本」。两次观察会计入同一个总数。用同一数据目录重启后人格继续。切换或回退外部模型会同时改变所有会话的服务，后续摘要交给新绑定的模型。

![为同一 LifeId 的所有会话授权启用 Ethos5M](../../assets/screens/personality-consent.png)

<a id="state-readout"></a>

### 查看一条消息带来的变化

在「模型服务 → 持续人格」展开「查看状态读数」。从初态启用时，第一条合规观察与模型初态比较。以后点「刷新读数」，看到的是主体最新一条观察相对上一条的变化。相邻两条可以来自不同会话。读取和刷新都在本机进行，不会发言、追加观察或请求语言模型。

表格显示正向情绪、负向情绪、激活水平、压力、社交接近、社交回避、目标投入和疲劳。数值是模型内部的未校准信号。负数和大于 1 的值都有可能。请按同一维度比较，切勿换算成百分比或据此判断群成员的心理状态。

只有获准的日常管理员能查看主体读数，面板不显示消息原文。尚无合规观察或检查点已失效时，面板显示暂无读数。下一条符合条件的消息会基于仍获准的经历重建状态。

在研究模式中，可以从获准的检查点出发，比较同一条消息在四种干预下的状态变化。[运行分支对照](research.zh-CN.md#personality-study)

<a id="first-download"></a>

### 首次下载与离线复用

首次确认时，恒宇从 [Hugging Face 上的 Ethos5M](https://huggingface.co/Kohaku2580/ethos-5m-open-v0.1.0/tree/edb7cfde1347b871c88051fb27b4a60f9914dbe8) 和 [原作者的 multilingual-e5-small](https://huggingface.co/intfloat/multilingual-e5-small/tree/614241f622f53c4eeff9890bdc4f31cfecc418b3) 获取两个固定版本。23 个运行文件共约 **490.6 MiB**，以 E5 编码器为主。无需 Hugging Face 账号、访问令牌、Python 或 GPU。Ethos5M 权重按 AGPL-3.0-only 发布，E5 单独从原仓库获取。

- 仅浏览模型服务、打开确认框或在提交前取消，都不会下载。点「授权并启用」后可查看字节进度。收起进度框时任务仍会继续。完成时再次核验登录、LifeId、人格设置和模型绑定版本。若期间退出登录、更换模型或暂停主体，请回到「模型服务」重新核对，已下载的文件可继续使用。
- 缓存位于恒宇数据目录的 `models/ethos-5m-open-v0.1.0-edb7cfde1347b871c88051fb27b4a60f9914dbe8/`。同一部署只安装一份。重启时从磁盘校验和加载，无需再连接 Hugging Face。日常规划仍需访问所选的语言模型。
- 失败时检查网络和可用空间后重试。完整且校验通过的文件可复用，未完成的单个文件重新获取。所有文件通过长度、SHA-256 和实际加载检查后，安装结果才会生效。停用 Ethos5M 会保留本机模型文件。
- 已手动配置 `AIONEMA_ETHOS_BUNDLE` 或 `AIONEMA_ETHOS_E5` 的部署优先使用指定目录。自动安装不会替换它们。只安装了预编码核心时，仍可使用预编码探针。原训练导出和公开包的清单与验证材料不同；如需更换已授权的资产版本，请先明确停用，切换路径并重启，再从新状态启用。

要在已经完成下载的部署上做离线检查，将 `MODEL_DIR` 设为上述版本目录，运行以下命令。

```sh
./aionema-ethos verify-vectors "$MODEL_DIR/ethos"
./aionema-ethos verify-text "$MODEL_DIR/ethos" "$MODEL_DIR/e5"
```

公开包使用全新合成样本。第一条核对 5 组 92,445 个输出，第二条核对 7 组 123 个 token ID 及 6,272 个数值。

### 数据与权限

- 普通启用从该主体所有会话中新收到的合规观察开始。从 v2 档案恢复后，可一次授权[延续同一主体的跨会话轨迹](import.zh-CN.md#personality-continuation)。聊天原文、学习资料和跨会话知识分别遵循来源与用途授权。
- 本机用冻结的编码器、记忆投影和 GRU 更新状态。对外增加的 `personality` 字段只包含后端名称、八项情感相关读数及各自变化量。这些读数是未经校准的参考信号。外部模型仍接收正常会话上下文。隐藏张量、快权重和神经行动排名保留在本机。
- 外部模型通过一次结构化请求同时完成规划和可能的回答。模型停用、配置失效或服务请求失败时，线上会话不会用本机规则代答。已经领取的请求即使连接中断也不会自动重试。绑定后只对新的合规输入继续处理。来源查询和授权控制指令由宿主处理。
- 「解绑模型」会暂停该主体所有会话的外部规划，保留已有的人格状态。「停用 Ethos5M」会让所有会话改用结构化人格，已绑定的外部模型仍负责规划和回答。再次启用从新状态开始。撤回、更正、保密或擦除使相应的旧依据退出后续计算。删除本机资料不能撤回先前已发到服务商的请求。
- 持续状态的本机检查点和检索向量是敏感派生数据。缓存损坏、授权变化或版本不一致时，系统只用仍获准的来源重建。导出单个生命档案会排除本机人格授权和缓存，换机后需重新绑定并启用。停机备份整个数据目录时请按私有资料保管。

### 研究探针和日常聊天的区别

研究探针可离线比较注意力、候选分数和前文检索。日常路径不使用神经注意力阈值筛选消息，GRU 不决定发言，也不代写回答。管理员本机演示和独立生命分支的模拟对话不会消耗外部模型费用，除非为普通会话明确绑定外部服务。

## 检查本地模型

解压恒宇发行包。Windows 使用 `aionema-ethos.exe`。从源码构建命令为 `cargo build --release --locked -p aionema-research --features ethos5m --bin aionema-ethos`。

```sh
./aionema-ethos describe
./aionema-ethos inspect /path/to/ethos-bundle
./aionema-ethos example > observation.json
./aionema-ethos replay /path/to/ethos-bundle observation.json --save state-1.json
```

`describe` 可在没有权重时查看形状和参数量。`inspect` 从本地 `manifest.json` 核对架构、三项 schema、状态形状及资产 SHA-256，读取 `model.safetensors` 的 46 个具名 FP32 张量。使用对应发布者提供的真实指纹。运行时对损坏、错版和非有限参数报错。程序与模型分开分发，以下手动命令也适用于已有的本机模型。

## 使用训练环境导出的权重

把发布者提供的压缩包解压到独立目录，以下路径应直接包含 `manifest.json` 和 `model.safetensors`。保留包内的 `model_config.json`、实际记忆投影与参考向量。恒宇读取清单锁定的推理参数，包括半衰期、更新门上限、快权重学习率、范数上界、归一化参数和候选评分尺度。用 `inspect` 的 `operators` 字段核对生效的推理参数。例如，首份训练导出包的 `plasticity.eta` 为 0.15，命令行输出的 0.15000000596046448 是该值的 FP32 表示。较早的纯张量包沿用最初的参考参数。新权重或运算参数的检查点需使用匹配的模型绑定。

```sh
./aionema-ethos inspect ./ethos-5m-open-v0.1.0
./aionema-ethos verify-vectors ./ethos-5m-open-v0.1.0
AIONEMA_ETHOS_BUNDLE=./ethos-5m-open-v0.1.0 ./aionema serve
```

`verify-vectors` 用导出包中已登记的 `examples/synthetic_golden_vectors.safetensors` 运行纯数值检查，逐项比对五个状态、读出及六个预测头。每项允许误差为 `1e-5 + 1e-4 × |参考值|`。该入口使用导出器给出的原始数值，授权研究回放仍单独检查事件、候选掩码及身份写入依据。

<a id="raw-text"></a>

## 用原文回放一次对话

自动安装后可以直接用版本目录下的 `ethos/` 和 `e5/` 替换下方路径。手动安装时，准备两个独立的本机目录。第一个是 Ethos5M 权重包，第二个是与它配套的 E5 交接包。发布程序包含原生 Rust 编码器，推理不需要 Python、GPU、远程模型服务或联网下载。

| 目录 | 核对内容 |
| --- | --- |
| `ethos-5m-open-v0.1.0/` | `manifest.json`、模型配置、权重、初态、特征及行动定义、记忆投影与其余清单文件 |
| `ethos5m-e5-handoff/` | `inventory.json`、展开为普通文件的 `e5-snapshot/`、`retriever/` 及 `reference/` |

此版本支持 `intfloat/multilingual-e5-small` 快照 `614241f622f53c4eeff9890bdc4f31cfecc418b3`。保留原始清单中的 `pinned-on-download`。恒宇通过第二份清单核对版本、文件大小与 SHA-256，并检查两个包中的特征定义、训练配置和记忆投影一致。程序只读取交接资料，不运行包内脚本。加载编码器需要为约 471 MB 的 FP32 权重和分词器等工作数据预留额外内存。

在解压后的程序目录中执行。Windows 把 `./aionema-ethos` 换为 `.\aionema-ethos.exe`，并用 UTF-8 保存 JSON。

```sh
./aionema-ethos verify-text-assets ./ethos-5m-open-v0.1.0 ./ethos5m-e5-handoff
./aionema-ethos verify-text ./ethos-5m-open-v0.1.0 ./ethos5m-e5-handoff
./aionema-ethos example-text > text-demo.json
./aionema-ethos replay-text ./ethos-5m-open-v0.1.0 ./ethos5m-e5-handoff text-demo.json
```

第一条加载并核对两个包，第二条用随包 7 组 CPU 参考逐项核对 token、384 维语义和 512 维事件输入。后两条生成并回放一个交班情景。查看 `retrieval[1].selected`，第二帧应该只引用第一帧。将第一个事件的 `remember` 改为 `false` 再运行，第二帧应没有可召回条目。比较 `ranks` 中的首选索引和分差，`heads.scores` 是最后一帧的候选分数。候选顺序与输入一致，动作类型 0、1、2 分别代表忽略、等待、回复。

- 每次请求限定一个生命、会话和研究分支，从新状态开始。事件的 `sequence` 从 1 递增，`id` 不能重复。`dt_seconds` 是与前一帧相隔的非负秒数。可见的 `metadata` 由调用方提供，未知值留空。
- `remember` 默认关闭。只有本次请求中明确允许的、更早的非空活跃事件能被后续事件检索。当前行、空闲帧和候选文本不会加入当前帧的记忆。候选的 `valid: false` 会阻止该项入选。
- 每种文本先去掉首尾空白，按 768 字符窗口、512 字符步长分块。各块添加 `query: ` 前缀，最多 256 个 token，包含特殊 token。对有效位置求均值并归一化，多块再取归一化均值。历史不超过四条时直接取均值。超过四条时，优先使用相对历史均值的中心化余弦选出四条，退化时回退到原始余弦或均值。同分优先较早序号。
- 命令行单次最多 128 个事件、32 个候选、每段 16 KiB、文本合计 64 KiB。需要复核输入时追加 `--include-features`。其中的向量属于实验数据，请在本机保管。结果包含编码器绑定和检查点摘要，原文模式不跨请求续接。

### 在管理台试验

```sh
AIONEMA_ETHOS_BUNDLE=./ethos-5m-open-v0.1.0 AIONEMA_ETHOS_E5=./ethos5m-e5-handoff ./aionema serve
```

选择已有学习条目的会话。首次安装时，可以先在本机会话发一句「云钟是指值班结束的信号」，再到「学习目录」确认词条已生成。研究分支需要一个有效的目录条目作为依据，探针输入在下一步单独填写。

用管理员账号进入「学习目录」→「开启研究模式」，建立研究分支，打开「Ethos-5M 探针」。选「合成原文」→「填入示例」，可改写对话和回复候选。点「运行本地推理」后按帧查看排名和来源。网页每行代表一次观察，最多 8 行。文本按 UTF-8 字节计，每段不超过 1 KiB，总计不超过 8 KiB。样例只在本次授权请求内使用，不读取日常聊天历史，不向平台投递，也不写入日常人格或学习目录。关闭研究会话会使在途结果失效。

![合成原文的逐帧排名与检索来源](../../assets/screens/ethos-text.png)

做一次对照。保持两行合成对话与候选不变，先允许检索前文，记下第二帧的来源和排名。再关闭「允许检索前文」重跑。第一帧不受开关影响，第二帧应不再引用第一帧。分数可能改变，首选也可能保持不变。

仅配置 `AIONEMA_ETHOS_BUNDLE` 时仍提供预编码探针。E5 交接包缺件或版本不一致时，先检查上面的双目录校验命令，再更正本机路径或还原原始文件。

## 预编码回放与恢复

示例是一次合成观察，包含当前作用域及两个候选。事件输入为 512 维，依次为 384 维语义向量、32 项元数据、32 项可用掩码及 64 维获准记忆读出。候选为 416 维，包含语义向量和行动元数据，每步支持最多 32 项。`candidates[].valid` 由调用方按权限设置，模型输出评分及预测。研究入口不会执行发送、工具调用或主线人格写入。

输出包含最后的状态、读出、候选分数、辅助头和各步首选。首选索引对应输入候选顺序。每条离线实验轨迹的 `f/a/p/i/P` 五项张量合计 68 KiB，检查点还保存版本、绑定与事件链。恢复时使用同一 LifeId、会话、分支和模型资产。以递增序号提交下一次实验事件。相同末帧重投不会重复更新，idle 只作时间衰减，padding 保留生命时间与状态。

```sh
./aionema-ethos replay /path/to/ethos-bundle next-observation.json --resume state-1.json --save state-2.json
```

`--save` 将结果原子写入新文件。动态检查点可能包含个体经历形成的状态，应在有权的本地目录保管。该检查点供神经回放使用，整套生命账本及其发送授权有独立的治理流程。

## 语义与记忆输入

预编码调用方需使用发布者固定的编码器、分词规则、特征 schema 和检索版本。历史身份、未来结果和训练标签留在输入之外。有 `memory_projection.safetensors` 时，可将至多四条已授权历史语义向量按实际的 384×64 投影转换，空集得到 64 个零。输入文件格式为 `{"vectors":[]}` 或含 384 维向量的数组。

```sh
./aionema-ethos project /path/to/ethos-bundle memories.json
./aionema-ethos verify-text-assets /path/to/ethos-bundle
```

第二条命令检查 manifest 中的 `encoder` 和 `text_assets` 声明及本地资产。单目录检查适用于已将文本文件写入自身清单的模型。独立 E5 交接包请使用上面的双目录命令。

## 管理台预编码探针

启动服务前将 `AIONEMA_ETHOS_BUNDLE` 指向部署者核验的本地模型目录。官方包已含可选推理能力。从源码构建网关时启用 `aionema-gateway/ethos5m`。管理员打开指定会话的研究分支后，可在 Ethos5M 探针中提交合成预编码样本，查看候选排名和状态指纹。网关限制样本大小、步数和并发，并在返回前复核分支授权。未配置权重时仍可正常聊天。权重升级后使用新分支重新比较。

在对话框里先下载合成预编码样本，再选择文件并点击运行。探针接收 `events` 和可选的 `candidates`，一次回放 1–8 帧，请求大小上限 256 KiB。网关从当前研究会话取得 LifeId、会话和分支绑定。网页探针始终锁住身份写入门。

### Docker Compose 手动挂载

只使用预编码时，移除下面的 `AIONEMA_ETHOS_E5` 环境变量和对应的只读挂载。

使用 Docker Compose 时，可将下面内容保存为 `compose.ethos.yaml`，填入本机模型路径，以 `docker compose -f compose.yaml -f compose.ethos.yaml up --build -d` 启动。

```yaml
services:
  aionema:
    environment:
      AIONEMA_ETHOS_BUNDLE: /models/ethos
      AIONEMA_ETHOS_E5: /models/e5
    volumes:
      - /path/to/ethos-bundle:/models/ethos:ro
      - /path/to/ethos5m-e5-handoff:/models/e5:ro
```

![使用合成权重的 Ethos5M 研究分支候选排名](../../assets/screens/ethos-probe.png)

## 阶段证据

确定性合成权重的数值测试覆盖 PyTorch CPU 单步与千帧序列、idle、padding、P 范数投影、候选掩码、读写检查点和记忆投影。首份训练导出包已通过五组配套参考向量的逐值核对。另用原始训练机交接包和实际 E5 快照核对了 7 个中英文合成样例的 154 个 token ID 及 6,272 个数值。CPU FP32 数值测试覆盖编码和检索，日常聊天质量另行评估。
