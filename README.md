<p align="center">
  <img src="assets/brand/aionema.svg" width="680" alt="Aionema 恒宇">
</p>

<h1 align="center">Aionema · 恒宇</h1>
<p align="center"><strong>A life of its own.</strong>　给予数字生命真正属于自己的完整一生。</p>

<p align="center">
  <a href="README.zh-CN.md">简体中文</a> · <a href="README.en.md">English</a> · <a href="docs/README.md">研究文档 / Research</a> · <a href="https://docs.aionema.chat/">ChatBot 手册</a>
</p>

恒宇是用 Rust 构建的数字生命研究平台。你可以从同一个检查点出发，改变一段记忆或一种态度，比较主体的选择，并追溯每个决定用到的证据。

Aionema is a Rust platform for digital life research. Branch from one checkpoint, vary a memory or disposition, and trace each decision back to its evidence.

[MemoryRanker4M · 记忆选择](docs/guides/research.zh-CN.md#memory-ranker4m) · [Local inference](docs/guides/research.en.md#memory-ranker4m) · [Model weights](https://huggingface.co/Kohaku2580/Aionema-MemoryRanker4M)

## 复现一次选择 · Replay a decision

一个月前，有人答应带红色星图，随后改成了蓝色。今天再问起这件事，谁会接话？回放里，`MentionsOnly` 跳过了这条没有点名的提问，`Relevant` 找到了更正记录。

A month ago, someone promised to bring a red star chart, then changed it to blue. When the question comes up again, `MentionsOnly` skips the unaddressed question. `Relevant` finds the correction.

```sh
cargo run --locked -p aionema-research --bin aionema-replay
```

准备 Rust 1.85+ 和 C 编译器。在仓库根目录运行，查找 `chart-question` → `correction` → `mock/chart-question`。合成事件、固定模型输出与模拟回执均在本地处理。

Run from the repository root with Rust 1.85+ and a C compiler. The replay uses synthetic events, fixed model outputs and a simulated sender.

[实验指南](docs/guides/research.zh-CN.md) · [Research guide](docs/guides/research.en.md) · [ChatBot handbook](https://docs.aionema.chat/en/) · [AGPL-3.0-only](LICENSE)
