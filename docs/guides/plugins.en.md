# Plugin marketplace and Python SDK

[简体中文](plugins.zh-CN.md) · [Docs](../README.md) · [Deployment](deploy.en.md) · [Chat](chat.en.md)

This guide covers the `0.1.0-alpha.25` source build on `main`. Try the built-in **Starlight 星光** counter, install a verified MaiBot release from the marketplace or use the [four chat hooks](#try-the-four-chat-hooks) to edit an ordinary reply.

**[Standalone Python SDK](https://github.com/Aionema/Aionema-SDK)** · [Developer guide](https://github.com/Aionema/Aionema-SDK/blob/main/docs/guide.en.md) · [Import a native package](#native-package) · [Nine examples](https://github.com/Aionema/Aionema-SDK/tree/main/examples)

## Installation and activation

Sign in to the [local console](http://127.0.0.1:8787) with the **deployer token**, wake the life, leave research mode and open **插件** (Plugins). The header identifies the life by name and LifeId. The deployer manages its plugins.

**One configuration applies to every current and future group and private chat for this life.** Each conversation keeps its own plugin data and sending permissions.

New installations start disabled. Review the version and permissions before granting access. Each plugin runs in a separate Python process with the file and network access of the Aionema system account. Enabled hooks apply to the next ordinary chat turn.

Running plugins and installing MaiBot releases require **Python 3.10 or later**. Docker includes Python. Native deployments search `PATH` or use the absolute path specified by `AIONEMA_PLUGIN_PYTHON`. Restart the service after changing interpreters.

<a id="native-package"></a>

## Import a native package

The one-click and Docker builds from this source tree ship the host separately from the developer tools. [Aionema-SDK `0.2.0-alpha.1`](https://github.com/Aionema/Aionema-SDK/blob/main/README.en.md) (Python package version `0.2.0a1`) bundles the Python runtime module into each native `.aionema-plugin` file. The host can import it offline without installing or fetching the SDK. Prepare any [additional dependencies](#dependencies) separately.

1. Choose a trusted `.aionema-plugin` file in **Plugins → Import native plugin**. Select **Import into local catalog**. This registers the package in the local catalog.
2. Search by plugin ID and open **Details**. Check the plugin version, the version and protocol under **Bundled SDK**, and **Runtime SHA-256**. That digest covers the runtime source. Compare the whole file separately with the digest supplied by the author.
3. Install, review permissions and settings, prepare any dependencies, then authorize and enable the plugin. Run a synthetic input in **Test a component** before trying it in an authorized test chat.

**Versions and import errors.** The app, plugin and SDK have independent versions. This host accepts `aionema.plugin.v1` manifests and [runtime protocol 1](https://github.com/Aionema/Aionema-SDK/blob/main/docs/protocol.md). Packages contain `manifest`, `code` and `runtime` and can total up to 512 KiB. The public `alpha.24` preview uses an incompatible native package format. For a missing runtime, unsupported protocol, invalid version or checksum mismatch, ask the author to [rebuild from the original source directory](https://github.com/Aionema/Aionema-SDK/blob/main/docs/guide.en.md#release) with the standalone SDK. Changed content under the same ID requires a higher plugin version than the copy in the local catalog.

**Try the examples below.** Starlight is built in. Developers can package the other examples from the root of the separate `Aionema-SDK` checkout. This command builds the chart plugin for an operator to import.

```sh
python3 -m aionema_plugin pack examples/sparkline -o sparkline.aionema-plugin
```

For the other examples, replace both occurrences of `sparkline` with `compass`, `catchup`, `fieldnote`, `units`, `filters`, `hooks` or `observer`. Use a new output filename for each build.

<a id="dependencies"></a>

## Prepare private Python packages

The `alpha.25` source build gives each installed release its own package directory. Two plugins in one Life can use different versions of the same library. Plugins with no dependencies can proceed straight to activation.

1. Open a plugin as the deployer. Review package names and ranges under **Private Python packages**. Installation leaves the plugin disabled. Setup needs pip 22.2 or newer in the selected Python interpreter.
2. **For offline setup**, set `AIONEMA_PLUGIN_WHEELHOUSE` to an absolute directory path before starting Aionema. Include compatible wheels and all transitive dependencies. Select **Prepare local packages**. A missing wheel stops setup. Without a local directory, you can explicitly allow PyPI access for this request, then select **Prepare from PyPI**. That sends package queries to the index and downloads matching wheels.
3. Expand **Installed packages**. Review versions, source and wheel SHA-256 digests before enabling the plugin for this Life. Failed setup leaves the previous environment intact. If you change interpreters or the files are missing or modified, disable the plugin and select **Rebuild packages**.
4. An update needs fresh preparation and authorization. A native rollback can reuse the previous environment. Uninstall removes current and retained package directories. Separate import paths isolate dependency versions. The process still has the host account’s file and network access.

**Try the offline compass.** Follow the SDK’s [offline exercise](https://github.com/Aionema/Aionema-SDK/blob/main/docs/guide.en.md#wheels) to run the [builder](https://github.com/Aionema/Aionema-SDK/blob/main/examples/compass/build_wheels.py). It creates two versions of an example library and one shared dependency in a new directory. The [manifest](https://github.com/Aionema/Aionema-SDK/blob/main/examples/compass/manifest.json) selects 1.x and requires local wheels through `local_only`.

Set `AIONEMA_PLUGIN_WHEELHOUSE` to the absolute path of that directory, start Aionema and [import `compass.aionema-plugin`](#native-package). Find `demo.compass`, install it, prepare local packages, authorize and enable it. Send `/compass 45`. The [compass](https://github.com/Aionema/Aionema-SDK/blob/main/examples/compass/plugin.py) should return `NE`.

Native plugins can declare up to 16 distinct package names with optional version ranges. The bridge recognizes [MaiBot v2 Python package requirements](https://docs.maibot.chat/en/develop/plugin/manifest) and treats plugin-to-plugin dependencies separately.

Setup accepts wheels only. It excludes source builds, VCS references, direct URLs, installer commands and system tools. The timeout is 120 seconds. Each environment supports up to 128 resolved packages, 256 MiB and 30,000 filesystem entries. Where import names differ from distribution names, the bridge maps known aliases only.

## Compare chat and debugging with Starlight

1. In **插件 → 市场** (Marketplace), search for `starlight`. No catalog sync is needed. Open **查看详情** (Details) and check the Aionema source, ID `aionema.starlight` and plugin version `0.1.0-alpha.1`. [Manifest](https://github.com/Aionema/Aionema-SDK/blob/main/examples/starlight/manifest.json) · [Handlers](https://github.com/Aionema/Aionema-SDK/blob/main/examples/starlight/plugin.py)
2. Select **安装** (Install). Keep the defaults or adjust the greeting `greeting`, increment `step` and counter visibility `show_count`. Select **保存主体配置** (Save life settings) to save changes.
3. Review permissions for replies, storage, logs and read-only planner tools. Check the permission box, then select **授权并启用** (Authorize and enable).
4. Open **会话** (Chat) and send the following command in a fresh console conversation.

```text
/aionema.starlight:starlight Mira
```

With the defaults, the first reply reads “你好，Mira！ ✦ 1”. Send a new message with the same command and the count reaches 2. Another fresh conversation already has the same plugin configuration and starts its own count at 1.

Open **插件 → 已安装 → 查看详情 → 调试组件** (Installed → Details → Debug components). Select one component, enter synthetic input and choose **运行一次** (Run once). The component runs locally with your input, the saved settings and **empty temporary storage**. Results appear in the preview panel. Temporary data expires when the run ends.

| Component | Simulated input | Result with defaults |
| --- | --- | --- |
| Command `starlight` | `Mira` | A greeting with count 1 and a log entry about the update |
| Tool `count` | Leave blank | Returns 0 even if a live chat has collected stars |
| Event `observe` | `A synthetic observation` | Logs `Chat observation received.` without a text reply |

In chat, use `/plugin-id:command arguments`. A unique enabled command also accepts `/starlight Mira` or `/birthday`. Use the qualified form for duplicate names and for commands named `source` or `knowledge`, which the host reserves. Explicit commands go directly to their handler and bypass ordinary chat hooks. Tools and events without an explicit subscription run in the debugger. For live platforms, bind an external model to the life and grant the originating conversation permission to send. [Platform setup](platforms.en.md)

<a id="command-images"></a>

## Reply with a chart

Send `/sparkline 4 7 6 12 10 16` for a chart captioned with the first and last values. The [Sparkline example](https://github.com/Aionema/Aionema-SDK/blob/main/examples/sparkline/plugin.py) runs locally using the Python standard library. Enter 2–32 numbers separated by commas or spaces.

[Prepare and import the example](#native-package) · [Save the image and verify its SHA-256 with the SDK](https://github.com/Aionema/Aionema-SDK/blob/main/docs/guide.en.md#images)

Import and enable `demo.sparkline`. Open **Test a component**, enter `4 7 6 12 10 16`, and select **Run once** for a local preview. In chat the image and caption share one delivery. The console displays the image after confirmation. A plugin reply does not trigger vision processing or automatic sticker learning.

- Review `send.image` in the [manifest](https://github.com/Aionema/Aionema-SDK/blob/main/examples/sparkline/manifest.json). Captions also need `reply`. Emoji require `send.emoji`.
- One command may return one PNG, JPEG, GIF or WebP up to 2 MiB and 4096 pixels per side. The SDK checks the signature and size. The host decodes and validates the file. Supply encoded bytes directly. Paths and URLs are unsupported.
- [MaiBot v2](https://docs.maibot.chat/develop/plugin/api-reference) commands can call `await self.ctx.send.image(image_data, stream_id)` or `await self.ctx.send.emoji(emoji_data, stream_id)` with standard Base64 and the command’s `stream_id`. Emoji travel as images. Acceptance of a candidate leaves delivery pending. Check **Reply log** for confirmation.
- QQ uses an image segment in OneBot. Telegram uploads a photo, animation or document according to format and limits captions to 1024 UTF-16 code units. [Platform setup](platforms.en.md) · [Local delivery verification](research.en.md#command-images)

<a id="plugin-history"></a>

## Catch up on a conversation

The group agreed to visit North Ridge on Saturday. Did anyone settle on a meeting place? Enable the [Catch up example](https://github.com/Aionema/Aionema-SDK/blob/main/examples/catchup/plugin.py) and send `/catchup`. It reads up to twelve recent lines in this chat and asks the [assigned model](#model-service) to distinguish decisions from suggestions in two sentences. Without a model or visible history, it stays silent.

[Prepare and import the example](#native-package) · [Simulate history and model responses in the SDK](https://github.com/Aionema/Aionema-SDK/blob/main/docs/guide.en.md#services)

Import and enable `demo.catchup`. Open **Test a component**. In **Sample chat**, switch between member and Life roles, add, edit or remove messages and enter a mock model response. Select **Run once**. The debugger uses only these samples. Send the command in **Chat** for a real generation, which may incur provider charges.

| [Manifest permission](https://github.com/Aionema/Aionema-SDK/blob/main/examples/catchup/manifest.json) | Command service |
| --- | --- |
| `message.get_recent` | Read recent lines once per command, oldest first. Entries contain a role, text and the local record time. |
| `message.build_readable` | Format the supplied lines locally. Requires the read permission as well. |

- **Scope.** Only the triggering source and topic, before the command. Request 1–100 lines. The host returns up to 32 texts from the past 24 hours, totaling up to 16 KiB. Only ordinary messages and delivered replies qualify. Disabled and receive-only inputs, imported archives, commands, confidential, recalled and superseded messages and answers with invalid sources are excluded. The service omits account IDs and attachments. Message text may contain personal information.
- **Changes to sources.** **Reply log** shows the number of lines read and the number of Life replies. The host tracks dependencies of command results and retained plugin data. Recall invalidates dependent queued replies and storage. With generation permission, the plugin can send the selected texts to the assigned provider. [Check recall and erasure](research.en.md#plugin-history)
- **MaiBot v2.** Supported [message methods](https://docs.maibot.chat/develop/plugin/api-reference) include `await self.ctx.message.get_recent(chat_id, limit=20)` and `await self.ctx.message.build_readable(rows)`. Pass the current `chat_id` supplied to the command. Use `filter_mai=True` to omit the Life’s replies. Entries include `processed_plain_text`, a timestamp and an invocation-local ID. Formatting uses the supplied list with role labels in place of real names. Global queries and arbitrary time ranges are unavailable.

<a id="model-service"></a>

## Write a field note with a command

Try `/fieldnote Two swifts above the river` with the [Field note example](https://github.com/Aionema/Aionema-SDK/blob/main/examples/fieldnote/plugin.py). It sends the observation after the command and one writing instruction to the Life’s assigned planner. The model receives the plugin’s prompt. Aionema appends no chat transcript or personality record.

[Prepare and import the example](#native-package) · [Supply a mock answer in the SDK](https://github.com/Aionema/Aionema-SDK/blob/main/docs/guide.en.md#services)

Import the package and enable `demo.fieldnote`. In **Test a component**, enter the observation and a mock response to preview the result. For a live answer, [assign a planner](providers.en.md#switch-model) under **Model services** and send the full command in **Chat**. This example stays silent with an empty observation or no bound model. Live commands can incur provider charges. The console debugger and SDK `run` use a mock model.

| [Manifest permission](https://github.com/Aionema/Aionema-SDK/blob/main/examples/fieldnote/manifest.json) | Use in a command |
| --- | --- |
| `llm.get_available_models` | List the assigned model ID. An empty list means no model is bound. |
| `llm.generate` | Request at most one generation from the assigned model per command. |
| `reply` | Propose the generated or edited text as a reply of up to 4096 UTF-8 bytes. |

Pass a string or 1–32 messages with `role` and `content`. An optional initial `system` message may precede the `user` and `assistant` messages. End with a `user` message. Content totals up to 16 KiB. Choose a temperature from 0 to 2 or lower the output limit. Other parameters follow the assigned profile. The host returns up to 16 KiB of generated text and keeps credentials private. Provider timeouts are separate from the five-second plugin deadline.

The adapter supports these two [MaiBot v2 model methods](https://docs.maibot.chat/develop/plugin/api-reference). Use `await self.ctx.llm.get_available_models()` or `await self.ctx.llm.generate(...)` and declare each method used in `_manifest.json`. On success, `success` is true, `model` and `model_name` contain the assigned ID, and `reasoning` is empty. Only explicit commands receive these services. Hooks, subscriptions and planner tools cannot trigger another generation.

The host checks the command and the sources behind its plugin storage. An explicit confidentiality request blocks this model path. Changes to the relevant grant, settings or source can invalidate an in-flight result. Strict scheduling requires a token counter and sufficient budget. Review the call and final delivery in **Reply log** or [reproduce the accounting checks](research.en.md#model-service).

<a id="planner-tools"></a>

## Let the planner look something up

Native planner tools are available in the `alpha.25` source build. The deployer approves a version for the whole Life. Each source keeps its own plugin data.

1. Bind a [daily planner](providers.en.md) and enable Starlight as described above. Send `/starlight Mira`, then ask “How many stars have we collected here? Check the Starlight counter.” The planner may choose `count` or answer without a tool.
2. Open **Chat → Reply log** to see the tool, outcome, model request count and known tokens. The first request decides what to look up. A successful read sends the result to the same model in a second request. That model can answer in its own words or stay silent. Both calls can incur charges. The host never posts raw tool output directly.
3. Ask in another chat to check that counters stay separate. The debugger uses temporary empty storage, so its `count` preview still returns `0`. Disable the plugin to stop automatic use.

**Try the distance converter.** Review the [manifest](https://github.com/Aionema/Aionema-SDK/blob/main/examples/units/manifest.json) and [handler](https://github.com/Aionema/Aionema-SDK/blob/main/examples/units/plugin.py), [import `units.aionema-plugin`](#native-package) and find `demo.units`. After installation and authorization, select `convert_distance` in the component debugger. Enter `{"value":5,"unit":"km"}` and expect `3.11 mi`. Debugging runs the tool locally. For a full model turn, ask “Use the distance converter to find out how many miles are in 5 km.”

- `planner_tool` lets the planner call [native tools with declared parameters](https://github.com/Aionema/Aionema-SDK/blob/main/docs/guide.en.md#tools). The console can prefill the debugger from `argument_example`. Live requests omit this example. Tools without parameter declarations and current MaiBot bridge tools remain manual.
- Tools receive their own settings and any authorized read-only storage for this source. They return up to 4096 UTF-8 bytes of nonblank text to the model. The host rejects storage updates and logs from planner tools. The Python process retains the operating account’s file and network access.
- Ordinary planning offers up to 32 tools in plugin ID and component name order, with up to 32 KiB of descriptions and schemas. Personal recall, confidential messages, turns using shared material from other chats, control commands and scheduled messages omit tools. Invalid arguments, tool failures, grant changes, exhausted budgets and repeated tool requests stop the turn. [Check planning and usage](research.en.md#planner-tools)

## Install a MaiBot plugin

1. Select **同步 MaiBot 目录** (Sync MaiBot catalog). Aionema fetches public metadata from [Mai-with-u/plugin-repo](https://github.com/Mai-with-u/plugin-repo). Search the local snapshot by name, ID, author, description or tag.
2. Choose **MaiBot** and **仅兼容** (Compatible only). Search for `birthday` or `生日`. Look for **生日快乐，麦麦**, the **规划前提示** badge and ID `github.sodacodesave.birthday-plugin`.
3. Select **安装**. Aionema fetches the pinned manifest, original `plugin.py` and any supported sibling modules, checks them locally and installs the plugin disabled. No MaiBot service, ZIP handling or source edits are required.
4. Set `birthday_month` and `birthday_day`, check the plugin’s own `plugin_enabled` switch, save and authorize the installation. In Chat, query the date and reminder status with the command below.

```text
/github.sodacodesave.birthday-plugin:birthday
```

To preview the birthday reminder, set the date to today on a test life, save `Star Day {month}/{day}` as `birthday_prompt_template` and run the **规划前提示** component with a synthetic message. In ordinary chat on the configured day, the hint goes to the external planner in `chat.plugin_hints`. The host adds a fixed instruction to treat these hints as optional suggestions for this turn. The model still decides whether to reply. There is no scheduled birthday message.

<a id="development-branches"></a>

### Try a branch-only plugin

1. In **Plugins → Marketplace**, choose **MaiBot** and filter by **Development branches**. The list shows branch-only entries with supported manifests and dependencies. Withdrawn, blocked and archived versions remain unavailable.
2. Open the details and choose **Pin current commit**. Aionema reads the default branch commit ID from GitHub and saves it for this Life. No plugin code is fetched or executed at this step.
3. Review the repository, commit, version ranges and permissions. Select **Inspect and install**. The host reads files at that exact commit, compares the manifest against the catalog and inspects the components statically. If the manifest changed, sync the catalog and pin again. New installations start disabled.
4. To check for changes, select **Pin latest commit**. Compare **Installed commit** with **Pinned commit**. A new commit can be installed even with the same version number. Only **Update to commit** replaces the code. Review permissions before enabling the update.

Each Life keeps its own pin. When a catalog sync changes the manifest, repository or withdrawal status, Aionema invalidates stale pins and disables installations that no longer qualify.

<a id="maibot-versions"></a>

### Find a plugin by host and SDK version

Choose **MaiBot** as the source. Search for `MaiBot 1.3`, `1.4.11` or `SDK 2.20` to find matched versions. Open the details to see **Adapter target** and both declared ranges. During an update, compare the installed target with the update target.

Aionema matches both inclusive ranges in the [v2 manifest](https://docs.maibot.chat/develop/plugin/manifest), `host_application` and `sdk`. It selects the newest eligible host, then the first published SDK supported by that host and the plugin. The version table covers MaiBot 1.3.0 through 1.3.19 and 1.4.0 through 1.4.11. The local adapter implements a subset of those interfaces. No MaiBot installation is needed. Native plugins use [Aionema-SDK](#native-package) independently.

| Example host range | Example SDK range | Selected pair |
| --- | --- | --- |
| 1.3.0 to 1.3.99 | 2.8.2 to 2.20.99 | [1.3.19](https://github.com/Mai-with-u/MaiBot/blob/c6429547af711555e3d4d1b8d04b413572cb616c/pyproject.toml) and 2.20.0 |
| 1.4.0 to 1.4.99 | 2.22.0 to 2.22.99 | [1.4.3](https://github.com/Mai-with-u/MaiBot/blob/e5391507531706a8bfce011d55ed94628039f2de/pyproject.toml) and 2.22.1 |
| 1.4.4 to 1.4.99 | 2.23.0 to 2.24.99 | [1.4.11](https://github.com/Mai-with-u/MaiBot/blob/efa9bdfd15db291ffd4d1b861fa9b8bcd3f65b9c/pyproject.toml) and 2.24.0 |

The adapter exposes `maibot_sdk.__version__` and supports importing `HookResult` from SDK 2.22.0 onward. Actual APIs and dependencies undergo separate checks. Inspection, invocation, updates and renewed authorization use the pinned pair. The details explain missing, reversed or unsupported ranges. Withdrawn, blocked and archived releases remain unavailable.

<a id="maibot-rpc"></a>

### Troubleshoot adapter communication

Check **Adapter target** and **Adapter protocol** in the MaiBot plugin details. Live invocations use MessagePack RPC 1.0.0. The bundled codec runs on Python 3.10+ over private pipes between the host and one worker. This needs no extra port, MaiBot service or separate `msgpack` installation.

- **Handshake or registration failed.** Compare the installed commit, plugin version and components. The host checks registration against the inspected declarations before sharing command, hook, tool or event inputs.
- **Invocation failed.** Reproduce the issue with synthetic inputs in **Test a component**. The worker has five seconds of execution time. Model service time is separate. Only authorized commands can request a scoped chat window and an assigned model generation, once each.
- **Shutdown failed.** The host discards the candidate. Check **Reply log** for usage and delivery status. A provider may still charge for a completed request. Native plugins continue using [native protocol 1](https://github.com/Aionema/Aionema-SDK/blob/main/docs/protocol.md). [Reproduce the adapter checks](research.en.md#maibot-rpc)

### Verified upstream releases

The links point to the exact source revisions exercised with synthetic input. A badge covers the listed behavior for that release. A newer release needs its own check.

| Search term and original release | Console badge | What you can reproduce |
| --- | --- | --- |
| [生日快乐，麦麦 1.1.0](https://github.com/SodaCodeSave/MaiBot-Birthday-Plugin/blob/f6a9cb489595a29ad10ea3827923cf94b4d4d06f/plugin.py) | 规划前提示 | `/birthday` queries the date. A separate hook adds a hint on the configured day. |
| [不要只说不干 1.0.4](https://github.com/cateyemizuki/cateye_filter_assistant/blob/0b119fba7b00eb3cea8947cc4df239110a421a2d/plugin.py) · [filter_core.py](https://github.com/cateyemizuki/cateye_filter_assistant/blob/0b119fba7b00eb3cea8947cc4df239110a421a2d/filter_core.py) | 历史筛选 | Enable `plugin_enabled` and `filter_strip_assistant_messages`. Debug `user,assistant,user,assistant`. It omits positions `[1,3]` using roles alone. The original history stays intact. |
| [属于是猎杀者 1.0.1](https://github.com/MorphieEndless/maibot-shuyushi-slayer/blob/3547ba6093206f26da53d219064efa470825f085/plugin.py) | 发送前处理 | Set `slayer_kill_ratio` to `1.0` and debug `属于是，积分成功`. The result is `积分成功`. Values from 0 to 1 control the probability of removal. |
| [恕我直言 · Side Reply Channel 0.2.0](https://github.com/yufei-pan/maibot-side-reply-channel/blob/068cb989a7eb0ac5ef71ac956b52cc9e536f2346/plugin.py) | 工具模拟 | Run `side_reply` with `Mira` in the debugger. You see a text candidate only. No platform receipt or entry in the life’s chat history is created. |

If sync fails, the last successful local snapshot remains searchable. Clear **仅兼容** to see why a release is missing. **可检查** (Eligible for inspection) offers **检查并安装** (Check and install). **可试运行** (Ready to test) means static checks passed and behavior still needs verification. **未验证**, **不兼容** and **已撤下** entries are listed for reference only. A successful refresh disables an upstream installation if its source, commit or version no longer matches an eligible release.

The adapter recognizes selected v2 declarations, including nested settings and relative imports of up to eight sibling Python modules. Each source file is limited to 128 KiB and combined source to 512 KiB. Check the extra file names and SHA-256 values in Details after installation. Supported blocking hooks map `maisaka.planner.before_request` to role filtering, `maisaka.replyer.before_request` to a planning hint, `maisaka.reply.before_post_process` or `maisaka.replyer.before_post_process` to reply editing and `send_service.before_send` to outgoing text. Inspect the installed components. [Declared Python packages](#dependencies) can be installed separately per release. Plugin-to-plugin dependencies, private host APIs, custom databases, other hook interfaces, adapters and WebUI extensions are outside this support. Each call starts a fresh process, so module state and timers do not carry over.

For supported blocking [MaiBot hooks](https://docs.maibot.chat/develop/plugin/hooks), an omitted or empty name uses the method name. At either text editing stage, returning `{"action":"abort"}` stops the chain and withholds the reply. A reason in `custom_result` never becomes a message. Positive `timeout_ms` values can shorten the wait for async handlers. The host still caps the entire worker at five seconds. Host failure handling takes precedence over upstream error policies. See [read-only subscriptions](#subscriptions) for observer support.

## Manage installed plugins

| Action | Effect on this life |
| --- | --- |
| Save configuration, disable or re-enable | All conversations use the new setting. Each conversation retains its own plugin data. Disabling stops automatic hooks and manual debugging. |
| Update | Check **New bundled SDK** and permissions under **可更新** (Updates). Updating loads the new defaults, disables the plugin and clears its data across conversations. |
| Roll back a native plugin | When a previous version is available, rollback restores its code and configuration. The plugin stays disabled and its data starts fresh. |
| Uninstall | Select **卸载** (Uninstall) in Details and confirm. This removes the installation and its conversation data for this life. |

After an update or rollback, review the configuration and permissions before enabling the plugin again. If the version or authorization changes, select **重新读取** (Reload) and review the current state.

## Develop a native plugin

Follow the [Aionema-SDK quickstart](https://github.com/Aionema/Aionema-SDK/blob/main/README.en.md) to create `demo.hello` with Python 3.10+, simulate a greeting and package it in a separate project. You can develop without running Aionema or connecting a chat account. The [developer guide](https://github.com/Aionema/Aionema-SDK/blob/main/docs/guide.en.md) covers all 11 templates, permissions, configuration, tests, troubleshooting and releases.

[Import `hello.aionema-plugin`](#native-package), find `demo.hello`, install and authorize it. Send `/demo.hello:hello Mira` in a test chat. With default settings expect `Hello, Mira!`. Choose your own plugin ID. The `aionema.` prefix and verified upstream IDs are reserved.

The console supports text, integers, booleans, numbers and string lists. Enter a JSON array such as `["[draft]","[internal]"]` or `[]` to clear it. A list can contain up to 64 strings of 256 UTF-8 bytes each. A full configuration allows up to 16 settings and 128 KiB of JSON. [Settings and storage examples](https://github.com/Aionema/Aionema-SDK/blob/main/docs/guide.en.md#settings)


| Capability | Usage and limits |
| --- | --- |
| `send.image` · `send.emoji` | [Return one image from a command](#command-images). A caption requires `reply`. |
| `message.get_recent` · `message.build_readable` | [Read a bounded window of this chat and format the lines locally](#plugin-history). |
| `llm.get_available_models` · `llm.generate` | [Use the assigned model in a command](#model-service). Each method requires its own permission. |
| `planner_tool` | Allow native tools with `parameters` to return a read-only result to the planner. This result needs no `reply` permission. |
| `reply` | Return a text candidate from a command, manual tool or event. Input and output each allow up to 4096 UTF-8 bytes. |
| `storage` | Propose string values through `ctx.storage`. The limit is 32 keys, 1024 bytes per value and 16 KiB in total. |
| `log` | Call `ctx.log(...)` up to eight times per invocation, with up to 512 bytes per entry. |

<a id="catalog-filters"></a>

## Choose what to recall and which proposals to keep

In the `alpha.25` source build, the deployer can filter recall and proposed learning separately. For example, keep the definition of “Sandbox” in the catalog while hiding it from recommendations, and skip tentative proposals from the model.

1. Review the [manifest](https://github.com/Aionema/Aionema-SDK/blob/main/examples/filters/manifest.json) and [handlers](https://github.com/Aionema/Aionema-SDK/blob/main/examples/filters/plugin.py), then [prepare the example package](#native-package). Both [local filter simulations](https://github.com/Aionema/Aionema-SDK/blob/main/docs/guide.en.md#hooks) should return `"omit":[0]`.
2. In **Plugins → Import native plugin**, import `filters.aionema-plugin` and search for `demo.filters`. Install, review both permissions and enable it for this Life.
3. In **Test a component**, select **Recall filter** and **Run once**. The example keeps “Star gate” and skips “Sandbox”. Switch to **Learning filter** to skip “Blue tide · Tentative name for a night shift”. Edit, add or remove sample entries without writing to the catalog.
4. Check **Reply log** after a real turn. Each stage reports how many items it kept. The host revalidates proposals before committing them, so fewer entries may be written.

| Hook and matching capability | Input for this turn | Effect |
| --- | --- | --- |
| `filter_recall` | Up to nine eligible catalog and consolidated entries in this source. The same item version appears once. | Omit entries from both lists for this plan. Existing catalog entries and eligible chat history remain available. A hidden sticker cannot be sent. |
| `filter_learning` | Up to four source-checked proposals from the model with basis `inference`, excluding stickers. Person and memory details come from the speaker’s words. | Skip the selected proposals only. Direct definitions, repeated phrases and self-reports still follow [learning settings](chat.en.md#catalog-settings). |

Filter entries contain `kind`, `basis`, `label` and `detail`. Labels and details may quote the speaker. The filter receives no separate chat transcript, account fields, media, ledger identifiers or plugin storage. Handlers run by `order`, plugin ID and component name. Each sees only the remaining items. An empty list skips this stage in live chat.

Filters cannot add, rewrite or reorder entries, write storage or log content. A failed invocation or invalid result drops that stage’s list for the turn. Other processing can continue. [Research checks](research.en.md#catalog-filters)

## Try the four chat hooks

Review the [demo.hooks manifest](https://github.com/Aionema/Aionema-SDK/blob/main/examples/hooks/manifest.json) and [four handlers](https://github.com/Aionema/Aionema-SDK/blob/main/examples/hooks/plugin.py). [Prepare `hooks.aionema-plugin`](#native-package) or [simulate each stage in the standalone SDK](https://github.com/Aionema/Aionema-SDK/blob/main/docs/guide.en.md#hooks).

Import `hooks.aionema-plugin`, find `demo.hooks` and install it. Review **聊天钩子** (Chat hooks) and **组件** (Components) before authorizing it on a test life. In **调试组件**, run one row at a time with the default settings. The console uses comma-separated roles, while the CLI takes a JSON array. Only the CLI can simulate a group ID.

| Stage and required capability | Input available to the handler | Console input and expected preview |
| --- | --- | --- |
| 1. 历史筛选 `filter_history` | `ctx.roles` contains up to 64 `user` or `assistant` roles. `ctx.text` is empty. | `assistant,user,assistant` hides the first assistant turn, shown as **第 1 条（下标 0）**. The example keeps the most recent half, rounded up. |
| 2. 规划前提示 `before_plan` | `ctx.text` is the current message. Each handler can suggest one hint for the external planner. | `Ready?` adds `Answer the question first.` The local chat simulator skips this stage during ordinary chat. |
| 3. 回复后处理 `after_reply` | `ctx.text` is the proposed reply text. | `Assistant: Ready!` becomes `Ready!`. |
| 4. 发送前处理 `before_send` | `ctx.text` is the current outgoing text. Ordinary group chat also supplies `ctx.group_id`. Private chat and console debugging supply `None`. | `[draft] Ready!` is blocked. `Ready!` passes unchanged. The SDK group simulation blocks it only for the configured group. |

Within a stage the host sorts by ascending integer `order` (−100 to 100, default 0), then plugin ID and component name. Every history filter sees the roles left by the preceding filter. Each text editor receives the latest draft.

- Return `HookResult(omit=(0, 2))` to hide assistant positions 0 and 2 in the current history view. Positions must be strictly increasing and zero-based. User turns and the original ledger stay intact.
- In the `alpha.25` source build, if `filter_history` hides any history line, the host drops all [topic clues](chat.en.md#topic-clues) for that planning call and ignores any candidate number in the response.
- A planning hook returns a hint string or `None`. The host appends nonblank hints in order, up to 4096 UTF-8 bytes each and 8 KiB combined. They apply to the current request and do not become evidence.
- Either text hook can return `None` to preserve the draft, a replacement string to edit it or `HookResult.block()` to stop processing and withhold the whole reply. For a nonempty draft, a blank replacement is invalid. Hook text inputs and the outputs of these two editing stages are each limited to 16 KiB.

### Check the effect in ordinary chat

On a fresh test life using local console simulation, send `Hello` in Chat and check for the greeting beginning with `你好，我是`. Save `["你好，我是"]` as `blocked_terms` in `demo.hooks` and send a new `Hello`. The hook should withhold the greeting. Restore `["[draft]","[internal]"]` or disable the plugin and try again. This changes every conversation of that life. External models choose their own wording.

Automatic hooks run for eligible ordinary messages on the active life in conversations authorized to send. They skip explicit commands, withdrawn or superseded input, confidential turns and offline shadows. Hooks can affect this turn’s model view and draft. They cannot directly change the life’s personality, learning or memory, select media, change the destination, initiate a reply or override silence. They have no plugin storage access, even if a command in the same plugin uses storage. Logging requires `log`.

Each invocation has a **five-second timeout**. A history or planning hint failure stops the request. A catalog filter failure drops the affected candidate list. A failed reply edit withholds the draft. The host checks authorization, plugin revisions and the active hook set again before handoff. Disabling or reconfiguring a hook can invalidate an in-flight reply. If replies stop unexpectedly, disable the suspect plugin, check its settings and reproduce with synthetic input. Keep credentials and private conversations out of settings, examples and logs.

<a id="subscriptions"></a>

## Subscribe to messages and delivery updates

[Prepare and import](#native-package) [demo.observer](https://github.com/Aionema/Aionema-SDK/blob/main/examples/observer/plugin.py) to count incoming messages and check delivery outcomes. You can also [simulate both events with the standalone SDK](https://github.com/Aionema/Aionema-SDK/blob/main/docs/guide.en.md#events).

Install and enable it. Send `Hello` in the console, open the plugin details and choose **重新读取** (Refresh) in **事件订阅** (Subscriptions). A delivered reply adds one completion to each component. The debugger shows logs for simulations separately from automatic counts.

| Subscription and required capability | Trigger | Handler input |
| --- | --- | --- |
| `message_observed` | First commit of an eligible ordinary message | `ctx.text` holds just the current text, up to 16 KiB. |
| `delivery_recorded` | An attempted delivery reports an outcome or a pending one receives confirmation | `ctx.event.status` is `uncertain`, `delivered`, `rejected` or `suppressed`. The text is empty. |

Review the two components and their permissions in the [manifest](https://github.com/Aionema/Aionema-SDK/blob/main/examples/observer/manifest.json). Both subscriptions receive the platform, audience and two opaque IDs through `ctx.event`. The `message_id` links events for one message under the current grant. The `id` distinguishes the observation and each outcome. An `uncertain` delivery may later produce a `delivered` notification. Duplicate messages and repeated confirmations add no notifications.

Subscribers run in the background, have read-only access and return `None`. Use a chat hook to edit or hold a reply. Explicit commands, confidential inputs and withdrawn messages are excluded. The queue holds up to 128 pending calls and drops new work when full. The host checks sources and grants before execution. Restarts begin with an empty queue. The console reports completions, failures and drops for the current process and grant.

The adapter recognizes explicit non-intercepting `EventType.ON_MESSAGE` declarations. `EventType.AFTER_SEND` and observe-mode `send_service.after_send` receive confirmed deliveries only. Handlers must work with the available fields. See [MaiBot events](https://docs.maibot.chat/develop/plugin/event-handlers) and [hooks](https://docs.maibot.chat/develop/plugin/hooks).
