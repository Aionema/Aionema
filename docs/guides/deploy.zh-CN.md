# 部署恒宇预览版

[English](deploy.en.md) · [聊天指南](chat.zh-CN.md) · [给部署助手的 Prompt](deploy-prompt.zh-CN.md)

**独立安装。** 试用新版本时请解压到新目录，并使用独立的数据目录或 Docker Compose 项目。不要覆盖已有实例或共用数据卷。

**同版本恢复。** 在另一台运行 alpha.24 的机器上，凭一个 `.lifebundle` 文件即可恢复同一主体。默认导出 v1。勾选「附带 Ethos5M 延续信息」且有合规观察时，导出 v2。目标机需重新授权。[单文件恢复与可选人格延续](import.zh-CN.md#personality-continuation)

**日常对话需要绑定外部模型。** QQ、Telegram 和聊天桥接在未绑定时仅收件和本地学习。绑定后，即使没有点名，获准的普通群消息也会交给该模型判断是否回复，可能产生费用。调用失败不使用本地话术代答。[人格与规划分工](ethos.zh-CN.md#live-personality)

**可选人格模型。** 启用 Ethos5M 时，管理台会显示下载来源和大小。确认后自动获取 [Hugging Face 权重](https://huggingface.co/Kohaku2580/ethos-5m-open-v0.1.0) 和配套 E5 编码器，总计约 490.6 MiB。模型保存在数据目录，Docker 使用同一持久卷。仅打开管理台不会下载。[首次下载与离线复用](ethos.zh-CN.md#first-download)

**插件市场。** 在「插件」中可搜索 MaiBot 发布目录并直接安装支持的组件。插件安装、启用和配置适用于同一 LifeId 的所有会话。一键包附带 Python SDK，运行插件需要 Python 3.10 或更新版本。Docker 镜像已包含解释器。插件以宿主系统账号运行，只授权你信任的代码。[插件与开发文档](plugins.zh-CN.md)

`alpha.25` 源码版支持[插件独立依赖](plugins.zh-CN.md#dependencies)。仅带依赖的插件需要在所选解释器上另备 pip 22.2 或更新版本。源码版 Docker 镜像包含 pip。使用离线 wheel 时，将宿主机目录以只读方式挂载到容器内，并把容器内的绝对路径传给 `AIONEMA_PLUGIN_WHEELHOUSE`。

## 一键启动包

从官方预览版下载适配本机的压缩包及 `SHA256SUMS`。完整解压后运行启动器。每个包都包含聊天管理台、离线研究命令、AGPL 许可证、依赖声明和对应源码入口。[预览版下载](https://github.com/Aionema/Aionema/releases/tag/v0.1.0-alpha.24)

| 系统 | 0.1.0-alpha.24 文件名 | 启动器 | 默认数据目录 |
| --- | --- | --- | --- |
| Windows x64 | `aionema-0.1.0-alpha.24-windows-x86_64.zip` | `Start Aionema.cmd` | `%LOCALAPPDATA%\Aionema\0.1.0-alpha.24` |
| Apple 芯片 Mac | `aionema-0.1.0-alpha.24-macos-arm64.zip` | `Start Aionema.command` | `~/Library/Application Support/Aionema/0.1.0-alpha.24` |
| Intel Mac | `aionema-0.1.0-alpha.24-macos-x86_64.zip` | `Start Aionema.command` | 同上 |
| Linux x64 / ARM64 | `aionema-0.1.0-alpha.24-linux-x86_64.tar.gz` / `aionema-0.1.0-alpha.24-linux-arm64.tar.gz` | `./Start\ Aionema.sh` | `$XDG_DATA_HOME/aionema/0.1.0-alpha.24` 或 `~/.local/share/aionema/0.1.0-alpha.24` |

Windows PowerShell 使用 `Get-FileHash -Algorithm SHA256 <压缩包>`，macOS 使用 `shasum -a 256 <压缩包>`，Linux 使用 `sha256sum <压缩包>`，对照 `SHA256SUMS` 中同名文件的值。这批桌面预览包提供 SHA-256 完整性校验，尚未使用发行者证书签名或 Apple 公证。

未设置 `AIONEMA_DATA` 时，启动器按版本分开保存数据。若此变量已指向其他实例，启动前请为本次运行改用独立的空目录。端口冲突时用 `AIONEMA_LISTEN` 指定空闲地址，如 `127.0.0.1:8788`。从设置这些变量的终端运行启动器，同版本重启时沿用原设置。

启动器会打开本机管理台。首次启动时，终端会显示一次部署者令牌，运行期间保留这个终端。再次启动会打开已有服务。登录后在「模型服务」中为整个人格选择服务。这项绑定同时适用于所有现有和未来的会话。本机模拟无需密钥，线上对话需要绑定外部模型。群成员通过受信任的适配器聊天。[管理台与管理员设置](chat.zh-CN.md) · [适配器契约](adapter.zh-CN.md)

## Docker Compose

准备 Docker、Compose 和 Git。默认项目名为 `aionema-alpha24`，环境变量 `COMPOSE_PROJECT_NAME` 可以覆盖它。若实际项目名已被其他实例占用，请用该变量另选新名称，并在后续命令中沿用。端口 8787 已被占用时，启动前用 `AIONEMA_PORT` 指定其他端口。

```sh
git clone --branch v0.1.0-alpha.24 https://github.com/Aionema/Aionema.git Aionema-alpha24
cd Aionema-alpha24
docker compose up --build -d
docker compose exec -T aionema aionema health
```

打开[本机管理台](http://127.0.0.1:8787)，如已改端口请相应调整地址。首次令牌可在本机用 `docker compose logs aionema` 查看。容器进程使用 UID 10001，宿主端口默认只绑定回环地址，主体数据库和管理员设置保存在该项目的 `life-data` 命名卷中。

用 `docker compose stop` 停止服务，`docker compose start` 或 `docker compose restart` 用同一版本和原卷重新启动。用 `docker compose exec aionema aionema admin add NAME` 授权另一位管理员。仅在接入自己管理的适配器时配置 `AIONEMA_GATEWAY_TOKEN`。模型服务密钥在管理台另行设置。

## 源码构建与数据

下载包 `aionema-0.1.0-alpha.24-source.tar.gz` 包含对应提交、Cargo 锁文件、依赖源码和离线构建配置。安装 Rust 1.85 或更新版本与 C 编译器，解压进入源码根目录后运行以下命令。

```sh
cargo build --offline --locked --release --workspace --bins --features aionema-gateway/ethos5m,aionema-research/ethos5m,aionema-research/wasm-controller
./target/release/aionema serve
```

Windows 使用 `target\release\aionema.exe serve`。在源码目录直接运行 `serve`，默认数据目录为工作目录下的 `aionema-data`。启动器、服务及管理命令都支持用 `AIONEMA_DATA` 明确指定数据位置。

备份前先停止宿主，完整保留数据目录或命名卷，包括 `life.db` 和 `console.db`。独立分支的访问权限与本机管理员账号绑定。生命档案未加密，请妥善保管档案和备份。令牌、模型密钥和含凭据的日志只在本机查看。

网络用户可以访问 `/license` 与 `/source`。运行修改版时，可用 `AIONEMA_SOURCE_URL` 指向对应源码，也可用 `AIONEMA_SOURCE_ARCHIVE` 提供本机源码归档。可用 `AIONEMA_PUBLIC_ORIGIN` 设置群成员可以访问的站点，以便聊天指令返回实例的 `/source` 链接。容器部署时将归档只读挂载，并将变量设为容器内路径。[GNU AGPL 第 3 版](../../LICENSE)

[原生 QQ 与 Telegram 接入](platforms.zh-CN.md)
