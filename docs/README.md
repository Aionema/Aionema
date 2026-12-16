# 恒宇研究平台 · Aionema research platform

[中文实验指南](guides/research.zh-CN.md) · [Experiment guide in English](guides/research.en.md) · [项目首页 / Home](../README.md)

把模型和输入保持不变，先检查一次选择怎样产生。再从同一检查点分支，比较改变经历、态度或检索策略之后的结果。

Start with fixed inputs and inspect a single decision. Fork the same checkpoint to compare changes in experience, disposition or retrieval policy.

## 实验入口 · Experiments

| 研究问题 | Command | What to compare |
| --- | --- | --- |
| 更正何时生效 | `aionema-replay` · `aionema-ledger` | Evidence, decisions, receipts and two time axes |
| 经历和态度如何影响选择 | `aionema-study --dry-run` | Matched branches, masks and control inputs |
| 预算如何影响时机与召回 | `aionema-attention` · `aionema-reflect` | Opportunity coverage, citations, latency and cost |
| 两个主体如何相互学习 | `aionema-society --days 7 --seed 41` | Grounded deliveries and independent observations |
| 人格状态如何演化 | `aionema-ethos describe` | Frozen parameters, observations and checkpoints |

运行方式、依赖、样本指纹与指标解释见[中文指南](guides/research.zh-CN.md)。See the [English guide](guides/research.en.md) for builds, optional features, reference values and interpretation.

## 身份与记忆 · Identity and memory

[受控身份、GPU 与 4M 选择](guides/research.zh-CN.md#memory-ranker4m) · [Local inference and set selection](guides/research.en.md#memory-ranker4m) · [MemoryRanker4M](https://huggingface.co/Kohaku2580/Aionema-MemoryRanker4M)

## 模块与验证 · Development map

| Crate | 职责 | Inspect here |
| --- | --- | --- |
| [aionema-life](../crates/aionema-life/src/) | 身份与人格 | Birth, grants, state transitions |
| [aionema-memory](../crates/aionema-memory/src/) | 记忆与溯源 | Effective time, recorded time, evidence |
| [aionema-runtime](../crates/aionema-runtime/src/) | 事件与持久化 | Decisions, checkpoints, action leases |
| [aionema-research](../crates/aionema-research/src/) | 对照实验 | Fixtures, clocks, model controls and metrics |
| [aionema-gateway](../crates/aionema-gateway/src/) | 宿主边界 | Operator permissions and external receipts |
| [aionema-migration](../crates/aionema-migration/src/) | 文件导入 | Read-only inspection, replay and provenance |

```sh
cargo fmt --all -- --check
cargo check --workspace --locked
cargo test --workspace --locked
```

新实验从空库、原生合成事件和模拟发送器开始。公开样本须可再分发，真实档案、提示与响应日志留在本地。

Start new experiments with an empty ledger, synthetic native events and a simulated sender. Publish redistributable fixtures and keep private archives, prompts and response logs local.

ChatBot 使用与部署请访问 [docs.aionema.chat](https://docs.aionema.chat/) · [ChatBot handbook in English](https://docs.aionema.chat/en/).
