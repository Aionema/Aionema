# Plugin marketplace and Python SDK

[简体中文](plugins.zh-CN.md) · [Docs](../README.md) · [Deployment](deploy.en.md) · [Chat](chat.en.md)

For `main` and `0.1.0-alpha.25` with the native Python SDK `0.1.0-alpha.25` (Python package `0.1.0a25`). Try **Starlight 星光** for a command that keeps a counter, install a verified MaiBot release from the marketplace, or use [the four-hook example](#try-the-four-chat-hooks) to edit an ordinary reply.

## Installation and activation

Sign in to the [local console](http://127.0.0.1:8787) with the **deployer token**, wake the life, leave research mode and open **插件** (Plugins). The header identifies the life by name and LifeId. The deployer manages its plugins.

**One configuration applies to every current and future group and private chat for this life.** Each conversation keeps its own plugin data and sending permissions.

New installations start disabled. Review the version and permissions before granting access. Each plugin runs in a separate Python process with the file and network access of the Aionema system account. Enabled hooks apply to the next ordinary chat turn.

Running plugins and installing MaiBot releases require **Python 3.10 or later**. Docker includes Python. Native deployments search `PATH` or use the absolute path specified by `AIONEMA_PLUGIN_PYTHON`. Restart the service after changing interpreters.

<a id="dependencies"></a>

## Prepare private Python packages

The `alpha.25` source build gives each installed release its own package directory. Two plugins in one Life can use different versions of the same library. Plugins with no dependencies can proceed straight to activation.

1. Open a plugin as the deployer. Review package names and ranges under **Private Python packages**. Installation leaves the plugin disabled. Setup needs pip 22.2 or newer in the selected Python interpreter.
2. **For offline setup**, set `AIONEMA_PLUGIN_WHEELHOUSE` to an absolute directory path before starting Aionema. Include compatible wheels and all transitive dependencies. Select **Prepare local packages**. A missing wheel stops setup. Without a local directory, you can explicitly allow PyPI access for this request, then select **Prepare from PyPI**. That sends package queries to the index and downloads matching wheels.
3. Expand **Installed packages**. Review versions, source and wheel SHA-256 digests before enabling the plugin for this Life. Failed setup leaves the previous environment intact. If you change interpreters or the files are missing or modified, disable the plugin and select **Rebuild packages**.
4. An update needs fresh preparation and authorization. A native rollback can reuse the previous environment. Uninstall removes current and retained package directories. Separate import paths isolate dependency versions. The process still has the host account’s file and network access.

**Try the offline compass.** From `sdk/python`, run the following commands. The [builder](../../sdk/python/examples/compass/build_wheels.py) creates two versions of an example library and one shared dependency in a new directory. The [manifest](../../sdk/python/examples/compass/manifest.json) selects 1.x. Its [handler](../../sdk/python/examples/compass/plugin.py) returns `NE` for `45`.

```sh
python3 examples/compass/build_wheels.py compass-wheels
python3 -m aionema_plugin check examples/compass
python3 -m aionema_plugin run examples/compass --wheelhouse compass-wheels --text 45
python3 -m aionema_plugin pack examples/compass -o compass.aionema-plugin
```

Set the environment variable above to the absolute path of the new directory, start Aionema and import the package. Search for `demo.compass`, prepare local packages, authorize and enable it. Send `/compass 45` in chat.

**Manifest format.** Use `"dependencies":[{"type":"python_package","name":"aionema-example-bearing","version_spec":">=1.0,<2","local_only":true}]` in a native manifest. Version comparisons are optional. Set `local_only` to require local wheels. Declare up to 16 distinct package names. The bridge recognizes [MaiBot v2 Python package requirements](https://docs.maibot.chat/en/develop/plugin/manifest) and treats plugin-to-plugin dependencies separately.

Setup accepts wheels only. It excludes source builds, VCS references, direct URLs, installer commands and system tools. The timeout is 120 seconds. Each environment supports up to 128 resolved packages, 256 MiB and 30,000 filesystem entries. Where import names differ from distribution names, the bridge maps known aliases only.

## Compare chat and debugging with Starlight

1. In **插件 → 市场** (Marketplace), search for `starlight`. No catalog sync is needed. Open **查看详情** (Details) and check the Aionema source, ID `aionema.starlight` and version `0.1.0-alpha.25`.
2. Select **安装** (Install). Keep the defaults or adjust the greeting `greeting`, increment `step` and counter visibility `show_count`. Select **保存主体配置** (Save life settings) to save changes.
3. Review the reply, storage and logging permissions. Check the permission box, then select **授权并启用** (Authorize and enable).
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

Send `/sparkline 4 7 6 12 10 16` for a chart captioned with the first and last values. The [Sparkline example](../../sdk/python/examples/sparkline/plugin.py) runs locally using the Python standard library. Enter 2–32 numbers separated by commas or spaces.

From the `alpha.25` source root, save an image with `--image-out`. The console prints the size and SHA-256. Choose a new filename on each run.

```sh
cd sdk/python
python3 -m aionema_plugin run examples/sparkline --text "4 7 6 12 10 16" --image-out chart.png
python3 -m aionema_plugin pack examples/sparkline -o sparkline.aionema-plugin
```

Import and enable `demo.sparkline`. Open **Test a component**, enter `4 7 6 12 10 16`, and select **Run once** for a local preview. In chat the image and caption share one delivery. The console displays the image after confirmation. A plugin reply does not trigger vision processing or automatic sticker learning.

- Declare `send.image` in the [manifest](../../sdk/python/examples/sparkline/manifest.json) and return `Image(encoded_bytes, caption="4 → 16")` from the command. Captions also need `reply`. For `Image(encoded_bytes, kind="emoji")`, declare `send.emoji`.
- One command may return one PNG, JPEG, GIF or WebP up to 2 MiB and 4096 pixels per side. The SDK checks the signature and size. The host decodes and validates the file. Supply encoded bytes directly. Paths and URLs are unsupported.
- [MaiBot v2](https://docs.maibot.chat/develop/plugin/api-reference) commands can call `await self.ctx.send.image(image_data, stream_id)` or `await self.ctx.send.emoji(emoji_data, stream_id)` with standard Base64 and the command’s `stream_id`. Emoji travel as images. Acceptance of a candidate leaves delivery pending. Check **Reply log** for confirmation.
- QQ uses an image segment in OneBot. Telegram uploads a photo, animation or document according to format and limits captions to 1024 UTF-16 code units. [Platform setup](platforms.en.md) · [Local delivery verification](research.en.md#command-images)

<a id="plugin-history"></a>

## Catch up on a conversation

The group agreed to visit North Ridge on Saturday. Did anyone settle on a meeting place? Enable the [Catch up example](../../sdk/python/examples/catchup/plugin.py) and send `/catchup`. It reads up to twelve recent lines in this chat and asks the [assigned model](#model-service) to distinguish decisions from suggestions in two sentences. Without a model or visible history, it stays silent.

Start at the root of the `alpha.25` source tree with a mock exchange and response.

```sh
cd sdk/python
python3 -m aionema_plugin run examples/catchup --history '[{"role":"user","text":"North Ridge this Saturday."},{"role":"assistant","text":"Meet by the bridge at seven?"}]' --model-response "Saturday at North Ridge is confirmed. The time and meeting point are open."
python3 -m aionema_plugin pack examples/catchup -o catchup.aionema-plugin
```

Import and enable `demo.catchup`. Open **Test a component**. In **Sample chat**, switch between member and Life roles, add, edit or remove messages and enter a mock model response. Select **Run once**. The debugger uses only these samples. Send the command in **Chat** for a real generation, which may incur provider charges.

| [Manifest permission](../../sdk/python/examples/catchup/manifest.json) | Command service |
| --- | --- |
| `message.get_recent` | Call `ctx.message.get_recent(limit=20, hours=24, include_replies=True)` once per command. The immutable tuple is ordered oldest first. Entries carry `role`, `text` and `at_ms` (local record time in Unix milliseconds). |
| `message.build_readable` | `ctx.message.build_readable(rows)` formats the supplied lines locally. Also declare the read permission. |

- **Scope.** Only the triggering source and topic, before the command. Request 1–100 lines. The host returns up to 32 texts from the past 24 hours, totaling up to 16 KiB. Only ordinary messages and delivered replies qualify. Disabled and receive-only inputs, imported archives, commands, confidential, recalled and superseded messages and answers with invalid sources are excluded. The service omits account IDs and attachments. Message text may contain personal information.
- **Changes to sources.** **Reply log** shows the number of lines read and the number of Life replies. The host tracks dependencies of command results and retained plugin data. Recall invalidates dependent queued replies and storage. With generation permission, the plugin can send the selected texts to the assigned provider. [Check recall and erasure](research.en.md#plugin-history)
- **MaiBot v2.** Supported [message methods](https://docs.maibot.chat/develop/plugin/api-reference) include `await self.ctx.message.get_recent(chat_id, limit=20)` and `await self.ctx.message.build_readable(rows)`. Pass the current `chat_id` supplied to the command. Use `filter_mai=True` to omit the Life’s replies. Entries include `processed_plain_text`, a timestamp and an invocation-local ID. Formatting uses the supplied list with role labels in place of real names. Global queries and arbitrary time ranges are unavailable.

<a id="model-service"></a>

## Write a field note with a command

Try `/fieldnote Two swifts above the river` with the [Field note example](../../sdk/python/examples/fieldnote/plugin.py) in the `alpha.25` source tree. It sends the observation after the command and one writing instruction to the Life’s assigned planner. The model receives the plugin’s prompt. Aionema appends no chat transcript or personality record.

Start with a fixed answer from the repository root.

```sh
cd sdk/python
python3 -m aionema_plugin run examples/fieldnote --text "Two swifts, river" --model-response "Two swifts above the river."
python3 -m aionema_plugin pack examples/fieldnote -o fieldnote.aionema-plugin
```

Import the package and enable `demo.fieldnote`. In **Test a component**, enter the observation and a mock response to preview the result. For a live answer, [assign a planner](providers.en.md#switch-model) under **Model services** and send the full command in **Chat**. This example stays silent with an empty observation or no bound model. Live commands can incur provider charges. The console debugger and SDK `run` use a mock model.

| [Manifest permission](../../sdk/python/examples/fieldnote/manifest.json) | Use in a command |
| --- | --- |
| `llm.get_available_models` | `ctx.llm.get_available_models()` returns a list containing the assigned model ID or an empty list if unbound. |
| `llm.generate` | Call `ctx.llm.generate(prompt, model="", temperature=None, max_tokens=None)` once. Leave the model empty or supply that exact ID. |
| `reply` | Return `result["response"]` or edited text as a candidate of up to 4096 UTF-8 bytes. |

Pass a string or 1–32 messages with `role` and `content`. An optional initial `system` message may precede the `user` and `assistant` messages. End with a `user` message. Content totals up to 16 KiB. Choose a temperature from 0 to 2 or lower the output limit. Other parameters follow the assigned profile. The host returns up to 16 KiB of generated text and keeps credentials private. Provider timeouts are separate from the five-second plugin deadline.

The adapter supports these two [MaiBot v2 model methods](https://docs.maibot.chat/develop/plugin/api-reference). Use `await self.ctx.llm.get_available_models()` or `await self.ctx.llm.generate(...)` and declare each method used in `_manifest.json`. On success, `success` is true, `model` and `model_name` contain the assigned ID, and `reasoning` is empty. Only explicit commands receive these services. Hooks, subscriptions and planner tools cannot trigger another generation.

The host checks the command and the sources behind its plugin storage. An explicit confidentiality request blocks this model path. Changes to the relevant grant, settings or source can invalidate an in-flight result. Strict scheduling requires a token counter and sufficient budget. Review the call and final delivery in **Reply log** or [reproduce the accounting checks](research.en.md#model-service).

<a id="planner-tools"></a>

## Let the planner look something up

Native planner tools are available in the `alpha.25` source build. The deployer approves a version for the whole Life. Each source keeps its own plugin data.

1. Bind a [daily planner](providers.en.md) and enable Starlight as described above. Send `/starlight Mira`, then ask “How many stars have we collected here? Check the Starlight counter.” The planner may choose `count` or answer without a tool.
2. Open **Chat → Reply log** to see the tool, outcome, model request count and known tokens. The first request decides what to look up. A successful read sends the result to the same model in a second request. That model can answer in its own words or stay silent. Both calls can incur charges. The host never posts raw tool output directly.
3. Ask in another chat to check that counters stay separate. The debugger uses temporary empty storage, so its `count` preview still returns `0`. Disable the plugin to stop automatic use.

**Build a tool with parameters.** From `sdk/python`, compare the [distance manifest](../../sdk/python/examples/units/manifest.json) and [handler](../../sdk/python/examples/units/plugin.py), then run these commands locally.

```sh
python3 -m aionema_plugin check examples/units
python3 -m aionema_plugin run examples/units --kind tool --name convert_distance --arguments '{"value":5,"unit":"km"}'
python3 -m aionema_plugin pack examples/units -o units.aionema-plugin
```

The second command should return `3.11 mi` in `text`. Import the package, search for `demo.units`, install it and review the grant. After enabling it, select `convert_distance` in the component debugger and try `{"value":5,"unit":"km"}`. Debugging runs the tool locally. To try the full model flow, ask “Use the distance converter to find out how many miles are in 5 km.”

- Declare `planner_tool` in the manifest and add `parameters` to a `kind: "tool"` component. Use `[]` for zero arguments. Add an optional `argument_example` object matching the schema to prefill the debugger. Live requests omit this example. Legacy tools without this field and current MaiBot bridge tools remain manual.
- Each tool accepts up to 12 parameters. Provide a unique `name`, a `kind`, a `description` of up to 200 UTF-8 bytes and a boolean `required` for each one. Names start with a lowercase ASCII letter and contain up to 48 lowercase letters, digits or underscores. Types are `text` (up to 1024 bytes), `integer` (signed 64-bit), `number` (finite) and `boolean`. The argument object allows up to 4096 bytes and no extra fields.
- A handler such as `@plugin.tool("convert_distance")` reads `ctx.arguments`. It receives its own settings and, if authorized, a read-only snapshot of its storage for this source. `ctx.text` is empty. Return nonblank text of up to 4096 UTF-8 bytes. Tool reads cannot submit storage updates or logs. These limits apply to the host interface. The Python process retains the operating account’s file and network access.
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
| Update | Review the new permissions under **可更新** (Updates). Updating loads the new defaults, disables the plugin and clears its data across conversations. |
| Roll back a native plugin | When a previous version is available, rollback restores its code and configuration. The plugin stays disabled and its data starts fresh. |
| Uninstall | Select **卸载** (Uninstall) in Details and confirm. This removes the installation and its conversation data for this life. |

After an update or rollback, review the configuration and permissions before enabling the plugin again. If the version or authorization changes, select **重新读取** (Reload) and review the current state.

## Develop a native plugin

Start at the root of the repository or the extracted one-click package. The SDK uses the Python standard library for checking and packaging. Run it directly from [sdk/python](../../sdk/python/). If your interpreter is named `python`, use that command after checking it is Python 3.10 or later.

```sh
cd sdk/python
python3 -m aionema_plugin new hello --id demo.hello
python3 -m aionema_plugin check hello
python3 -m aionema_plugin pack hello -o hello.aionema-plugin
python3 -m aionema_plugin check hello.aionema-plugin
python3 -m aionema_plugin run hello.aionema-plugin --kind command --name hello --text Mira
```

`new` creates `manifest.json` and `plugin.py`. Both `check` and `pack` inspect the manifest, syntax and component declarations without importing the plugin. Choose a fresh output filename when packing. `run` executes the code. The generated example returns `Hello, Mira!`. In **插件 → 导入原生包** (Import native package), select `hello.aionema-plugin`, then **导入本机目录** (Import into local catalog). Search for `demo.hello`, install it, authorize it and test `/demo.hello:hello Mira`.

A native package is UTF-8 JSON with `manifest` and `code` fields. The upload limit is **512 KiB**, with up to 128 KiB for the single Python source file. New plugins start at `0.1.0-alpha.1`. Increment the version when changing code or the manifest under the same ID, for example to `0.1.0-alpha.2`. Use your own ID. The `aionema.` prefix and verified upstream IDs are reserved.

See the Starlight [manifest](../../sdk/python/examples/starlight/manifest.json) and [handlers](../../sdk/python/examples/starlight/plugin.py). The manifest format is `aionema.plugin.v1`. Each declared component must match a synchronous function registered with `@plugin.command`, `@plugin.tool`, `@plugin.event` or `@plugin.hook`.

```sh
python3 -m aionema_plugin check examples/starlight
python3 -m aionema_plugin run examples/starlight --name starlight --text Mira --config '{"greeting":"Hello","step":3}'
python3 -m aionema_plugin run examples/starlight --kind tool --name count --storage '{"count":"3"}'
python3 -m aionema_plugin run examples/starlight --kind event --name observe --text "A synthetic observation"
```

Each invocation runs independently. The tool returns 3 because you supplied it through `--storage`. Commands receive text in `ctx.text`. Planner tools receive typed values in `ctx.arguments`. Settings support `text` (1024 UTF-8 bytes), `integer` (signed 32-bit), `boolean`, `number` (finite) and `strings`. Use matching accessors such as `ctx.config.number("keep_ratio")` and `ctx.config.strings("blocked_terms")`. String lists arrive as immutable tuples. In the console, enter a JSON array such as `["[draft]","[internal]"]` or `[]` to clear it. Up to 64 strings of 256 UTF-8 bytes each are allowed. The complete configuration can contain up to 16 settings and 128 KiB of JSON.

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

1. From `sdk/python`, review the [manifest](../../sdk/python/examples/filters/manifest.json) and [handlers](../../sdk/python/examples/filters/plugin.py). Run the commands below. Each simulation returns `"omit":[0]`.
2. In **Plugins → Import native plugin**, import `filters.aionema-plugin` and search for `demo.filters`. Install, review both permissions and enable it for this Life.
3. In **Test a component**, select **Recall filter** and **Run once**. The example keeps “Star gate” and skips “Sandbox”. Switch to **Learning filter** to skip “Blue tide · Tentative name for a night shift”. Edit, add or remove sample entries without writing to the catalog.
4. Check **Reply log** after a real turn. Each stage reports how many items it kept. The host revalidates proposals before committing them, so fewer entries may be written.

```sh
python3 -m aionema_plugin check examples/filters
python3 -m aionema_plugin pack examples/filters -o filters.aionema-plugin
python3 -m aionema_plugin run examples/filters --kind filter_recall --candidates '[{"kind":"jargon","basis":"observation","label":"Sandbox","detail":"Temporary room"}]'
python3 -m aionema_plugin run examples/filters --kind filter_learning --candidates '[{"kind":"jargon","basis":"inference","label":"Blue tide","detail":"Tentative term"}]'
```

| Hook and matching capability | Input for this turn | Effect |
| --- | --- | --- |
| `filter_recall` | Up to nine eligible catalog and consolidated entries in this source. The same item version appears once. | Omit entries from both lists for this plan. Existing catalog entries and eligible chat history remain available. A hidden sticker cannot be sent. |
| `filter_learning` | Up to four source-checked proposals from the model with basis `inference`, excluding stickers. Person and memory details come from the speaker’s words. | Skip the selected proposals only. Direct definitions, repeated phrases and self-reports still follow [learning settings](chat.en.md#catalog-settings). |

`ctx.candidates` is a read-only tuple. Each entry has `kind`, `basis`, `label` and `detail`. Labels and details may contain the speaker’s exact words. The filter receives no separate chat transcript, account fields, media, ledger identifiers or plugin storage. Return `None` to keep all entries or `HookResult(omit=(0, 2))` to skip the first and third entries. Indices start at zero and must be strictly increasing. Handlers run by `order`, plugin ID and component name. Each sees only the remaining items. An empty list skips this stage in live chat.

Filters cannot add, rewrite or reorder entries, write storage or log content. A failed invocation or invalid result drops that stage’s list for the turn. Other processing can continue. [Research checks](research.en.md#catalog-filters)

## Try the four chat hooks

From `sdk/python`, inspect the [demo.hooks manifest](../../sdk/python/examples/hooks/manifest.json) and [four handlers](../../sdk/python/examples/hooks/plugin.py), then run these independent simulations. They use synthetic inputs and do not require a running host.

```sh
python3 -m aionema_plugin check examples/hooks
python3 -m aionema_plugin pack examples/hooks -o hooks.aionema-plugin
python3 -m aionema_plugin run hooks.aionema-plugin --kind filter_history --roles '["assistant","user","assistant"]'
python3 -m aionema_plugin run hooks.aionema-plugin --kind before_plan --text 'Ready?'
python3 -m aionema_plugin run hooks.aionema-plugin --kind after_reply --text 'Assistant: Ready!'
python3 -m aionema_plugin run hooks.aionema-plugin --kind before_send --text '[draft] Ready!'
python3 -m aionema_plugin run hooks.aionema-plugin --kind before_send --text 'Ready!' --group-id 7 --config '{"muted_groups":["7"]}'
```

Import `hooks.aionema-plugin`, find `demo.hooks` and install it. Review **聊天钩子** (Chat hooks) and **组件** (Components) before authorizing it on a test life. In **调试组件**, run one row at a time with the default settings. The console uses comma-separated roles, while the CLI takes a JSON array. Only the CLI can simulate a group ID.

| Stage and required capability | Input available to the handler | Console input and expected preview |
| --- | --- | --- |
| 1. 历史筛选 `filter_history` | `ctx.roles` contains up to 64 `user` or `assistant` roles. `ctx.text` is empty. | `assistant,user,assistant` hides the first assistant turn, shown as **第 1 条（下标 0）**. The example keeps the most recent half, rounded up. |
| 2. 规划前提示 `before_plan` | `ctx.text` is the current message. Each handler can suggest one hint for the external planner. | `Ready?` adds `Answer the question first.` The local chat simulator skips this stage during ordinary chat. |
| 3. 回复后处理 `after_reply` | `ctx.text` is the proposed reply text. | `Assistant: Ready!` becomes `Ready!`. |
| 4. 发送前处理 `before_send` | `ctx.text` is the current outgoing text. Ordinary group chat also supplies `ctx.group_id`. Private chat and console debugging supply `None`. | `[draft] Ready!` is blocked. `Ready!` passes unchanged. The final CLI example blocks it only for the configured group. |

Register each hook with a literal stage and name, for example `@plugin.hook("before_send", "guard_send", order=10)`. Declare the same `kind`, `name` and `order` plus a `description` in the manifest and add `before_send` to `capabilities`. Within a stage the host sorts by ascending integer `order` (−100 to 100, default 0), then plugin ID and component name. Every history filter sees the roles left by the preceding filter. Each text editor receives the latest draft. In the CLI, `--name` selects one component when several share a stage.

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

Install [demo.observer](../../sdk/python/examples/observer/plugin.py) to count incoming messages and check delivery outcomes. From `sdk/python`, pack the example and simulate both events.

```sh
python3 -m aionema_plugin pack examples/observer -o observer.aionema-plugin
python3 -m aionema_plugin run examples/observer --kind message_observed --audience direct --text "Star"
python3 -m aionema_plugin run examples/observer --kind delivery_recorded --platform local --status delivered
```

Import, install and enable it. Send `Hello` in the console, open the plugin details and choose **重新读取** (Refresh) in **事件订阅** (Subscriptions). A delivered reply adds one completion to each component. The debugger shows logs for simulations separately from automatic counts.

| Subscription and required capability | Trigger | Handler input |
| --- | --- | --- |
| `message_observed` | First commit of an eligible ordinary message | `ctx.text` holds just the current text, up to 16 KiB. |
| `delivery_recorded` | An attempted delivery reports an outcome or a pending one receives confirmation | `ctx.event.status` is `uncertain`, `delivered`, `rejected` or `suppressed`. The text is empty. |

Register a handler with `@plugin.event("watch", on="message_observed")`. Declare the matching component and capability in the [manifest](../../sdk/python/examples/observer/manifest.json). Both subscriptions receive the platform, audience and two opaque IDs through `ctx.event`. The `message_id` links events for one message under the current grant. The `id` distinguishes the observation and each outcome. An `uncertain` delivery may later produce a `delivered` notification. Duplicate messages and repeated confirmations add no notifications.

Subscribers run in the background, have read-only access and return `None`. Use a chat hook to edit or hold a reply. Explicit commands, confidential inputs and withdrawn messages are excluded. The queue holds up to 128 pending calls and drops new work when full. The host checks sources and grants before execution. Restarts begin with an empty queue. The console reports completions, failures and drops for the current process and grant.

The adapter recognizes explicit non-intercepting `EventType.ON_MESSAGE` declarations. `EventType.AFTER_SEND` and observe-mode `send_service.after_send` receive confirmed deliveries only. Handlers must work with the available fields. See [MaiBot events](https://docs.maibot.chat/develop/plugin/event-handlers) and [hooks](https://docs.maibot.chat/develop/plugin/hooks).
