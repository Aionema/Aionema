<p align="center">
  <img src="assets/brand/aionema.svg" width="680" alt="Aionema 恒宇">
</p>

<h1 align="center">Aionema · 恒宇</h1>
<p align="center"><strong>A life of its own.</strong>　给予数字生命真正属于自己的完整一生。</p>

[Bilingual home](README.md) · [简体中文](README.zh-CN.md) · [ChatBot setup and use](https://docs.aionema.chat/en/)

Aionema is a Rust platform for digital life research. Branch from one checkpoint, vary a memory or disposition, and trace each decision back to its evidence.

[MemoryRanker4M](docs/guides/research.en.md#memory-ranker4m) can preview which memories fit the current turn. Inspect why it stopped or let it choose supporting material alongside required evidence. Conversations share one personality while source permissions govern access to the original text.

## Run the first experiment

A month ago, someone promised to bring a red star chart, then changed it to blue. When the question comes up again, `MentionsOnly` skips the unaddressed question. `Relevant` finds the correction.

With Rust 1.85+ and a C compiler, run this from the repository root.

```sh
cargo run --locked -p aionema-research --bin aionema-replay
```

Find `chart-question`, follow `evidence` to `correction` and check the simulated receipt `mock/chart-question`. Both runs use the same synthetic events and fixed model outputs. Next, inspect the inputs for a matched study that masks a memory, its resulting disposition, or both.

[Research and development](docs/README.md) · [Experiment guide](docs/guides/research.en.md) · [Source](crates/) · [AGPL-3.0-only](LICENSE)
