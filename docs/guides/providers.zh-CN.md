# 选择模型服务

[English](providers.en.md) · [文档首页](../README.md)

**每个 LifeId 共用一套配置和一条持续人格状态。** 首次绑定外部模型即覆盖该主体所有现有和未来的群聊、私聊及话题。模型切换、回退、解绑，以及学习与推荐设置、插件授权和 Ethos5M 启停都对整个主体生效。账号、会话和来源权限仍决定哪些原文、附件和资料可以使用。

绑定后，每个获准的日常普通回合都由外部大语言模型规划，决定是否参与并生成可能的回答。未点名的群消息也可能产生费用。调用失败时不使用本地话术代答。未绑定时，QQ、Telegram 和聊天桥接默认只接收普通消息并按设置在本机学习。源码查询、知识治理和[显式插件命令](plugins.zh-CN.md)由宿主处理。[人格与规划分工](ethos.zh-CN.md#live-personality)

用自己选择的模型重放 Aster 的星图群聊。回放只把合成群聊中的提问和同一作用域的证据交给所选服务，回复由模拟发送器接收。原有的两种策略固定回放无需凭据。

<a id="switch-model"></a>

<a id="parameters"></a>

## 调整模型与任务参数

选「模型服务 → 规划与回答 → 任务参数」，设置日常对话的温度、Top P、最大输出、思考力度和超时。视觉理解有独立的「任务参数」。文字向量和图片向量只设置超时。

点具体模型右侧的「参数」可单独覆盖任意一项。也可以在「添加服务」中展开「自定义模型参数」。每个字段优先使用模型值，留空时继承当前任务值。两处都留空时，最大输出为 1024 tokens，超时为 60 秒，其余项由服务决定。切换「参考任务」或「参考模型」可预览生效值及来源。清空单项或点「全部清空」，再保存即可恢复继承。仅调整参数时无需重输密钥。

例如，视觉任务使用温度 `0.45`、Top P `0.9`、最大输出 `2200`、思考力度 `low`。模型将温度改为 `0.2`、思考力度改为 `high` 后，仍沿用任务的 Top P 和最大输出。参数对该人格所有会话生效。已发出的调用使用发起时的参数。修改会影响测量结果时，需重新试测相关任务，或重新比较受影响的模型。

| 设置 | 范围和使用方式 |
| --- | --- |
| 温度 | 0–2，较低值通常让输出更集中 |
| Top P | 0–1，限制采样时考虑的累计概率范围 |
| 最大输出 | 1–131072 tokens，仍受模型与研究实验预算限制 |
| 思考力度 | 按模型和协议选择，兼容网关可手填级别 |
| 超时 | 1–600 秒 |

恒宇显示实际提交的参数。供应商可能对特定模型或思考模式限制采样设置。例如 [DeepSeek 思考模式](https://api-docs.deepseek.com/guides/thinking_mode/)会忽略温度。详见 [OpenAI 推理](https://developers.openai.com/api/docs/guides/reasoning/)、[Gemini 思考](https://ai.google.dev/gemini-api/docs/thinking) 和 [Qwen 兼容接口](https://www.alibabacloud.com/help/en/model-studio/qwen-api-via-openai-chat-completions)。

<a id="task-models"></a>

## 为识图和检索选择模型

在「模型服务 → 添加服务」中保存模型 ID、接口根地址和凭据。用不同名称区分服务。在「模型分工」中为每项任务选择服务并点「试测」。核对预览、返回模型、耗时、用量和向量维数，再点「应用」。试测会向所选服务发送合成样本，按服务商规则计费。

| 任务 | 试测样本 | 支持的接口 |
| --- | --- | --- |
| 视觉理解 | 128 × 128 蓝底红圆 PNG | OpenAI Responses、支持图像输入的 Chat Completions、Qwen、DeepSeek Flash 视觉模型、Gemini |
| 文字向量 | 英文短句 `A red circle on a blue square.` | OpenAI、兼容服务或 Qwen 的 `/embeddings`，Gemini `embedContent` |
| 图片向量 | 同一张 PNG | 支持 vLLM 多模态扩展的兼容服务，或 Gemini 的 `gemini-embedding-2` |

选择「OpenAI 兼容」时填服务根地址，例如 `http://127.0.0.1:8000/v1`。图片向量要求 `/embeddings` 接受含 `image_url` 的 `messages` 并返回 `data[0].embedding`。接口由所选模型的实际试测确认。[vLLM 文档](https://docs.vllm.ai/en/v0.13.0/serving/openai_compatible_server/) · [Gemini 嵌入](https://ai.google.dev/gemini-api/docs/embeddings)

三个任务按人格独立保存。试测失败时保留先前的绑定。修改同名服务后须重新试测并应用。「停用」仅解除当前任务。这个版本提供配置与样本验证，日常消息和图片尚未进入这些任务。规划模型与 Ethos5M 的固定编码器保持原有配置。

## 切换主体的模型服务

1. 管理员登录后打开「模型服务」，保存现用和候选配置。首次绑定可以直接选「使用此服务」，也可以选「先模拟比较」。当前选中的会话只决定比较取样范围。切换取样会话不会改变主体的模型绑定。
2. 在候选服务旁选「比较后切换」。勾选本会话最多 32 条目录资料或倾向，编辑承诺、记忆、表达、拒绝边界这四项问题。可以保留空选集。「预览检查点与输入」冻结检查点，显示会交给模型的标签、内容、倾向分数和问题，预览调用数为零。
3. 核对后选「运行模拟」。每个外部服务最多调用四次，现用模型为本地规则时合计四次，两边都是外部服务时合计八次。每次输出上限为 256 个 token，配置的上限更低时沿用更低值。比较提示只使用预览中选定会话的资料和问题。所有会话继续使用原绑定，试验回复由模拟发送器接收。
4. 切换「比较场景」查看两边的回答、沉默、婉拒或替代提议。展开「查看输入与指纹」可核对 JSON 与 SHA-256，也可查看服务返回的模型 ID 和用量。点击「将主体模型切换到…」后，所有会话一起切换。比较取消、过期或来源变化时需要重新预览。已有请求的结果尚未确认时，重试会保留原记录。

比较绑定发起登录、取样会话、配置版本与资料版本，授权最长 15 分钟。回到原取样会话，可以通过「查看比较」重新打开已采用的结果。资料更正、撤回或擦除会影响相关报告的可用性。

![管理员逐项核对现用模型与候选模型对同一句黑话的回答](../../assets/screens/model-switch.png)

**回退与解绑。** 打开「主体模型切换记录」，选择上一次绑定，或用「恢复 v…」选中仍可使用的历史配置。回退会增加一个全局绑定版本，保留当前 LifeId、人格和消息。「解绑模型」会立即解除整个主体的外部绑定。重新保存正在使用的服务配置或密钥也会解除旧版本的绑定。绑定变化时，各会话尚未发送的旧回复会取消，旧请求返回的回答会丢弃。已发起的请求仍可能计费。

## 配置服务

在仓库根目录复制示例。将模型名换成账户已开通或本机已加载的模型 ID。示例用来说明接法，做实验时请记录实际模型。

```sh
cp docs/guides/providers.example.json providers.local.json
```

| 配置类型 | 服务根地址与请求 | 认证 |
| --- | --- | --- |
| `openai` | 在 `https://api.openai.com/v1` 下请求 `/responses`，发送 `store: false` | Bearer 密钥 |
| `deepseek` | 在 `https://api.deepseek.com` 下请求 `/chat/completions` | Bearer 密钥 |
| `qwen` | 填写百炼控制台中与工作空间、密钥地域一致的根地址，保留末尾的 `/compatible-mode/v1`。客户端追加 `/chat/completions`。 | Bearer 密钥 |
| `gemini` | 在 `https://generativelanguage.googleapis.com/v1beta` 下请求 `/models/{id}:generateContent` | `x-goog-api-key` 请求头 |
| `openai_compatible` | 在自定义 `base_url` 下请求 `/chat/completions`，也可接自托管服务 | 可选 Bearer 密钥 |

`api_key_env` 里填写本机**环境变量名**，变量值通过自己的终端或密钥管理器设置。每份配置只在选用时读取对应凭据。示例中的 `local` 对接无需密钥的本地服务。托管服务使用 HTTPS。填写根地址时保留版本号和租户路径，客户端会添加末尾的具体操作。兼容 Responses 的网关也可以选择 `openai`，并指定自己的 `base_url` 和密钥变量。

每份配置都可设置 `max_output_tokens`（默认每次 1024）、`timeout_seconds`（默认 60 秒）及可选的 `temperature`。使用固定采样设置的模型时省略温度。Chat Completions 默认通过 `max_tokens` 传递输出上限，若所选模型要求新字段，在配置中加入 `"chat_token_field": "max_completion_tokens"`。

若所选模型支持推理强度，可在配置中加入 `"reasoning": {"effort":"low"}`。Responses 直接携带该对象，兼容 Chat Completions 使用 `reasoning_effort`，Gemini 使用 `thinkingConfig.thinkingLevel`。决策元数据记录请求的档位，各模型可用档位以服务端为准。

按时限调度时，生成前会预留完整输入及最大输出的 token。Responses 与 Gemini 适配器使用相应服务的输入计数接口。Chat Completions 宿主可通过 `RequestTokenizer` 接入与实际模型及消息模板匹配的分词器。服务不能提供计数时，严格预算调度会报告这项缺口。手动回放与邀请实验使用各自明确的调用次数上限。

## 运行合成群聊

```sh
cargo run --locked -p aionema-research --bin aionema-replay -- --api providers.local.json openai
```

最后一个参数是配置名，可换成 `deepseek`、`qwen`、`gemini` 或 `local`。API 模式只跑一次按承诺提名的策略，最多发出四个请求，托管调用按所选服务计费。遇到第一个错误即结束本次运行。要复现固定基线，去掉 `aionema-replay` 后面的参数。

每次获采纳的决定都可查看 `detail.model_call`，其中记录配置名、运营商、请求和返回的模型名、提示模板、采样设置及服务报告的 token 用量。缺失的计数显示为 `null`。`Totals` 中的输入字节描述原生上下文。服务拒绝、输出截断和 HTTP 错误会以模型服务错误结束回放。主体自主选择的 `decline` 则是一次有效决定。

公开的 CLI 契约测试在本机 HTTP 服务上覆盖五种配置，核对路径、认证、作用域、用量、服务拒绝及超时。各账户的模型可用性和选择行为由实际服务决定。[可运行的契约测试](../../crates/aionema-research/tests/provider_cli.rs)

工作空间端点和模型列表请以各家控制台及文档为准。[OpenAI Responses](https://platform.openai.com/docs/api-reference/responses/create) · [DeepSeek API](https://api-docs.deepseek.com/) · [阿里云百炼](https://www.alibabacloud.com/help/en/model-studio/compatibility-of-openai-with-dashscope) · [Gemini generateContent](https://ai.google.dev/api/generate-content)
