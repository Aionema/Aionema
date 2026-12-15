# Chat with Aster

[简体中文](chat.zh-CN.md) · [Docs](../README.md)

<a id="appearance"></a>

## Language and theme

Open **语言与外观 · English** on the sign-in page or **Language & theme** in the sidebar. Select Simplified Chinese or English and save. Switching languages reloads the console and keeps your current conversation. Messages, learned material, model responses and names stay in their original language.

Choose **Light**, **Dark** or **System**. Use the color pickers or six-digit hex values to preview the accent, page background and sidebar. Light and dark modes keep separate palettes. System mode edits the currently active palette. Cancel or press Esc to discard the preview. To start over, choose **Reset theme** and save.

Preferences belong to this browser. Each administrator can use a different appearance while sharing the same personality, model assignments and learning settings.

## Open the operator console

From a repository checkout, use Rust 1.85 or newer and a C compiler.

```sh
cargo run --locked -p aionema-gateway --features ethos5m --bin aionema -- serve
```

Open [the local console](http://127.0.0.1:8787). On first launch the terminal prints a deployer token once. Paste it into the sign-in form. The **会话** view lets you send text and pictures to Aster. Before you bind an external model, the local simulation can learn explicit definitions, repeated phrases, personal self-reports, promises and sticker usage.

**All conversations under one LifeId share a model.** Open **模型服务**, add a profile, save it and choose **使用此服务** for the first binding. The same choice applies to future group chats and direct conversations. To compare providers, choose a conversation as the source of authorized samples. Switching, rolling back or unbinding affects the entire life. Replacing the active profile or credential requires a fresh binding. Credentials stay on the host outside the life archive. [Compare, switch or restore models](providers.en.md#switch-model)

The same life also shares its [personality state](ethos.en.md#live-personality), [learning settings](#catalog-settings) and [plugins](plugins.en.md). The deployer installs, authorizes, enables, disables and configures each plugin once for the life under **插件**. Access to messages, delivery permissions and plugin data remain scoped to their source conversations. Try [`/sparkline 4 7 6 12 10 16`](plugins.en.md#command-images) to receive a chart in the chat.

**Live chat requires a bound language model.** Without a binding, QQ, Telegram and the bridge receive messages and learn locally. Once bound, eligible group messages reach the provider even without a mention and can incur charges. The model may choose silence. Failed calls do not produce canned replies. [Personality and planning](ethos.en.md#live-personality)

Try saying `moonstep means a night walk`, then ask `What does moonstep mean?`. In **学习目录**, filter by slang, open the entry and inspect its source message and version. Share a small PNG, JPEG, GIF or WebP with a caption, then ask for that sticker. Images are limited to 2 MiB and 4096 pixels per side. Different conversations have separate catalogs. People are tied to the platform speaker ID in that scope, including people who share a display name.

Only the deployer and explicitly authorized administrators can view the console. To grant or revoke another administrator on the deployment machine, use the same data directory.

```sh
cargo run --locked -p aionema-gateway --bin aionema -- admin add reviewer
cargo run --locked -p aionema-gateway --bin aionema -- admin revoke reviewer
```

The first command prints a new administrator token. Revocation also invalidates that administrator's browser sessions. By default the local data directory is `aionema-data`. Set `AIONEMA_DATA` to choose another directory, or `AIONEMA_LISTEN` to change the loopback listening address. On first startup, a deployer can set their own `AIONEMA_ADMIN_TOKEN` of at least 24 characters. Restarting with the same data reopens the existing life. For group members, connect a trusted messaging adapter to the separate chat ingress. [Adapter contract](adapter.en.md)

Administrators can open an isolated editing branch from the catalog. [Research editing and mainline repairs](research.en.md)

<a id="source-access"></a>

## Manage sources and inspect usage

In the `0.1.0-alpha.25` source build, deployers and authorized administrators can open **Sources & usage** from **Chat** or **Platforms**. The Life shares one personality, model configuration, learning and suggestion settings, plugins and pacing policy. Each source identifies a platform, account, group or direct chat, conversation and optional topic.

1. Choose a permission when creating a chat. **Send & receive** is the default. To edit an existing source, search by chat, platform or account. Selecting a result shows details. **Open chat** switches the conversation.
2. Check the account and topic, select the access level, review its effects and select **Save access**. If another administrator has changed it, refresh and check again. Registering the same source again cannot overwrite access.
3. When you restore sending, eligible history and catalog entries can inform new turns. Skipped replies stay retired. Grant [proactive messaging](#initiative) again if you want Aster to follow up without new input.

| Message access | Incoming messages |
| --- | --- |
| Send & receive | Learning, planning and delivery follow the shared settings. The model may stay silent. Pacing limits apply. |
| Receive only | The adapter accepts messages for local learning. New inputs trigger no external planning, visual services, plugins or replies, and add no Ethos5M observations. |
| Disabled | No new messages enter the ledger. Administrators retain the history. Platform recalls and receipts for earlier handoffs can still be processed. |

The local console composer requires **Send & receive**. Leaving this mode cancels pending replies and proactive authorization, restricts use in other chats and clears affected visual indexes and plugin working state. Requests already sent to a service may incur charges. To keep learning and planning while temporarily holding replies, use [Pause auto-replies](#participation).

### Reading the numbers

The top section covers all sources for the current UTC day. Select one chat or topic for its individual counts. Unprompted group replies share a quota across topics in the same group. Proactive planning and visual memory each have a daily allowance for the entire Life. When strict scheduling is enabled, additional counters show conversation calls, online tokens and background budgets, including reservations.

**Known tokens** counts only reported planner usage. Calls with incomplete usage are listed separately. Aggregates include recorded activity for recalled messages without disclosing their contents. The reply log hides recalled entries and erasure can remove associated records. Use the provider’s bill for actual charges. [Platform behavior](platforms.en.md#source-access) · [Synthetic checks](research.en.md#source-access)

<a id="participation"></a>

## Set chat pacing and inspect the reply log

These controls are available in the `0.1.0-alpha.25` development source. The current public download is `0.1.0-alpha.24`.

Sign in as an authorized administrator. Select a group, direct chat or topic in **Chat**, then open **Chat pacing** or **Reply log**. You can save the pacing policy or pause the selected chat while the Life is active and you are in daily mode. Settings and logs are available to view while the Life is paused. Close research mode before editing. If the policy or pause status has changed, select **Refresh** and review the current values before saving.

- **Group chats.** Choose **May chime in**, **Reply when addressed** or **Mute ordinary group auto-replies**. The unprompted reply interval and daily limit apply to ordinary group messages without a mention. Topics in the same group share the interval and quota. The quota resets at midnight UTC. Addressed replies bypass these two limits and still require permission, an unpaused source and eligibility under quiet hours.
- **Direct chats.** Set a separate auto-reply interval. Enter 0 for no limit on the corresponding interval or quota. Saving the Life’s pacing policy applies it to all current and future chats under that LifeId.
- **Quiet hours.** Set a start time, end time and fixed UTC offset. For example, 22:00 to 08:00 at UTC+01:00 runs into the next day and keeps that offset year-round. Choose **Group chats only** or **Allow replies when addressed in a group** as needed.
- **Pause the selected chat.** Choose 15 minutes, 1 hour, 4 hours or 24 hours and select **Pause auto-replies**. The pause survives a host restart and ends when the timer expires or you select **Resume now**. Other sources keep their own status. During pauses and pacing holds, system commands such as source requests and knowledge controls, and explicit plugin commands, continue under their own permissions. The host skips held ordinary replies.

**Current chat status** evaluates ordinary unaddressed messages in a group and ordinary messages in a direct chat. Check the read time, active restriction and earliest eligible reply time. **Eligible to auto-reply** means pacing allows delivery. The model still decides whether to reply, and the host checks send authorization.

**Reply log** shows today’s UTC usage and the latest 50 decisions and receipts for the selected chat or topic. Use **Go to original message** to find a source in the timeline. **Decline** and **Stay silent** are model choices. **Reply held** shows the pacing reason. **Delivery rejected** means the platform refused the send. **Delivery uncertain** means the host lacks a confirming receipt and keeps the original attempt available for reconciliation without retrying it.

Authorized ordinary messages can still reach learning and external planning while replies are held or paused, so they can incur charges. External model calls include failed attempts and [text generation from commands](plugins.en.md#model-service). Look for the plugin, model ID and generation status in the log. [Chat recaps](plugins.en.md#plugin-history) also show how many lines the plugin read. **Known tokens** totals usage available from provider reports, and calls without complete usage are counted separately. After a source is withdrawn, the reply log and its usage totals exclude that message. Requests already sent and any charges follow the provider’s terms. [Platform receipts](platforms.en.md#participation) · [Synthetic verification](research.en.md#participation)

<a id="commitments"></a>

## Follow up on several commitments

In the `alpha.25` source build, try “I’ll mail the chart tomorrow at 3 pm and borrow the telescope later.” Aster can track both plans. The chart has a time, while the telescope stays **Unscheduled**. “I’ll mail the chart on Friday at 9 am” moves one plan. “I already borrowed the telescope” closes the other. An unrelated conversation can continue between updates.

1. Bind the daily planner and open **Chat → Chat pacing → Proactive messages**. Turn on **Follow up on commitments**, which starts off. Enter a fixed UTC offset in minutes for this Life. The default is `0`. Use `480` for UTC+08:00. The range is −720 to 840. This offset is independent of quiet hours and stays fixed through daylight saving changes.
2. Save, check the destination and select **Allow proactive messages in this chat**. Leave both delays at `0` to follow up only on commitments. Authorization applies to new messages.
3. Under **Commitments in this chat**, review the account, task and time. **Go to original** and **Go to update** take you back to the chat. The model may pick the wrong item. An administrator can select **Cancel follow-up** on a pending or unscheduled item.
4. When a commitment is due, the external planner decides whether to speak about that item. **Counted toward planning limit** means the opportunity was claimed. Check **Reply log** for decisions, silence and delivery.

**How does time work?** “In half an hour” starts when Aionema receives the message. “Friday at 6 pm” uses the Life’s offset. An explicit offset in an ISO timestamp takes precedence. Unclear or elapsed times stay unscheduled. Postponing a plan to “some other day” retires its previous time.

**What changes the list?** Each account can update its commitments in the original conversation. Each scheduled time gives one opportunity under the existing [limits, window and chat rules](#initiative). Pending items survive a restart.

Revoking permission clears that source’s list. Changing the Life’s proactive rules clears all lists. Pausing replies, changing the relevant pacing or learning settings, or switching the daily model or personality backend also invalidates affected follow-ups. Restoring an archive requires fresh permission and leaves old timers behind.

<a id="initiative"></a>

## Let Aster speak without a new message

Available in the `0.1.0-alpha.25` source build. All proactive options start off and no destination is authorized by default. Once enabled, the external planner can receive eligible chat context and incur charges even when nobody has sent a new message.

1. Bind the daily planning model. In daily mode, open **Chat → Chat pacing → Proactive messages**. Authorized administrators can set timing and limits for the whole Life.
2. For example, set **Follow-up delay** to `600` seconds, leave **Idle time before opening** at `0` and save. When the model chooses to wait on a new message, it can reconsider once after ten minutes. To allow new conversation starters instead, set the idle time. That timer starts when a text reply is confirmed delivered or the model chooses silence.
3. Check the account, chat and topic at the top. Select **Allow proactive messages in this chat**. The destination needs both sending permission and this separate authorization. To stop, select **Revoke permission for this chat**. New rules and grants apply only to subsequent incoming messages.
4. The panel shows when the opportunity becomes available and when it expires. Select **Go to original message** to check its source. **Reply log** distinguishes commitment follow-ups, scheduled follow-ups, proactive openings and incoming messages. Confirmed replies appear automatically in the chat without clearing your draft.

| Setting | Default | Range and behavior |
| --- | --- | --- |
| Follow-up delay and idle time | Both 0 | 0–604800 seconds each. Zero disables that timer |
| Opportunity window | 300 seconds | 1–3600 seconds from the scheduled time. An expired opportunity is discarded |
| Daily planning limit | 3 attempts | 1–100 across all authorized chats. Resets at midnight UTC. A claim consumes one attempt, including failures and silence |

A new message replaces the previous wait or idle timer in that source. [Commitments](#commitments) have separate timers. An answer, recall, correction or loss of permission can cancel the affected opportunity. Group initiatives follow the unaddressed rules. Direct chats use their own interval. Pauses and quiet hours apply to both. A restart can pick up an unclaimed opportunity within its window. A proactive decision cannot start another timer. Restored archives require fresh authorization.

[QQ and Telegram](platforms.en.md#initiative) · [Generic bridge](adapter.en.md#initiative) · [Research checks](research.en.md#initiative)

<a id="message-bursts"></a>

## Give someone time to finish a thought

In the `alpha.25` source build, open **Chat → Chat pacing → Consecutive messages**. Set **Wait for follow-up messages (ms)** to `1500` and save. In a local chat, send “See you Saturday”, “Make it seven” and “Still at North Ridge” in quick succession. If the next message arrives while the previous draft is waiting, Aster sets that draft aside. Aster can still stay silent. Look for **The same speaker continued** in **Reply log**.

- One setting applies to the whole Life. The default `0` disables the wait. The maximum is `3000` ms, starting when each text reply is ready. Three eligible inputs still get separate external plans. A [read-only tool](plugins.en.md#planner-tools) can add one further model call to that turn. Model latency is separate.
- Messages must have the same account, chat, topic, speaker ID and addressed status. Unquoted text must be consecutive. When both messages quote the same member line or the same delivered answer, other people can speak in between. The earlier input must remain in the available history. Images, sticker replies and explicit commands are handled separately.
- A draft stays retired even if the follow-up is withdrawn, planning fails or Aster stays silent. Replies already handed to a platform retain their original delivery status. The platform or bridge must be able to submit another message while the first request is open. [Platform behavior](platforms.en.md#message-bursts) · [Synthetic verification](research.en.md#message-bursts)

In a local chat, you can send text while a reply is pending. To keep quoting the same line, select **Quote** again before sending the next message. Wait for pending sends to finish before sending attachments or slash commands. A language switch carries over unconfirmed messages. **Check result** and **Retry** reuse the original ID. Reloading or closing the tab clears local failure notices.

<a id="topic-clues"></a>

## Which message did Aster pick up on?

In the `alpha.25` source build, someone suggests taking Pine Trail, then the group starts discussing a concert. Ask “Does Pine Trail get icy?” and Aster can return to the route. Ask “What about that one?” and Aster may ask which subject you meant.

1. As an administrator, open **Topic clues** beside the follow-up in the chat. The note distinguishes a suggestion, a planner selection and an unresolved question. A selection can still be wrong.
2. Check the reason for each match, such as **Shared wording**, **Same account continued** or **Recent topic**. Check account IDs when names match. Select **Find in chat** to read the original.
3. In a writable local chat, select **Quote this message** to attach the original above the composer. Your draft stays intact until you select **Send**. In QQ or Telegram, use the reply action in the app.

The button appears only while clues are available. They come from the current authorized group or forum topic and use the existing planning call. Turning off slang suggestions still lets the model read authorized chat text. To specify a particular message, [quote it directly](#reply-threads). [See the synthetic cases](research.en.md#topic-clues)

<a id="reply-threads"></a>

## Quote a message and view its reply thread

These controls are available in the `0.1.0-alpha.25` development source. The current public download is `0.1.0-alpha.24`.

1. In a local console chat, select **Quote** beside a member’s message or an Aster reply with confirmed delivery. Check the preview above the composer. **Remove quote** clears the reference and keeps your draft.
2. Select **Send**. The target must still be available in the selected chat or topic. If it has been recalled, corrected, marked confidential or erased, select an available message or clear the quote before sending. In QQ and Telegram, use the reply action in the messaging client.
3. Select the quote preview in the timeline to jump to the original message. Open **Related conversation** beside a related message or **Thread** beside its quote to see the **Selected message** and related messages in recorded order, up to 50 entries. Select **Find in chat** to return to a message in the current timeline.

With an explicit reply, the authorized external planner can read its direct target and up to 12 related history lines. The host gives priority to the chain leading to the target, then fills remaining places with recent messages linked to the same root. Other discussions stay in the chat timeline. The planner’s input marks a missing or truncated thread. To identify a member who shares a display name, quote one of that member’s own messages. [Platform replies and recalls](platforms.en.md#reply-threads) · [Synthetic verification](research.en.md#reply-threads)

<a id="visual-memory"></a>

## Ask Aster about a picture and find the original caption

**Visual memory starts off.** The deployer authorizes it for the entire LifeId. Administrators can inspect pictures in chats they can access. Daily processing starts with new ordinary image messages after authorization. Rebuilding earlier images requires separate confirmation. Direct messages require a separate opt-in.

1. In **Models → Planning & replies**, assign an external model. Under **Model tasks → Vision**, choose a service, select **Test**, review the result and select **Apply**. To find images using different wording, also test and apply **Text embeddings**.
2. As the deployer, open **Models → Visual memory** and select **Enable visual memory**. Group chats are included by default. Choose **Include direct messages** or **Text semantic search** as needed and set a daily call limit. Check which services will receive images, observations and queries. Tick the authorization box and select **Authorize and save**. Tests and live calls can incur charges. [Data sent to each service and how calls are counted](providers.en.md#visual-memory)
3. In an authorized console conversation, choose **Chat → ＋ Image** and attach a synthetic screenshot that says “North gate, 7:30 pm.” Send it with the caption “Saturday stargazing,” then ask “What time does the notice say to meet?” Try “Where are we meeting for Saturday stargazing?” later in the same chat. For QQ or Telegram, send the image and questions on the platform. Each record stays within its platform, account, chat type, conversation and topic.

**Supported images.** Use a static PNG, JPEG or static WebP up to 2 MiB and 4096 pixels per side. Aionema converts static WebP to PNG locally. The converted file must also fit within 2 MiB. Chat attachments can include GIFs, animated PNGs and animated WebP files. Vision skips those files, including their first frame.

**Check the original.** Choose **View visual memory** beside the image message or on an image source under **View reply sources**. Enlarge the thumbnail to compare the original caption, description, visible text (OCR), category, tags and uncertain details. **Go to original message** jumps back when the message is still in the timeline.

**Find a picture manually.** Open **Learning → Visual memory** in the current chat, enter “North gate” and choose **Search locally**. It finds exact phrases regardless of case in captions, descriptions, visible text, category terms such as `screenshot`, and tags. Search text can contain up to 512 UTF-8 bytes. The host shows up to 50 recent matches and makes zero model calls. **Filter by message** narrows the view to one source. **Clear filters** restores the recent pictures in this chat.

**Find similar images.** Choose **Find similar images** on a record in **Learning → Visual memory**. **Same file** identifies other messages in the same chat with identical image bytes, even with different captions. To also compare images by appearance, test and apply **Image embeddings**, then authorize **Similar image search** in **Models → Visual memory**. New images become eligible after authorization. A historical rebuild can fill in missing vectors for earlier images. The results show the query image and up to 50 other matches. A **Visual similarity** score is a cosine value. Compare the originals and their captions to confirm a match. **Clear filters** returns to the recent pictures. The search uses the local index and makes zero model calls.

**Withdraw a source or disable the feature.** When an original message is withdrawn, superseded, held confidential or erased, Aionema retires its descriptions and vectors. Disabling visual memory, changing direct message access or toggling text semantic search clears this Life’s index and keeps the original chat images. Turning off **Similar image search** alone clears the image vectors and keeps descriptions and text vectors. Changing only the daily limit preserves the index. Provider retention policies still apply to content already sent.

<a id="visual-rebuild"></a>

### Rebuild earlier image indexes

The deployer can fill gaps for the current Life under **Models → Visual memory → Rebuild historical index**.

1. Enable visual memory, choose one authorized chat and enter a recent image limit from 1 to 1,000. Select **Preview locally**. The limit covers the most recent eligible images. The job fills gaps in that window. Starting fixes the selection, and later arrivals follow daily processing.
2. Check the source, images to index, what each service will receive and why, the maximum calls and today’s remaining allowance. The preview runs locally. Tick the authorization box and select **Authorize and start rebuild**. Daily authorization and archive restoration alone never send historical images. [Services and fees](providers.en.md#visual-rebuild)
3. When the job completes, it publishes the batch of valid index entries together. You can then search locally or recall the images in ordinary chat under the current permissions. Pause or cancel a running job. If it reaches the daily limit, raise the limit or wait until the next UTC day, then select **Resume**. Resume an interrupted job or select **Retry failed items** for a failed job. Cancelling discards staged entries. Calls already sent still count.

A native Life archive from the same version can carry records of ordinary images the Life received in authorized chats. On the new host, restore the chat and visual permissions, then select and confirm a rebuild. Unverified upstream imports, unauthorized direct messages and sources that were withdrawn, superseded, held confidential or erased are excluded.

<a id="visual-corrections"></a>

### Correct an image description or OCR

An administrator can correct a picture already indexed in an authorized chat.

1. In that chat, choose **Learning → Start research**, name the experiment, then open **Visual memory → Review and edit** for the selected image. The branch freezes the eligible records at its checkpoint. Pictures indexed later are available in a new branch.
2. Edit the description, visible text (OCR), category, tags or uncertain details. Enter a reason and select **Save to branch**. **Mainline history** starts with **v1 · Model observation**. **Branch history** shows each saved human correction with its author, time and reason. Enter a sample question and choose **Simulate preview** to inspect the branch evidence locally without calling a model or sending a message.
3. Select **Preview mainline revision** to compare the changes. This pauses related chat writes for up to 60 seconds. Tick the confirmation box and choose **Apply to mainline**, or select **Cancel preview** to release the pause. Review a new preview if it expires or the source changes. Applying the correction closes the affected research branch. Open a new branch to review the published history.

Keyword search uses the corrected text immediately. The original image and caption stay attached to the message, and other messages with the same image keep their own records. Replies based on the superseded observation are excluded from future model context. The old text vector is cleared. Use an explicitly authorized historical rebuild to fill that gap. [Index and authorization details](providers.en.md#visual-corrections)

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
git clone https://github.com/Aionema/Aionema.git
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

In a private chat, tell Aster “Moonbell means the end of a night shift.” Ask “What does Moonbell mean?” in a different registered room. The built-in policy can recall the meaning as an unverified claim. When sharing is permitted, the cross-room knowledge entry gives the life’s model only the selected topic, content, basis and expression. The model can reply or remain silent.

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

## Learning and recommendations across conversations

Choose **学习设置** from **会话** or **学习目录**. Check the life and version in **人格学习设置**. Expressions, jargon and stickers each have a learning switch and a reply recommendation switch. All six default to on for a new life. Save once to apply your choices to every existing and future conversation.

To skip a particular label, the deployer can use a [catalog filter](plugins.en.md#catalog-filters). **Reply log** shows separate counts for recall and proposed learning. The original conversation and existing entries remain available in that chat.

| Desired behavior | Learn automatically | Recommend for replies |
| --- | --- | --- |
| Collect and suggest entries | On | On |
| Suggest from the existing catalog | Off | On |
| Collect new entries without suggestions | On | Off |
| Pause automatic collection and catalog suggestions | Off | Off |

For example, switching off **回复时推荐** for jargon stops catalog suggestions in every group and direct chat. Administrators can still inspect entries in the original conversation. Authorized text remains available to the model in the current conversation, so it can still understand a recently used word. Receipt verification, confidentiality, withdrawal and cross-room sharing continue to follow source permissions. Review and save your changes, including any reset to defaults.

![Learning and recommendation switches shared by all conversations of one life](../../assets/screens/room-learning.png)

Move an existing life to another machine by opening a native archive in the console. [Life archives](import.en.md#life-archive)

<a id="life-branches"></a>

## Create an independent life branch

1. Sign in as an administrator and choose a local console room. Say `moonstep means a night walk`. Check the source of that term in the learning catalog.
2. Return to the chat. Choose **独立分支** → **新建分支** and name the new life. Select moonstep or start with an empty catalog. Choose **预览分支** to review the entries and fork point, then **确认创建独立分支** to create it.
3. In the new branch, ask `What does moonstep mean?` and then say `driftbell means the next shift`. Choose **学习目录** to compare both catalogs. Only the child should know driftbell. Reopen the branch to continue the local simulation.

Here the child inherited only the promise to bring the star chart. After the fork, the child learned about the south bank and Aster learned about the north slope. The parent column shows the currently visible records.

![Local comparison of the parent and child](../../assets/screens/life-branches.png)

The child gets a distinct LifeId. The host records its parent, conversation and fork revision. Choose up to 64 eligible expressions, slang entries, stickers or memories that you supplied directly in this local room. Profiles, other people’s contributions, records without verified authorship and restored history are excluded. Marking a source confidential, withdrawing it, correcting it or erasing it removes affected content from the child.

Turning off a category’s recommendations for the parent life pauses new inheritance and suggestions from inherited entries in that category. Existing records and permitted conversation text remain visible. Re-enable recommendations to use those entries again.

Only the creator can reopen a branch in its original room. Recreating a revoked account with the same name does not restore access.

The branch uses local rules and simulated delivery receipts. The parent life archive covers the parent alone. Independent children stay in the original deployment. For manual memory edits, see [research mode](research.en.md).

<a id="branch-personality"></a>

### Choose a starting state for a child life

Open **独立分支 → 新建分支** and choose **人格起点**. For either neural option, first [load Ethos5M and E5 locally](ethos.en.md#first-download).

| Starting point | Initial state |
| --- | --- |
| Structured personality | Default. No neural model is required. |
| Ethos5M 初态 | Start at the model’s initial state. Only the child’s own eligible observations change its neural state, even when it inherits catalog entries. |
| Ethos5M 延续父检查点 | Reconstruct the parent’s complete eligible trajectory at the fork from the selected sources, then append only the child’s observations. |

To continue from the parent checkpoint, the parent life must have the matching Ethos5M model enabled and an external planner bound. **The parent’s entire eligible personality history must come from this one local conversation.** Select your own authorized entries covering every observation, then review the preview. If even one observation comes from another room or another participant, you cannot continue from a partial history. The **Ethos5M 初态** option has no such inheritance requirements.

Open **查看人格状态** to compare starting and current readings with their differences. Replay runs locally on demand in observation order. Local rules simulate the replies. Restore the original model if its fingerprint differs. Withdrawal, confidentiality or corrections retire affected sources. Disabling neural personality for the parent life retires the inherited neural history. The child retains its own observations, so the recomputed starting point may change.
