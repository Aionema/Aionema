# 从一次选择到对照实验

[English](research.en.md) · [研究与开发](../README.md)

先用固定输出核对事件、证据和回执，再用新的模型推理测量行为差异。以下命令在仓库根目录执行，需要 Rust 1.85+、C 编译器和锁文件中的依赖。路径示例采用 POSIX shell。将尖括号内的内容连同括号一起替换，输出文件请用新路径。

## 1. 回放星图实验

```sh
cargo fetch --locked
cargo run --offline --locked -p aionema-research --bin aionema-replay
```

[星图样本 v1](../../crates/aionema-research/src/star_chart.rs) 包含出生资料、原生事件、环境动作和固定模型输出。SHA-256 为 `08d41c7b8d7fd50fb1ee5601afc836e145da2478940930708281154b0ef7195a`。每次出生分配新的 `LifeId`。复跑时对齐事件 ID、阶段、证据和计数。

| 策略 | 提名 | 过滤 | 模型调用 | 输入字节 | 拒绝 | 沉默 | 过期 | 送达 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `MentionsOnly` | 3 | 1 | 3 | 955 | 1 | 1 | 1 | 0 |
| `Relevant` | 4 | 0 | 4 | 1,552 | 1 | 1 | 1 | 1 |

沿着三个事件读输出。

1. `chart-question` 没有点名。`MentionsOnly` 在 `gated` 停止。`Relevant` 将问题交给模型，`decision` 引用 `correction`，随后得到 `mock/chart-question`。同键的私有约定 `private-promise` 留在原作用域。
2. `timing` 已产生候选回答。另一个人先作答，`already-answered` 使机会过期。统计送达时以回执为准。
3. `lost` 仅出现在 `Environment only`。环境知道事件未投递，主体没有相应观察。它与 `quiet` 的主动沉默、`sing` 的拒绝分别计数。

`Relevant` 多一次固定模型调用，多送达一次，序列化上下文多 597 字节。这个差值反映提名策略对处理路径的影响。

## 2. 从两个时间点查询同一事实

```sh
cargo run --offline --locked -p aionema-research --bin aionema-ledger -- birth study.db
cargo run --offline --locked -p aionema-research --bin aionema-ledger -- inspect study.db
```

首次运行用不存在的 `study.db`。两次输出应有相同的 `LifeId` 和修订号 5。把事实生效时间固定在 2，记录时间取 3 时看到红图 `promise`，取 5 时看到蓝图 `correction`。据此检查后来收到的更正是否泄漏到早先的查询。[账本测试](../../crates/aionema-research/src/ledger_tests.rs)

## 3. 分开经历与态度的影响

```sh
cargo run --offline --locked -p aionema-research --bin aionema-study -- --dry-run
```

[演唱邀请](../../crates/aionema-research/src/bin/aionema-study.rs)从同一检查点生成五组输入。完整组 `full` 保留一次公开演唱受挫的经历及派生态度。`hide_experience` 与 `hide_attitude` 各遮蔽一项，`hide_both` 同时遮蔽，`hide_unrelated` 遮蔽等长的无关内容。

先查核 `fixture_sha256`、`checkpoint_revision`、`arms` 中的证据版本、输入长度和指纹。干跑不调用外部服务。正式采样时每组使用两种措辞，每种重复两次，共 20 次。报告每组四次观测、相对完整组的接受率差值与 Newcombe 95% 区间。用 `length_control` 对照实际输入 token 数。

### 用自己的模型重新采样

```sh
cp docs/guides/providers.example.json providers.local.json
```

编辑[配置副本](providers.example.json)。`reference` 和 `candidate` 是本地配置名。`model` 填实际模型 ID，`api_key_env` 填保存密钥的环境变量名。`base_url` 保留供应商给出的版本或租户路径。兼容接口无认证时去掉 `api_key_env`。首次请求前替换所用配置中的占位符。

| `provider` | 请求路径 | 配置要点 |
| --- | --- | --- |
| `openai` | `/responses` | 默认根地址 `https://api.openai.com/v1` |
| `openai_compatible` | `/chat/completions` | 提供兼容服务根地址 |
| `deepseek` | `/chat/completions` | 默认使用 DeepSeek 根地址 |
| `qwen` | `/chat/completions` | 填对应工作空间的 `…/compatible-mode/v1` |
| `gemini` | `/models/{id}:generateContent` | 使用 Gemini 密钥 |

