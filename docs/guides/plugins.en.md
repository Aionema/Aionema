# Plugin marketplace and Python SDK

[简体中文](plugins.zh-CN.md) · [Docs](../README.md) · [Deployment](deploy.en.md) · [Chat](chat.en.md)

For `main` and `0.1.0-alpha.19`. Start with the built-in **Starlight 星光** plugin. It works without syncing an upstream catalog.

## Check the life and permissions

Sign in to the [local console](http://127.0.0.1:8787) with the **deployer token**, wake the life, leave research mode and open **插件** (Plugins). Plugin management is unavailable to other administrators and offline shadows. Check the name and LifeId at the top of the page.

**Installation, authorization, activation, deactivation, configuration, updates, rollback and removal apply to every current and future conversation of that LifeId.** Changing the selected chat leaves the plugin list unchanged. Each group or private conversation has separate plugin data and its own permission to send messages.

**Run only code you trust.** Plugins execute in a separate Python process on the host. Process separation provides no security sandbox. Code may still access files and networks available to the system account. Check the source, version, code and requested permissions. A compatibility label describes supported interfaces only. Importing and installing a package do not execute its code. New installations start disabled.

All plugins require **Python 3.10 or later** to run. The Docker image includes Python. Native deployments search `PATH` for an interpreter. To select one explicitly, set `AIONEMA_PLUGIN_PYTHON` to the absolute path of the executable before starting Aionema. Restart the service after changing interpreters. You can install a compatible plugin without Python, but enabling and debugging require a working interpreter.

## Compare chat and debugging with Starlight

1. In **插件 → 市场** (Marketplace), search for `starlight`. Open **查看详情** (Details) and check the Aionema source, ID `aionema.starlight` and version `1.0.0`.
2. Select **安装** (Install). Keep the defaults for a first run, or adjust the greeting `greeting`, increment `step` and counter visibility `show_count`. Select **保存主体配置** (Save life settings) to save changes.
3. Review the reply, storage and logging permissions. Check the box confirming that you trust this version, then select **授权并启用** (Authorize and enable).
4. Open **会话** (Chat) and send the following command in a fresh console conversation.

```text
/aionema.starlight:starlight Mira
```

With the defaults, the first reply reads “你好，Mira！✦ 1”. Send the command as a new message and the count reaches 2. Another fresh conversation already has the same plugin configuration and starts its own count at 1.

Open **插件 → 已安装 → 查看详情 → 调试组件** (Installed → Details → Debug components). Select a component, enter synthetic input and choose **运行一次** (Run once). Each debug call uses the life’s saved configuration and **empty temporary storage**. Aionema supplies no chat transcript or live plugin data, sends no chat message and discards proposed storage changes. Debugging still executes local code.

| Component | Simulated input | Result with defaults |
| --- | --- | --- |
| Command `starlight` | `Mira` | A greeting with count 1 and a log entry about the update |
| Tool `count` | Leave blank | Returns 0 even if a live chat has collected stars |
| Event `observe` | `A synthetic observation` | Logs `Chat observation received.` without a text reply |

Live chat automatically dispatches only explicit commands in the form `/plugin-id:command arguments`. Tools and events are available through manual simulation. For live external platforms, bind an external model to the life and ensure the originating conversation has permission to send. The host dispatches explicit plugin commands directly. [Platform setup](platforms.en.md)

When the command name is unique, use `/starlight Mira` or `/birthday`. If two plugins share a command, use the qualified form.

## Install the MaiBot birthday query from the marketplace

1. Select **同步 MaiBot 目录** (Sync MaiBot catalog). Aionema fetches public metadata from [Mai-with-u/plugin-repo](https://github.com/Mai-with-u/plugin-repo). Searches run locally. Search by name, ID, author, description or tag. Filter by source, category and compatibility, or sort by name or installed first.
2. Select the **MaiBot** source and **仅兼容** (Compatible only). Search for `birthday` or `生日`. Find **生日快乐，麦麦** and check for **命令兼容** (Command compatible) and ID `github.sodacodesave.birthday-plugin`.
3. Select **安装**. Aionema downloads and verifies the pinned upstream manifest and original `plugin.py` directly. No MaiBot service, manual ZIP download or source edits are required.
4. Set the month and day, save the configuration and authorize the plugin. In Chat, send this command to query the configured birthday, reminder setting and whether today matches.

```text
/github.sodacodesave.birthday-plugin:birthday
```

The verified command uses [SodaCodeSave/MaiBot-Birthday-Plugin 1.1.0](https://github.com/SodaCodeSave/MaiBot-Birthday-Plugin/blob/f6a9cb489595a29ad10ea3827923cf94b4d4d06f/plugin.py) at commit `f6a9cb489595a29ad10ea3827923cf94b4d4d06f`. **Only the birthday query command is supported.** The reminder setting is available for inspection. The adapter does not run the birthday Hook or inject reminders into model prompts. Other releases and plugins need separate verification.

If synchronization fails, you can still search the last successful local snapshot. If the release is missing, turn off **仅兼容** to see the reason. Unverified, incompatible and withdrawn entries cannot be installed directly. An upstream version or file digest mismatch stops installation.

### Support for other MaiBot plugins

Select **可检查** to find candidate v2 plugins with a pinned release and supported declarations. **检查并安装** checks the manifest and statically inspects a single-file `plugin.py` before installation. The installed plugin starts disabled. A successful check identifies component shapes. The deployer still needs to review and trust the code before running it.

| Status | Available behavior |
| --- | --- |
| 命令兼容 | A specific command was verified on the pinned version, such as the birthday query. |
| 工具模拟 | Only available in the local debugger. No platform delivery. |
| 可检查 | Download the pinned entry and inspect its interface before installing. |
| 可试运行 | Static checks passed. Verify the behavior locally. |
| 未验证, 不兼容 or 已撤下 | Catalog metadata only. |

The original [Side Reply Channel 0.2.0](https://github.com/yufei-pan/maibot-side-reply-channel/blob/068cb989a7eb0ac5ef71ac956b52cc9e536f2346/plugin.py) tool has been exercised in simulation. Search for **恕我直言**, open **调试组件** and enter `Mira`. The console displays the text candidate and reports that it was not sent. It produces no platform receipt or mainline history.

The generic adapter recognizes a subset of commands, manually tested tools and non-blocking events, scalar settings, logs and single-stream text candidates. Multi-file imports, additional Python dependencies, dedicated databases, internal host APIs, automatic Hooks, adapters and WebUI extensions need individual support. Module memory and timers do not persist across worker processes. A mismatched upstream release is disabled on catalog refresh.

## Manage installed plugins

| Action | Effect on this life |
| --- | --- |
| Save configuration, disable or re-enable | All conversations use the new setting. Each conversation retains its own plugin data. |
| Update | Review the new permissions under **可更新** (Updates). Updating loads the new defaults, disables the plugin and clears its data across conversations. |
| Roll back | When a previous version is available, rollback restores its code and configuration. The plugin stays disabled and its data starts fresh. |
| Uninstall | Select **卸载** (Uninstall) in Details and confirm. This removes the installation and its conversation data for this life. |

After an update or rollback, review the configuration and permissions before enabling the plugin again. If the version or authorization changes, select **重新读取** (Reload) and review the current state.

## Develop a native plugin

Start at the repository root. The SDK uses the Python standard library and runs directly from [sdk/python](../../sdk/python/). If your interpreter is named `python`, use that command after checking it is Python 3.10 or later.

```sh
cd sdk/python
python3 -m aionema_plugin new hello --id demo.hello
python3 -m aionema_plugin check hello
python3 -m aionema_plugin pack hello -o hello.aionema-plugin
python3 -m aionema_plugin check hello.aionema-plugin
python3 -m aionema_plugin run hello.aionema-plugin --kind command --name hello --text Mira
```

`new` creates `manifest.json` and `plugin.py`. Both `check` and `pack` inspect the manifest, syntax and component declarations without importing the plugin. Choose a fresh output filename when packing. `run` executes the code. The generated example returns `Hello, Mira!`. In **插件 → 导入原生包** (Import native package), select `hello.aionema-plugin`, then **导入本机目录** (Import into local catalog). Search for `demo.hello`, install it, authorize it and test `/demo.hello:hello Mira`.

A native package is UTF-8 JSON with `manifest` and `code` fields. The upload limit is **512 KiB**. When changing the code or manifest under the same ID, increase the three-part version, for example from `1.0.0` to `1.0.1`. Use your own ID. The `aionema.` prefix and supported upstream IDs are reserved.

See the Starlight [manifest](../../sdk/python/examples/starlight/manifest.json) and [handlers](../../sdk/python/examples/starlight/plugin.py). The manifest format is `aionema.plugin.v1`. Each declared component must match a synchronous function registered with `@plugin.command`, `@plugin.tool` or `@plugin.event`. These examples supply test configuration and storage explicitly.

```sh
python3 -m aionema_plugin check examples/starlight
python3 -m aionema_plugin run examples/starlight --name starlight --text Mira --config '{"greeting":"Hello","step":3}'
python3 -m aionema_plugin run examples/starlight --kind tool --name count --storage '{"count":"3"}'
python3 -m aionema_plugin run examples/starlight --kind event --name observe --text "A synthetic observation"
```

Each invocation runs independently. The tool returns 3 because you supplied it through `--storage`. Handlers receive input through `ctx.text` and read text, signed 32-bit integer or boolean settings from `ctx.config`. Declare only the capabilities you need.

| Capability | Usage and limits |
| --- | --- |
| `reply` | Return a text candidate. Input and output each allow up to 4096 UTF-8 bytes. |
| `storage` | Propose string values through `ctx.storage`. The limit is 32 keys, 1024 bytes per value and 16 KiB in total. |
| `log` | Call `ctx.log(...)` up to eight times per invocation, with up to 512 bytes per entry. |

Each invocation has a five-second timeout. If a call fails, check the interpreter, component name, declared permissions and setting types, then reproduce it with synthetic input. Keep real credentials and private conversations out of configuration, examples and logs.
