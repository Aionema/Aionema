# Chat with Aster

[简体中文](chat.zh-CN.md) · [Docs](../README.md)

## Open the operator console

From a repository checkout, use Rust 1.85 or newer and a C compiler.

```sh
cargo run --locked -p aionema-gateway --features ethos5m --bin aionema -- serve
```

Open [the local console](http://127.0.0.1:8787). On first launch the terminal prints a deployer token once. Paste it into the sign-in form. The **会话** view lets you send text and pictures to Aster. The built-in local rule mode can learn explicit definitions, repeated phrases, personal self-reports, promises and sticker usage. For free-form model responses, open **模型服务**, add a profile, save it and select **使用此服务**. Selection authorizes the profile for the current conversation. The unbound local console can simulate replies. Replacing a profile clears its previous bindings. Its credential stays in local service configuration outside the life archive. Subsequent profile changes use a checkpoint comparison and an explicit switch. [Switch or restore a room model](providers.en.md#switch-model)

**Live chat requires a bound language model.** Without a binding, QQ, Telegram and the bridge receive messages and learn locally. Once bound, eligible group messages reach the provider even without a mention and can incur charges. The model may choose silence. Failed calls do not produce canned replies. [Personality and planning](ethos.en.md#live-personality)

Try saying `moonstep means a night walk`, then ask `What does moonstep mean?`. In **学习目录**, filter by slang, open the entry and inspect its source message and version. Share a small PNG, JPEG, GIF or WebP with a caption, then ask for that sticker. Images are limited to 2 MiB and 4096 pixels per side. Different conversations have separate catalogs. People are tied to the platform speaker ID in that scope, including people who share a display name.

Only the deployer and explicitly authorized administrators can view the console. To grant or revoke another administrator on the deployment machine, use the same data directory.

```sh
cargo run --locked -p aionema-gateway --bin aionema -- admin add reviewer
cargo run --locked -p aionema-gateway --bin aionema -- admin revoke reviewer
```

The first command prints a new administrator token. Revocation also invalidates that administrator's browser sessions. By default the local data directory is `aionema-data`. Set `AIONEMA_DATA` to choose another directory, or `AIONEMA_LISTEN` to change the loopback listening address. On first startup, a deployer can set their own `AIONEMA_ADMIN_TOKEN` of at least 24 characters. Restarting with the same data reopens the existing life. For group members, connect a trusted messaging adapter to the separate chat ingress. [Adapter contract](adapter.en.md)

Administrators can open an isolated editing branch from the catalog. [Research editing and mainline repairs](research.en.md)

<a id="speaker-recall"></a>

## Two members with the same name

Two members called Sam say “I promised to bring the blue chart” and “I promised to bring the red chart.” Address Aster in their room and try these questions.

| Question | Local rule behavior |
| --- | --- |
| “What did I promise?” | The first Sam gets the blue chart and the second gets the red chart. Aster looks up the account that asked. |
| “What did Sam promise?” | Aster asks which Sam you mean. On QQ or Telegram, quote that participant’s original message and ask again. |
| “What is my catchphrase?” or “What do I like?” | Aster checks your expressions or profile and reports a missing record when appropriate. |
| “Who promised to bring the map?” | Aster can quote another member’s statement. It uses a generic attribution when it cannot identify the speaker by name. |

Local rules recognize common English and Chinese questions. Aionema filters personal entries by room, speaker and category before selecting suggestions. Authorized recent conversation remains available for context. External models receive identity guidance and the matching evidence. Their wording and judgment can vary.

## Replay the synthetic conversation

You need Git, Rust 1.85 or newer with Cargo, and a C compiler to build the bundled SQLite library. The first build downloads the locked dependencies.

```sh
git clone https://github.com/KohakuKirisame/Aionema.git
cd Aionema
cargo run --locked -p aionema-research --bin aionema-replay
```

The program prints two runs of the same exchange. Look for `chart-question`. Under `MentionsOnly` it is marked `gated` because nobody called Aster by name. Under `Relevant`, the question reaches a decision. Its evidence includes `correction`, the group message where Aster promised to bring the blue chart. The receipt is `mock/chart-question`.

Other lines explain different kinds of quiet. At `sing`, Aster declines. At `quiet`, Aster chooses silence. At `timing`, a second speaker answers while a reply is waiting to go out. The invitation named `lost` appears only in the environment log.

## Meet the same Aster again

Use these commands from the repository root to create a database and read it in a second process.

```sh
cargo run --locked -p aionema-research --bin aionema-ledger -- birth aster.db
cargo run --locked -p aionema-research --bin aionema-ledger -- inspect aster.db
```

Compare the UUID after `Born` with the one after `Reopened`. They match. The group’s original promise appears as `v1` with `[promise]`. Its correction appears as `v2` with `[correction]`. Both answers concern the same moment in the story. The second uses information Aster received later.

Keep `aster.db` to inspect it again. Each `birth` needs a fresh database. Use another filename to create another life. For a one-time demo, run `cargo run --locked -p aionema-research --bin aionema-ledger` and it will use a temporary directory.

[See how the research replay measures choices](research.en.md)

[Run fresh inference with your model provider](providers.en.md)

[Native QQ and Telegram adapters](platforms.en.md)

## Knowledge across conversations

In a private chat, tell Aster “Moonbell means the end of a night shift.” Ask “What does Moonbell mean?” in a different registered room. The built-in policy can recall the meaning as an unverified claim. A model assigned to the destination sees the selected topic, content, basis and expression. It can choose its own reply or remain silent.

Open **学习目录 → 知识与关系** as an administrator. The source room lists what people actually said, including conflicting accounts, self-reports, observed images and later corrections. Switch the view to **跨会话判断** to see the item, version, destination, purpose and decision. The local policy considers relevant subjects, directed trust and the life’s current attitudes. Raw attachments and the source identity stay in the source room.

The **本会话知识的跨会话使用方式** selector controls this room as a source. The default is autonomous judgment. In strict mode the original speaker must authorize each item, destination and purpose. Administrators can revoke a destination and purpose in **跨会话判断** or **共享授权**.

| Chat command | Where and when to send it |
| --- | --- |
| `/knowledge room` | In the destination, to obtain its exact room code. |
| `/knowledge item` | In the source conversation, to retrieve the ID of your latest item. |
| `/knowledge allow ITEM ROOM explain` | In the source conversation, to permit using that version to explain a term in the named room for 24 hours. Use `answer` for answering a question. |
| `/knowledge hold ITEM` | In the source conversation, to keep your item local. |

On QQ and Telegram, replying to your original incoming message lets you use `reply` in place of `ITEM`. An explicit keep-private request also sets a local boundary. Use the command to identify an exact message. A platform recall invalidates its future use. In a threaded platform conversation, reply to your own message with `Correction: …` to attach a replacement. A grant for the old version ends with the change.

The local policy extracts short topic–value statements in English and Chinese. A source-authorized model can propose a grounded topic and value from an original clause. Every delivered statement remains available in the source knowledge view, including material without a usable cross-room proposition.

## Find a conversation or inspect a reply

Use **查找** or Ctrl/Cmd K to find authorized rooms by name, platform or account, or search material from the current room. Use the arrow keys to select a result, Enter to open it and Escape to return. **查看回答依据** below a delivered reply opens same-room evidence still available from its decision. **定位原消息** moves focus to the original message. A shortcut beneath the mobile conversation opens its library.

Filter the library by expressions, jargon, stickers, people or memories. An inherited entry includes its source identity and file fingerprint. [Review an archive](import.en.md)

Messages from a legacy instance that lack receipt evidence appear in the administrator review queue (**学习目录 → 旧档核实**). A verified source becomes eligible for that room's replies. Withdrawing verification removes it from recall.

<a id="catalog-settings"></a>

## Learning settings for one room

Open **会话设置** and check the audience, platform and account. Expressions, jargon and stickers each have a learning switch and a reply recommendation switch. Both default to enabled in new rooms and after an upgrade.

| Desired behavior | Learn automatically | Recommend for replies |
| --- | --- | --- |
| Collect and suggest entries | On | On |
| Suggest from the existing catalog | Off | On |
| Collect new entries without suggestions | On | Off |
| Pause automatic collection and catalog suggestions | Off | Off |

For example, turn off jargon recommendations to stop supplying jargon catalog entries to ordinary replies in this room. Administrators can still inspect the entries. Authorized original messages remain in conversational context, so a model can understand a recently used word. Receipt verification, confidentiality, withdrawal and source scope still apply. Review the changes and save them for this room. Restoring built-in defaults also requires saving.

![Room-scoped learning and catalog recommendations in Aionema](../../assets/screens/room-learning.png)

Move an existing life to another machine by opening a native archive in the console. [Life archives](import.en.md#life-archive)

<a id="life-branches"></a>

## Create an independent life branch

1. Sign in as an administrator and choose a local console room. Say `moonstep means a night walk`. Check the source of that term in the learning catalog.
2. Return to the chat. Choose **独立分支** → **新建分支** and name the new life. Select moonstep or start with an empty catalog. Choose **预览分支** to review the entries and fork point, then **确认创建独立分支** to create it.
3. In the new branch, ask `What does moonstep mean?` and then say `driftbell means the next shift`. Choose **学习目录** to compare both catalogs. Only the child should know driftbell. Reopen the branch to continue the local simulation.

Here the child inherited only the promise to bring the star chart. After the fork, the child learned about the south bank and Aster learned about the north slope. The parent column shows the currently visible records.

![Local comparison of the parent and child](../../assets/screens/life-branches.png)

Each new LifeId records its parent, room and fork revision. Choose up to 64 eligible expressions, slang entries, stickers or memories that you supplied directly in this room. Profiles, other people’s contributions, pre-upgrade history and restored records are excluded. Marking a source confidential, withdrawing it, correcting it or erasing it removes affected content from the child.

Turning off a category’s recommendations in the parent room pauses new inheritance and suggestions from inherited entries in that category. Existing records and permitted conversation text remain visible. Re-enable recommendations to use those entries again.

Only the creator can reopen a branch in its original room. Recreating a revoked account with the same name does not restore access.

The branch uses local rules and simulated delivery receipts. The parent life archive covers the parent alone. Independent children stay in the original deployment. For manual memory edits, see [research mode](research.en.md).

<a id="branch-personality"></a>

### Choose a starting state for a child life

This feature is available in builds from `main`. [Load Ethos5M and E5 locally](ethos.en.md#first-download), then open **独立分支 → 新建分支**.

| Starting point | Initial state |
| --- | --- |
| Structured personality | Default. No neural model is required. |
| Ethos5M 初态 | Start at the model’s initial state. Only the child’s own eligible observations change its neural state, even when it inherits catalog entries. |
| Ethos5M 延续父检查点 | Reconstruct the parent’s complete eligible trajectory at the fork from the selected sources, then append only the child’s observations. |

Continuation requires the same enabled model, a bound external planner in the parent room and full coverage by eligible entries you supplied there. Select the required entries and review the preview before confirming. Other participants’ messages, missing authorship records or incomplete coverage prevent this option. You can still choose the initial state.

Open **查看人格状态** to compare starting and current readings with their differences. Replay runs locally on demand in observation order. Local rules simulate the replies. Restore the original model if its fingerprint differs. Withdrawal, confidentiality or corrections retire affected sources. Disabling neural personality in the parent room retires the inherited neural history. The child retains its own observations, so the recomputed starting point may change.
