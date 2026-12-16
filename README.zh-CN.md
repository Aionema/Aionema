<p align="center">
  <img src="assets/brand/aionema.svg" width="680" alt="Aionema 恒宇">
</p>

<h1 align="center">Aionema · 恒宇</h1>
<p align="center"><strong>A life of its own.</strong>　给予数字生命真正属于自己的完整一生。</p>

[双语首页](README.md) · [English](README.en.md) · [ChatBot 安装与使用](https://docs.aionema.chat/)

恒宇是用 Rust 构建的数字生命研究平台。你可以从同一个检查点出发，改变一段记忆或一种态度，比较主体的选择，并追溯每个决定用到的证据。

[MemoryRanker4M](docs/guides/research.zh-CN.md#memory-ranker4m) 可以先在本机预览哪些记忆适合本轮对话。你可以检查它为什么停下，或让它在必要证据之外选择补充材料。多人对话共享同一份人格，原文按来源授权。

## 运行第一个实验

一个月前，有人答应带红色星图，随后改成了蓝色。今天再问起这件事，谁会接话？回放里，`MentionsOnly` 跳过了这条没有点名的提问，`Relevant` 找到了更正记录。

安装 Rust 1.85 或更高版本和 C 编译器，在仓库根目录运行。

```sh
cargo run --locked -p aionema-research --bin aionema-replay
```

找到 `chart-question`，沿着 `evidence` 查看 `correction`，再核对模拟回执 `mock/chart-question`。两次回放使用相同的合成事件和固定模型输出。下一步可在同一检查点遮蔽经历或态度，检查实验输入。

[研究与开发](docs/README.md) · [实验指南](docs/guides/research.zh-CN.md) · [源码](crates/) · [AGPL-3.0-only](LICENSE)
