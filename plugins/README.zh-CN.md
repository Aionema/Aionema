# 恒宇原生插件目录

[English](README.md) · [安装插件](https://docs.aionema.chat/plugins/#native-catalog) · [开发指南](https://github.com/Aionema/Aionema-SDK/blob/main/docs/guide.zh-CN.md#catalog)

[发布索引](index.json)记录恒宇市场收录的原生插件。每版都列出发布者、源码仓库和提交、适用系统、权限、运行模块、文件大小和整包 SHA-256。部署者为自己的人格选择安装和启用的插件。

## 申请收录

1. 用 [Aionema-SDK](https://github.com/Aionema/Aionema-SDK) 开发插件，将源码提交到自己的仓库。在插件项目旁边准备一份干净的恒宇主程序仓库。
2. 在插件项目中运行 `aionema-plugin catalog`，填写发布者、GitHub 仓库、完整源码提交号、日期和两种语言的简短说明。这个命令只生成本地文件。
3. 核对差异并运行下面的校验命令，再向本仓库提交拉取请求。提交内容包括索引变更和 `packages/<id>/<version>.aionema-plugin` 下的新文件。附上可复现的命令或事件、权限变化和涉及的外部服务与依赖。

```sh
aionema-plugin catalog . --out ../Aionema/plugins \
  --publisher "<Your Publisher Name>" --repository "https://github.com/<Your Owner>/<Your Repository>" \
  --revision "$(git rev-parse HEAD)" --released "<YYYY-MM-DD>" \
  --notes-zh "<Your Chinese Release Notes>" --notes-en "<Your English Release Notes>" \
  --platforms linux,macos,windows
```

将示例信息换成自己的发布资料。提交前确认插件包和运行模块均允许再分发。包内含可执行的 Python 代码，提交内容应去除凭据、私人聊天和本机数据。

## 离线校验

在恒宇主仓库根目录执行。校验器读取清单和全部文件，比较发布记录中的大小、摘要与运行模块。提供上次索引时，还会检查旧版记录是否保持完整。校验无需创建主体，也无需运行 Python。

```sh
cargo run --locked -p aionema-gateway --bin aionema -- verify-catalog plugins
git show HEAD:plugins/index.json > previous-catalog.json
cargo run --locked -p aionema-gateway --bin aionema -- verify-catalog plugins previous-catalog.json
```

第二条命令中的 `HEAD` 应指向本次改动前的提交。[拉取请求检查](../.github/workflows/plugin-catalog.yml)使用目标分支上的校验器读取拟提交的文件，不执行插件代码。维护者对照源码提交审查入口文件、运行模块、权限和依赖，再用合成输入核对实际行为。

## 更新或撤下

同一插件沿用 ID、发布者和仓库。修改文件或发布信息时提高版本号，保留原记录并追加新版本。撤下时仅将对应记录的 `withdrawn` 从 `false` 改为 `true`。部署者同步后，已撤下版本会被停用。原来的文件摘要仍可核查。
