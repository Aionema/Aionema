# Contributing to Aionema · 参与恒宇开发

[简体中文](#中文) · [English](#english) · [LICENSE](LICENSE) · [AGENTS.md](AGENTS.md)

## 中文

**人类必须在推送 PR 分支前审核全部变更，并亲自提交 PR。** 草稿和后续更新同样适用。Agent 可以整理补丁、执行检查和起草说明，不能推送 PR 分支、发起、更新、批准或合并 PR，也不能通过其他工具代办。

### Fork 前

恒宇沿用 [GNU AGPLv3](LICENSE)（AGPL-3.0-only）。以下协作规则不改变这份许可证授予的权利。

本项目拒绝接受借助 Anthropic 产品完成的贡献。参与本项目时，禁止借助 Anthropic 产品获取、二次开发或再分发恒宇，包括 Claude、Claude Code，以及通过 API、编辑器、模型网关和第三方服务调用这些产品。请先核对开发工具与自动化工作流使用的模型。限制针对这些操作所用的产品，与参与者身份和无关工作的工具选择无关。

### 准备变更

1. 在 [Aionema/Aionema](https://github.com/Aionema/Aionema) 点击 **Fork**。按下方命令克隆自己的仓库，替换 `YOUR_ACCOUNT` 和分支名。
2. 每个分支解决一个问题。说明复现步骤、预期行为和验收结果。面向用户的变化同步更新中英文说明。
3. 使用合成数据和模拟投递。请勿提交密钥、真实聊天、用户档案、模型请求日志或本机配置。使用下方命令检查格式、编译、测试和完整差异。
4. 由人类逐项检查最终差异，包括生成代码、依赖、二进制、数据权限和测试结果。修正问题后重新审核。提交者需有权按本项目许可提供全部变更。
5. 完成审核后，由人类执行推送命令，在 GitHub 选择上游 `Aionema/Aionema:main`，亲自填写模板并创建 PR。每次追加提交、解决冲突或变基后，重新检查实际要推送的版本。

分发衍生版本时须保留许可和署名，注明修改与日期，按相同条款提供对应源码。通过网络提供修改版时，须为所有交互用户提供显著的免费源码下载入口。详见[AGPLv3 第 4 至 6 条和第 13 条](LICENSE)。

## English

**A human must review the full change before pushing a PR branch and open the PR personally.** The same rule applies to drafts and updates. Agents may prepare patches, run checks and draft notes. They may never push to a PR branch, open, update, approve or merge a PR, or delegate those actions.

### Before you fork

Aionema uses [GNU AGPLv3](LICENSE) (AGPL-3.0-only). These collaboration rules leave the rights granted by that license unchanged.

The project declines contributions made with Anthropic products. When participating in this project, do not use Anthropic products to obtain, develop, modify or redistribute Aionema. This includes Claude, Claude Code and indirect access through APIs, editors, gateways or third-party services. Check the models used by your tools and automation. The restriction concerns products used for these tasks, regardless of who performs them or what tools they use elsewhere.

### Prepare a change

1. Fork [Aionema/Aionema](https://github.com/Aionema/Aionema). Substitute your account and a short branch name in the commands below.
2. Keep the branch focused on one issue. Describe the reproduction steps, expected behavior and results. Update the Chinese and English guides for user-facing changes.
3. Use synthetic data and simulated delivery. Keep secrets, live chats, personal archives, model logs and local settings out of the repository. Run the checks and review the complete diff.
4. A human must inspect the exact changes, including generated code, dependencies, binaries, data access and test results. Fix issues and repeat review. Make sure you have the right to contribute everything under this license.
5. After review, a human pushes the branch, selects `Aionema/Aionema:main` as the base, completes the template and opens the PR on GitHub. Repeat review before each update, including conflict resolutions and rebases.

When distributing derivatives, retain notices, mark changes and dates, use the same license and provide corresponding source. When serving a modified version over a network, prominently offer every interacting user a free download of that source. See [AGPLv3 sections 4–6 and 13](LICENSE).

## 本地命令 · Local commands

```sh
git clone https://github.com/YOUR_ACCOUNT/Aionema.git
cd Aionema
git remote add upstream https://github.com/Aionema/Aionema.git
git fetch upstream main
git switch -c dev/your-change upstream/main
```

完成修改并提交到本地后，检查工作区和即将推送的提交。
After committing locally, check the working tree and the commits you intend to push.

```sh
cargo fmt --all -- --check
cargo check --workspace --locked
cargo test --workspace --locked
git fetch upstream main
git status --short --branch
git log --oneline upstream/main..HEAD
git diff --check upstream/main...HEAD
git diff upstream/main...HEAD
```

**仅由人类审核后执行 · Human only, after review**

```sh
git push --set-upstream origin dev/your-change
```