下面两条命令分别运行一次 `Relevant` 回放（最多四次调用）和完整邀请实验（20 次）。模型服务会收到合成输入并可能收费，投递仍由模拟发送器处理。

```sh
cargo run --locked -p aionema-research --bin aionema-replay -- --api providers.local.json reference
cargo run --locked -p aionema-research --bin aionema-study -- --api providers.local.json reference > singing-report.json
```

按 `detail.model_call` 记录请求与返回模型、提示版本、采样参数和服务报告的用量。缺失计数保留为 `null`。单独统计超时、截断和服务错误，主体选择 `decline` 属于有效观测。

## 4. 在相同预算下比较策略

```sh
cargo run --locked -p aionema-research --bin aionema-attention
cargo run --locked -p aionema-research --bin aionema-reflect
```

- **注意与调度**。两档预算分别运行仅点名、逐批规划和有效承诺提名。逐组比较 `timely_decisions / labeled_opportunities`、`false_per_thousand`、`delivered_replies` 和 `p95_latency_ms`。同话题的重复追问可合并，分母用标注机会数。
- **记忆巩固**。比较最近两段与按来源和修订选择的摘录，核对原文引用。将反事实、想象、自传输出分别标注。追加 `-- --api providers.local.json reference` 会调用模型四次。

## 5. 比较两个独立观察者

```sh
cargo run --locked -p aionema-research --bin aionema-society -- --days 7 --seed 41
cargo run --locked -p aionema-research --bin aionema-society -- --days 30 --seed 41
cargo run --locked -p aionema-research --features wasm-controller --bin aionema-society -- --check-wasm docs/guides/recall-policy.wasm
```

[双主体实验](../../crates/aionema-research/src/society/)为每个主体分配独立账本、授权和预算。有据送达要求内容符合当时有效的资料，决定引用指定证据，另一方确实写入观察。下表来自 `observatory-society-v1`、种子 41、源码 `67d2686` 的加速回放。参考模型按每个 UTF-8 字节一个 token 计量。

| 模拟天数 | 固定策略有据送达 / 机会 | 学习策略有据送达 / 机会 | 固定 token | 学习 token |
| ---: | ---: | ---: | ---: | ---: |
| 7 | 35 / 35 | 35 / 35 | 65,326 | 61,385 |
| 30 | 150 / 150 | 150 / 150 | 327,914 | 310,454 |

两种策略的 `unsupported_replies` 与 `private_inputs` 均为零。在此样本上，学习策略的计量输入更少。复核时同时记录 `fixture_sha256`、`stream_sha256`、预算及种子。实际经过时间用 `--soak "<Your New Run Directory>" --duration-seconds 604800 --cycle-seconds 21600` 另测，`--soak-status`、`--soak-resume`、`--soak-stop` 后接同一目录。

**自定义检索策略**。[WAT 示例](recall-policy.wat)与[编译模块](recall-policy.wasm)导出 `aionema_retrieve_v1(i32) -> i32`。低四位依次表示平台点名、话题、引用关系和媒体附件。返回 0 跳过、1 请求检索。宿主在新实例中分别计算 16 种输入，记录模块哈希，再核对授权与预算。

**跨模型比较**。先预览，再按需运行第二条命令。两个不同的绑定各接收四个合成场景，每次最多输出 256 tokens。

```sh
cargo run --locked -p aionema-research --bin aionema-society -- --continuity-plan
cargo run --locked -p aionema-research --bin aionema-society -- --compare-models providers.local.json reference candidate
```

## 6. 复核 Ethos5M 的状态转移

```sh
cargo build --locked -p aionema-research --bin aionema-ethos --features ethos5m
./target/debug/aionema-ethos describe
./target/debug/aionema-ethos example > observation.json
./target/debug/aionema-ethos example-text > text-demo.json
```

`describe` 列出 5,018,404 个参数及状态形状。快速状态、情感、慢层、身份和快权重矩阵 `f/a/p/i/P` 共用 68 KiB FP32 存储。`example` 给出预编码输入，`example-text` 给出原文输入。

