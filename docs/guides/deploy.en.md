# Deploy the Aionema preview

[简体中文](deploy.zh-CN.md) · [Chat guide](chat.en.md) · [Deployment prompt](deploy-prompt.en.md)

**Separate installations.** Try a new version in a separate application directory with its own data directory or Docker Compose project. Keep existing installations and their volumes intact.

**Restore on the same version.** One `.lifebundle` file restores the same life on another machine running alpha.24. The default export is v1. Selecting **附带 Ethos5M 延续信息** produces v2 when at least one conversation has eligible observations. Authorize the personality again on the destination. [Single-file restore and optional personality continuation](import.en.md#personality-continuation)

**Live chat requires a bound language model.** Without a binding, QQ, Telegram and the bridge receive messages and learn locally. Once bound, eligible group messages reach the provider even without a mention and can incur charges. The model may choose silence. Failed calls do not produce canned replies. [Personality and planning](ethos.en.md#live-personality)

**Optional personality model.** When enabling Ethos5M, review the sources and size in the console. Confirmation downloads [the Hugging Face weights](https://huggingface.co/Kohaku2580/ethos-5m-open-v0.1.0) and E5 encoder, about 490.6 MiB in total. The files stay in the data directory or persistent Docker volume. [First download and offline reuse](ethos.en.md#first-download)

**Plugin marketplace.** Search the MaiBot catalog and install supported components inside the console. Installation and grants cover this life across all chats. The native packages include a Python SDK. Running plugins requires Python 3.10 or later. The container includes Python. Only authorize trusted code, which runs under the host account. [Plugin and SDK guide](plugins.en.md)

The `alpha.25` source build supports [private plugin packages](plugins.en.md#dependencies). Plugins with dependencies require pip 22.2 or newer in the selected interpreter. The source Docker image includes pip. To use local wheels with Docker, mount the wheel directory read-only and set `AIONEMA_PLUGIN_WHEELHOUSE` to its absolute path inside the container.

## One-click package

Download your archive and `SHA256SUMS` from the official preview. Extract the entire archive before starting the launcher. Each package includes the console, the offline research commands, the AGPL license, dependency notices and a corresponding-source link. [Preview downloads](https://github.com/Aionema/Aionema/releases/tag/v0.1.0-alpha.24)

| Machine | File for version 0.1.0-alpha.24 | Start | Default data location |
| --- | --- | --- | --- |
| Windows x64 | `aionema-0.1.0-alpha.24-windows-x86_64.zip` | `Start Aionema.cmd` | `%LOCALAPPDATA%\Aionema\0.1.0-alpha.24` |
| Mac with Apple silicon | `aionema-0.1.0-alpha.24-macos-arm64.zip` | `Start Aionema.command` | `~/Library/Application Support/Aionema/0.1.0-alpha.24` |
| Intel Mac | `aionema-0.1.0-alpha.24-macos-x86_64.zip` | `Start Aionema.command` | Same as above |
| Linux x64 / ARM64 | `aionema-0.1.0-alpha.24-linux-x86_64.tar.gz` / `aionema-0.1.0-alpha.24-linux-arm64.tar.gz` | `./Start\ Aionema.sh` | `$XDG_DATA_HOME/aionema/0.1.0-alpha.24` or `~/.local/share/aionema/0.1.0-alpha.24` |

Compare `Get-FileHash -Algorithm SHA256 <archive>` in PowerShell, `shasum -a 256 <archive>` on macOS, or `sha256sum <archive>` on Linux with the matching line in `SHA256SUMS`. These preview archives use SHA-256 integrity verification. The desktop builds are distributed without a publisher certificate or Apple notarization.

With `AIONEMA_DATA` unset, the launcher keeps each version in its own directory. If this variable already points to another installation, set it to a new empty directory for this launch. If the port is busy, set `AIONEMA_LISTEN` to an available address such as `127.0.0.1:8788`. Run the launcher from that terminal and reuse the same settings for restarts of this version.

The launcher opens the local console. The terminal displays the deployer token once on first use. Keep the terminal open while the host runs. Launching again reopens the existing service. Sign in and choose the model for this life in **模型服务**. It applies to all existing and future conversations. The local demo needs no key. Live chat requires a bound provider. Group members chat through a trusted adapter. [Console and account setup](chat.en.md) · [Adapter contract](adapter.en.md)

## Docker Compose

Install Docker with Compose and Git. The default project name is `aionema-alpha24`. The environment variable `COMPOSE_PROJECT_NAME` overrides it. If the effective name belongs to another instance, use that variable to choose a new name and keep it for later commands. If port 8787 is busy, set `AIONEMA_PORT` to a free port before starting.

```sh
git clone --branch v0.1.0-alpha.24 https://github.com/Aionema/Aionema.git Aionema-alpha24
cd Aionema-alpha24
docker compose up --build -d
docker compose exec -T aionema aionema health
```

Open [the console](http://127.0.0.1:8787), adjusting the port if needed. Read the first-start token locally with `docker compose logs aionema`. The process runs as UID 10001, the host port binds to loopback, and the project's `life-data` volume holds the life database and operator settings.

Use `docker compose stop` to stop the host. Use `docker compose start` or `docker compose restart` to resume the same version with its existing volume. To grant another administrator, run `docker compose exec aionema aionema admin add NAME`. Use `AIONEMA_GATEWAY_TOKEN` only for an adapter you operate. Model credentials are configured separately in the console.

## Source build and data

The release includes `aionema-0.1.0-alpha.24-source.tar.gz` with the exact source revision, Cargo lockfile, dependency sources and offline Cargo configuration. With Rust 1.85 or newer and a C compiler installed, extract it, enter its top-level directory and run these commands.

```sh
cargo build --offline --locked --release --workspace --bins --features aionema-gateway/ethos5m,aionema-research/ethos5m,aionema-research/wasm-controller
./target/release/aionema serve
```

On Windows use `target\release\aionema.exe serve`. The source checkout's `serve` command defaults to `aionema-data` in the working directory. Set `AIONEMA_DATA` to an explicit data location for launchers, services and administrative commands.

Stop the host before backing up the entire data directory or named volume, including `life.db` and `console.db`. Access to independent branches depends on the local administrator account. Life archives are unencrypted. Keep archives and backups private, and view tokens, model keys and logs containing credentials only on the host.

Network users can access `/license` and `/source`. A modified deployment can provide its corresponding source using `AIONEMA_SOURCE_URL`, or serve a local tarball with `AIONEMA_SOURCE_ARCHIVE`. Set `AIONEMA_PUBLIC_ORIGIN` to the reachable origin for chat members to receive the instance’s `/source` link. In a container, mount that file read-only and set the variable to its container path. [GNU AGPL version 3](../../LICENSE)

[Native QQ and Telegram adapters](platforms.en.md)
