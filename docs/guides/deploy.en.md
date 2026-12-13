# Deploy the Aionema preview

[简体中文](deploy.zh-CN.md) · [Chat guide](chat.en.md) · [Deployment prompt](deploy-prompt.en.md)

Stop the host and back up the entire data directory, including `life.db` and `console.db`, before upgrading. The first launch of alpha.17 upgrades the life ledger to schema 15 and the console settings to schema 2. Keep the two databases together. Access to independent branches depends on the local operator account. Returning to an older binary requires the pre-upgrade copy. Model rollback in the console keeps the current ledger and messages.

Building from `main` enables [optional personality continuation](import.en.md#personality-continuation) and upgrades the ledger to schema 16. Use a fresh directory or back up your data first. The alpha.17 binary cannot open the upgraded ledger.

**Live chat requires a bound language model.** Without a binding, QQ, Telegram and the bridge receive messages and learn locally. Once bound, eligible group messages reach the provider even without a mention and can incur charges. The model may choose silence. Failed calls do not produce canned replies. [Personality and planning](ethos.en.md#live-personality)

**Optional personality model.** When enabling Ethos5M, review the sources and size in the console. Confirmation downloads [the Hugging Face weights](https://huggingface.co/Kohaku2580/ethos-5m-open-v0.1.0) and E5 encoder, about 490.6 MiB in total. The files stay in the data directory or persistent Docker volume. [First download and offline reuse](ethos.en.md#first-download)

## One-click package

Download your archive and `SHA256SUMS` from the official preview. Extract the entire archive before starting the launcher. Each package includes the console, the offline research commands, the AGPL license, dependency notices and a corresponding-source link. [Preview downloads](https://github.com/KohakuKirisame/Aionema/releases/tag/v0.1.0-alpha.17)

| Machine | File for version 0.1.0-alpha.17 | Start | Default data location |
| --- | --- | --- | --- |
| Windows x64 | `aionema-0.1.0-alpha.17-windows-x86_64.zip` | `Start Aionema.cmd` | `%LOCALAPPDATA%\Aionema` |
| Mac with Apple silicon | `aionema-0.1.0-alpha.17-macos-arm64.zip` | `Start Aionema.command` | `~/Library/Application Support/Aionema` |
| Intel Mac | `aionema-0.1.0-alpha.17-macos-x86_64.zip` | `Start Aionema.command` | Same as above |
| Linux x64 / ARM64 | `aionema-0.1.0-alpha.17-linux-x86_64.tar.gz` / `aionema-0.1.0-alpha.17-linux-arm64.tar.gz` | `./Start\ Aionema.sh` | `$XDG_DATA_HOME/aionema` or `~/.local/share/aionema` |

Compare `Get-FileHash -Algorithm SHA256 <archive>` in PowerShell, `shasum -a 256 <archive>` on macOS, or `sha256sum <archive>` on Linux with the matching line in `SHA256SUMS`. These preview archives use SHA-256 integrity verification. The desktop builds are distributed without a publisher certificate or Apple notarization.

The launcher opens the local console. The terminal displays the deployer token once on first use. Keep the terminal open while the host runs. Launching again reopens the existing service. Sign in, select your conversation, then choose its model in **模型服务**. The local demo needs no key. Live chat requires a bound provider. Group members chat through a trusted adapter. [Console and account setup](chat.en.md) · [Adapter contract](adapter.en.md)

## Docker Compose

Install Docker with Compose and Git. From a new directory, check out the matching release and start the host.

```sh
git clone --branch v0.1.0-alpha.17 https://github.com/KohakuKirisame/Aionema.git
cd Aionema
docker compose up --build -d
docker compose exec -T aionema aionema health
```

Open [the console](http://127.0.0.1:8787). Read the first-start token locally with `docker compose logs aionema`. The process runs as UID 10001, the host port binds to loopback, and the named `life-data` volume holds the life database and operator settings. `docker compose stop` stops the host. `docker compose start` or `docker compose restart` reuses that data. Keep the existing volume when updating.

Set `AIONEMA_PORT` to change the published port. To grant another administrator, run `docker compose exec aionema aionema admin add NAME`. Use `AIONEMA_GATEWAY_TOKEN` only for an adapter you operate. Model credentials are configured separately in the console.

## Source build and data

The release includes `aionema-0.1.0-alpha.17-source.tar.gz` with the exact source revision, Cargo lockfile, dependency sources and offline Cargo configuration. With Rust 1.85 or newer and a C compiler installed, extract it, enter its top-level directory and run:

```sh
cargo build --offline --locked --release --workspace --bins --features aionema-gateway/ethos5m,aionema-research/ethos5m,aionema-research/wasm-controller
./target/release/aionema serve
```

On Windows use `target\release\aionema.exe serve`. The source checkout's `serve` command defaults to `aionema-data` in the working directory. Set `AIONEMA_DATA` to an explicit data location for launchers, services and administrative commands. Stop the host before taking a plain directory copy and keep the whole data directory private.

Network users can access `/license` and `/source`. A modified deployment can provide its corresponding source using `AIONEMA_SOURCE_URL`, or serve a local tarball with `AIONEMA_SOURCE_ARCHIVE`. Set `AIONEMA_PUBLIC_ORIGIN` to the reachable origin for chat members to receive the instance’s `/source` link. In a container, mount that file read-only and set the variable to its container path. [GNU AGPL version 3](../../LICENSE)

[Native QQ and Telegram adapters](platforms.en.md)