准备[冻结权重](https://huggingface.co/Kohaku2580/ethos-5m-open-v0.1.0)和与其匹配的本地 E5 快照。下面的数值检验需要含参考向量的导出包。

```sh
BUNDLE="<Your Ethos5M Directory>"
E5="<Your E5 Directory>"
./target/debug/aionema-ethos inspect "$BUNDLE"
./target/debug/aionema-ethos verify-vectors "$BUNDLE"
./target/debug/aionema-ethos verify-text "$BUNDLE" "$E5"
./target/debug/aionema-ethos replay "$BUNDLE" observation.json --save state-1.json
./target/debug/aionema-ethos replay-text "$BUNDLE" "$E5" text-demo.json
```

记录权重与编码器指纹、观察顺序、候选顺序和状态哈希。恢复时使用同一主体、作用域、分支和模型，将下一条观察交给 `replay`，追加 `--resume state-1.json --save state-2.json`。状态差异描述一次转移，行为效应需另行采样。

### 复用本机 E5 做记忆检索

在 Beta RC.4 中启用 Ethos5M 后，打开「模型 → 分工 → 文字向量」，选择「本机 · Ethos5M」的 `intfloat/multilingual-e5-small`，试测并应用。在目标会话中授权文字语义记忆。图片描述的向量另按图文记忆授权处理。

记录模型版本、设备和索引构建范围。E5 使用 `query: ` 编码查询，使用 `passage: ` 编码待检索的消息与描述，每个向量有 384 维。切换向量模型或停用 Ethos5M 后，旧授权与相关索引会失效。重新授权后可预览并补建历史向量。

### 选择本机推理设备

在「模型 → 人格与记忆 → 本机推理设备」打开 GPU，选择后端并保存。设备检查会在所选后端计算一组合成矩阵。发送一条会触发本机模型的消息，再刷新查看实际使用的后端、计算次数和回退原因。默认使用 CPU。`AIONEMA_GPU` 仅提供首次偏好，已保存过设置的实例需要在面板里重新选择。设备不可用时，当前推理回退到 CPU。

GPU 用于本机模型的矩阵计算，包括 E5 文字向量和 MemoryRanker4M。启用反思或已有身份记录时，持续人格使用 CPU 编码和重放。外部 Planner、Replyer 和图片理解服务的设备由服务商管理。

| 设备 | 后端 | Docker 配置 |
| --- | --- | --- |
| NVIDIA，Linux x86_64 或 ARM64 SBSA | `cuda`，CUDA 12 或 13 与同代 cuBLAS | [CUDA](../../compose.cuda.yaml) |
| AMD，Linux x86_64 | `rocm`，ROCm 6 与 rocBLAS 4 或 ROCm 7 与 rocBLAS 5 | [ROCm](../../compose.rocm.yaml) |
| Intel，Linux x86_64 | `oneapi`，SYCL 和 Level Zero | [oneAPI](../../compose.oneapi.yaml) |
| Intel，Linux x86_64 | `opencl`，Intel OpenCL ICD | [Intel OpenCL](../../compose.intel.yaml) |
| 支持 Mesa Rusticl 的 Linux GPU | `opencl`，OpenCL 1.2 或以上 | [Mesa OpenCL](../../compose.opencl.yaml) |
| Mac 上的 Docker Desktop | `mps`，通过本机服务调用 Apple GPU | [MPS](../../compose.mps.yaml) |

直接运行原生程序时，macOS 使用系统 MPS，Windows x64 支持 CUDA。也可以在 Linux、Windows 和 macOS 上使用带有厂商运行库的 OpenCL。运行 `aionema gpu-probe auto` 检查可用设备，或将 `auto` 换为指定后端。若已经安装权重和 E5 快照，可以用 `aionema-ethos check-gpu auto "$BUNDLE" "$E5"` 检查一次本地文本编码。

#### Linux 容器

在 RC.4 源码根目录使用 Docker Compose 和 BuildKit 从源码构建。保留原来的 Compose 项目名和数据卷。宿主机负责内核驱动，镜像提供相应的计算库。NVIDIA 主机请先安装 [NVIDIA Container Toolkit](https://docs.nvidia.com/datacenter/cloud-native/container-toolkit/latest/install-guide.html)。[AMD 设备](https://rocm.docs.amd.com/projects/install-on-linux/en/latest/how-to/docker.html)需要 `/dev/kfd` 和渲染节点，Intel 和 Mesa 只需要相应的渲染节点。

将 `backend` 设成 `cuda`、`rocm`、`oneapi`、`intel` 或 `opencl`。多卡主机先设置 `AIONEMA_RENDER_NODE`。Mesa 默认启用 `iris,radeonsi`，可用 `AIONEMA_RUSTICL_ENABLE` 选择宿主 GPU 对应的 [Rusticl 驱动](https://docs.mesa3d.org/envvars.html#rusticl-environment-variables)。

```sh
backend=cuda
if [ "$backend" != cuda ]; then
  export AIONEMA_RENDER_NODE="${AIONEMA_RENDER_NODE:-/dev/dri/renderD128}"
  export AIONEMA_RENDER_GID="$(stat -c %g "$AIONEMA_RENDER_NODE")"
fi
if [ "$backend" = rocm ]; then
  export AIONEMA_KFD_GID="$(stat -c %g /dev/kfd)"
fi
docker compose -f compose.yaml -f "compose.$backend.yaml" up -d --build
docker compose -f compose.yaml -f "compose.$backend.yaml" exec aionema aionema gpu-probe
```

#### Mac 上的 Docker Desktop

RC.4 的 macOS 一键包包含桥接程序和两份 Compose 配置。完整解压后，在该目录的第一个终端运行 `sh ./mps-bridge.sh ./aionema`，第二个终端运行 `docker compose -f compose.release.yaml -f compose.mps.yaml up -d`。升级前先停用旧实例、备份数据，保留原 Compose 项目名和数据卷。以下为从源码构建的方式。

Linux 容器通过 [host.docker.internal](https://docs.docker.com/desktop/features/networking/networking-how-tos/) 连接 Mac 上的 [Metal Performance Shaders](https://developer.apple.com/documentation/metalperformanceshaders)。在 Mac 上运行下列命令，保留第一个终端。已有包含 `mps-bridge` 的同版原生程序时，可以直接把它的路径传给脚本。

```sh
cargo build --release --locked -p aionema-gateway --features ethos5m --bin aionema
sh packaging/mps-bridge.sh ./target/release/aionema
```

在第二个终端运行下列命令。首次启动脚本会生成双向 TLS 证书。容器只读挂载客户端证书目录。默认目录是 `$HOME/.aionema/mps`，服务只监听 Mac 回环地址的 17878 端口。如需更改，在两个终端设定相同的 `AIONEMA_MPS_HOME` 和 `AIONEMA_MPS_PORT`。

```sh
docker compose -f compose.yaml -f compose.mps.yaml up -d --build
docker compose -f compose.yaml -f compose.mps.yaml exec aionema aionema gpu-probe mps
```

设备检测应显示 `mps`、Mac 的设备名和非零 `gpu_ops`。若显示 `runtime_unavailable`，先检查 Mac 终端是否仍在运行，再检查端口、证书路径和 Docker Desktop 的文件共享权限。

### 复核身份变化

在「模型 → 人格与记忆」启用 Ethos5M，开启自主反思，再逐个授权来源。普通消息、巩固和排序的身份写入额度始终为零。每个 LifeId 共用一条人格时间线。后台仅在单个获准来源中核对新经历，至少需要 3 次独立选择、24 小时跨度和可核验的后续反馈。查看「更新记录」可以核对依据、未采纳原因、额度和实际位移。

未指定维护间隔时，已开启自主反思的主体每小时获得一次检查机会。设置 `AIONEMA_REFLECTION_INTERVAL_SECONDS=0` 暂停，设置正数同时开启普通巩固。冻结会保留已获准的历史。撤销后，下次获准推理会从有效前缀重建。导出生命档案时选择携带人格观察，恢复后确认延续，过去的更新按原顺序重放。新主机仍须单独授权未来的反思。

```sh
./target/debug/aionema-ethos identity-status life.db "$BUNDLE" "$E5"
```

这条只读命令显示版本、水位、状态、依赖摘要和六项可用性，顺序为 `f / a / p / i / z / affect+change`。新生或从未更新身份时，身份掩码为假。状态不可用或正在重建时，六项掩码都为假。工具不会输出张量或触发模型回复。

### 登录管理台与研究会话

首次用管理员令牌登录后须设置密码，完成后才能打开管理台。部署者账号是 `deployer`。升级前请保留自己的令牌。旧登录会话在升级后失效。

「WebUI 配置 → 修改登录密码」会注销该账号在所有设备上的登录并结束对应的检修授权。先保存正在研究的草稿，重新登录后再进入研究模式。变更密码不会修改生命档案和适配器密钥。

### 复核群聊中的一次规划

在「学习设置 → 群聊节奏」记录送审概率上下限、每批目标条数、最长等待、短读上下文和预览长度。默认概率为 60% 至 100%，每批目标 2 至 5 条，最多等待 800 毫秒。短读默认带上最近 3 条，单条最多 384 个字符。要让合成消息逐条进入完整规划，选择「逐条即时」并保存。此设置对同一主体的所有普通群聊生效。

在「聊天参与」核对每批的实际概率、是否采用前次建议、优先送审与抽样结果。未抽中的消息保留获准原文。合批时，先由外部 Planner 决定哪些条目需要完整规划。短读用量在首条记录上计一次。逐条展开调用详情，区分未送审、短读后倾听、完整规划后沉默、投递受限和投递成功。保持上下文、证据版本、来源授权与模型分工一致。检修系统提示词前记录原值，开发日志可能含获准的请求和返回原文。

Beta RC.4 支持在「对话设置 → 送审与合批」覆盖单个群的参数。记录会话实际生效的范围、每条消息的抽样结果和合批顺序。展开「查看过程」可区分记忆检索、联网搜索、回复和后台学习。一次搜索返回后，Planner 评估证据、决定是否追查，并按需交给 Replyer。宿主在本轮决定完成后记录 `STOP`。后台学习单独计量，发言需等送达确认后才进入学习。

### 复核规划轮数与用语计数

「学习设置」按人格保存。记录 `GET /api/learning-settings` 返回的 `settings.planning_round_limit`（默认 8，范围 1–32）与 `settings.interpretation_threshold`（默认 3，范围 1–100）。修改时向同一地址提交当前版本和设置。

一次群聊短读、一次完整规划、每次读取工具结果后的重新规划以及必回重试各占一轮。批次短读对每条进入后续规划的消息各占一轮，费用只记一次。上限为 1 时，已送审的批次跳过短读，优先围绕最近一条指向主体的消息做一次完整规划，否则使用批次末条。独立搜索次数和预算仍生效。明确的 `STOP` 立即结束。最后一轮已选定回复时，Replyer 可以撰写，之后本轮结束。若仍需下一轮，宿主不再执行下一个工具，在「查看过程」记录 `planning_round_limit`、已用轮数和 `STOP`。

黑话和表达方式按词条累计经模型识别且有原文依据的用例。重复处理、检索、人工编辑、后台推断都不增加次数。MaiBot 的已有计数随归档条目保留，导入本身不会调用模型。日常学习达到门槛后，后台任务从获准上下文中选择同一发言人最多 6 条相关旧用例，与当前消息一起推断。需要送达的回复先等待确认。权限、模型或词条版本发生变化时，旧任务的结果失效。模型可在证据不足时放弃推断。下一组用例达到门槛后再尝试。

学习目录列表与详情的 `usage_count` 表示累计用例数，`interpretation` 为最新的有效推断，尚未形成时为空。推断保留来源并产生新版本。调用记录中的 `language.review` 标识这一步，费用与规划、回复和基础学习分开。可在「研究模式 → 系统 Prompt → 学习与人格」修改「黑话释义与表达用法」。

### 记录提示词与图片理解预算

「研究模式 → 系统 Prompt」按 9 组提供 65 项模板。保存会影响同一主体的所有会话。对照前记录模板版本和改动，在「对话设置」确认「处理新消息」的状态。通过「日志 → 导出日志」按调用角色导出 JSON Lines 摘要。

「模型 → 分工 → 图片理解 → 输出 Token 上限」控制整次响应的预算，包括描述、图中文字和标签。留空时沿用模型设置，默认值为 1,024。点击对话中的图片或表情包可复核已保存的描述。

### 在同一检查点比较分支

研究分支保留原 `LifeId`，适合比较单项干预。独立子主体获得新的 `LifeId`，适合追踪分叉后各自积累的经历。比较父子轨迹时记录两个编号、分叉修订、人格起点、获准来源和后续事件序列。

**Beta RC.4（`0.1.0-beta.rc.4`）** 的「开启研究模式」授予当前来源的长期记忆检修权限。保存会立即修订真实记录，并使依赖旧版本的引用、索引和待投递结果失效。进行对照实验时使用「独立实验」，在独立测试账本中操作。

1. 以授权研究账号选择合成样本的作用域，在「学习 → 独立实验」填写 `<Your Experiment Name>`。保留检查点修订和证据版本。
2. 每次只修改一项记忆，记录原因，选择「保存到分支 → 预览分支」。核对处理组和对照组实际提供给模型的输入。预览在本机完成，「调用模型一次」会把获准输入发送给绑定的模型，结果使用模拟回执。
3. 对已有 Ethos5M 观察的样本，选择「人格干预」。固定输入、检索结果和时间差，分别清零快权重矩阵 `P`、冻结慢层写入、遮蔽情感层 `a` 或换入较早状态。记录干预值减对照值和两组状态哈希。每次从原检查点独立运行。
4. 退出独立实验，核对主线修订保持不变。「预览主线修订」属于另行确认的数据修复，会暂缓相关写入最多 60 秒。来源失效或版本冲突时重新取样。

[分支与修订实现](../../crates/aionema-runtime/src/store/editor.rs) · [人格干预入口](../../crates/aionema-gateway/src/web/ethos/intervention.rs)

### 在检查点复核记忆检索

Beta RC 的「学习 → 独立实验 → 检索检查」只读分支建立时的原始检查点。结果范围取分支授权、当前来源权限和有效记录版本的交集。分支草稿不进入检索。每次点击只运行一次本地查询，临时构建索引，不写入查询记录、不调用外部模型或发送器。

1. 记录检查点、证据版本和查询文字。用「读到第几条获准观察」选择观察序列的截止位置，范围是本会话仍可用的第 1 条至页面显示的上限。
2. 核对屏蔽经历与回顾、人物关联及人格信号的选项，分别记录图谱扩展和词项覆盖精排是否启用。人格信号只取分支明确获准的结构化倾向，未授权时保持屏蔽。
3. 点「检索一次」，检查候选的证据数量、版本、图路径、基础分、人格增量和最终分。「固定此候选」会限制下一次检索的候选集合。复查全量召回前取消全部固定。
4. 将「命中」「注入模型输入」「模型明确返回引用」分列记录。检索检查只覆盖第一项，后两项从对应回合的记录读取。评分差异本身无法估计回答质量的变化。

[只读检索实现](../../crates/aionema-runtime/src/store/recall/inspect.rs) · [检查器接口](../../crates/aionema-gateway/src/web/research/inspection.rs)

<a id="memory-ranker4m"></a>

### 用 MemoryRanker4M 选择记忆

在「模型 → 人格与记忆」选择「4M · 只读观察」或「4M · 应用」。第一次保存时，管理台显示下载量和校验值。确认后，程序从 [Hugging Face](https://huggingface.co/Kohaku2580/Aionema-MemoryRanker4M) 获取固定版本的安装包，核对清单、114 个张量、冻结模型指纹和参考向量。缺少 E5 和 Ethos5M 文件时会一并安装。结构化人格可保持原样，反思和身份更新仍须另行启用。

在对话的「回忆过程」中查看候选数、选中条目、停止和回退原因。观察模式仅在管理台显示预估结果。应用模式先保留确定事实、承诺和必要反证，再从剩余的获准候选中选择。零召回时外部模型仍然规划。该权重的个体增量只适用于已能读取全部六组状态的情形。切换主体的规划模型、重新绑定人格或替换权重后，请重新确认排序设置。

离线使用可直接在面板上传完整 `ranker4m.zip`。也可在主机上用下列命令校验并安装到新目录。将 `AIONEMA_RANKER4M_PACKAGE` 指向该目录，或将它指向原 ZIP，并设置 `AIONEMA_RANKER4M_SHA256`。手动配置路径时，程序保留主机上的文件。

```sh
./target/debug/aionema-ethos verify-ranker4m "$BUNDLE" "$E5" ranker4m.zip \
  3f1086aae24bae405ad6b3810e3a3a015c5c69f46b7ad3bad16f13fbd8eb85f2 \
  --install ./ranker4m-local
```

[工作站工具与离线数据协议](../../crates/aionema-research/python/ranker4m/)

## 7. 添加实验与核验结果

```sh
cargo test --locked -p aionema-research --test provider_cli
cargo test --locked -p aionema-research --features wasm-controller --test society_cli
cargo test --locked -p aionema-runtime --lib store::social::tests
```

在 [research](../../crates/aionema-research/src/) 增加可发布的合成样本，明确时钟、固定输出、环境侧未投递事件和预期回执。用[运行时](../../crates/aionema-runtime/src/)的正常入口运行。保留一份反例，例如同键不同作用域的证据或检查点之后的更正。

每份结果记录提交、锁文件、特性、样本哈希、种子、检查点、干预、分母、失败与成本。限制来源或撤销证据后，重新检查派生索引、摘要、缓存、分支和报告。私有原始数据与模型日志留在本地。
