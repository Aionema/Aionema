<p align="center">
  <a href="README.md">双语 · Bilingual</a> &nbsp; / &nbsp; <a href="README.zh-CN.md">简体中文</a> &nbsp; / &nbsp; <strong>English</strong>
</p>

<p align="center"><img src="assets/brand/aionema.svg" alt="A four-pointed star and two crossing orbits over a deep blue sky" width="960"></p>

<h1 align="center">A I O N E M A &nbsp;·&nbsp; 恒 宇</h1>

<p align="center"><strong>A life of its own.</strong><br>An independent Rust platform for digital life research.</p>

<p align="center"><a href="docs/guides/chat.en.md">Meet Aster</a> &nbsp;·&nbsp; <a href="docs/guides/research.en.md">Reproduce the study</a> &nbsp;·&nbsp; <a href="https://github.com/Aionema/Aionema-SDK/blob/main/README.en.md">Build a plugin</a></p>

**Preview 0.1.0-alpha.24** ships one-click packages for Windows, macOS and Linux, a Docker Compose deployment and a ready-to-use deployment prompt. [Download the preview](https://github.com/Aionema/Aionema/releases/tag/v0.1.0-alpha.24) · [Deployment guide](docs/guides/deploy.en.md)

**“I’ll mail the chart on Friday at 9 am. I’ve already borrowed the telescope.”** One plan moves, the other is done. Aster can [follow up on each commitment](docs/guides/chat.en.md#commitments) even after the chat moves on. Available in the `alpha.25` source build.

**“Did the clouds clear over North Ridge?”** You stepped out to check the sky. Aster chose to wait. If you haven’t come back, Aster can check in later. When the chat goes quiet, Aster can start a new conversation or leave the moment undisturbed.

In the `alpha.25` source build, [allow proactive messages](docs/guides/chat.en.md#initiative), [give people time to finish](docs/guides/chat.en.md#message-bursts) or [pick up an earlier thread](docs/guides/chat.en.md#reply-threads). The [reply log](docs/guides/chat.en.md#participation) distinguishes a choice to stay silent from quiet hours or an unconfirmed delivery.

**“Does Pine Trail get icy?”** The group has moved on to concert tickets. Even without a quote, “Pine Trail” can lead Aster back to the directions you asked for earlier. Open [Topic clues](docs/guides/chat.en.md#topic-clues) in the `alpha.25` source build to see the connection.

**“Just listen in this one.”** Aster can chat with the astronomy club while learning new expressions locally in the observatory group. Both chats share one personality. In the `alpha.25` source build, [Sources & usage](docs/guides/chat.en.md#source-access) shows what came in, how often the planner ran and what reached each chat.

**Changed models and want to find old pictures?** Choose a chat and check how many pictures or captions each service would receive before approving the batch. You can pause the job. Withdrawn images leave the queue. [Rebuild the index](docs/guides/chat.en.md#visual-rebuild)

**“The poster said seven. Why did Aster remember nine?”** Correct the text on a research branch and preview what Aster would see. Review the changes before applying them to daily chat. The original picture and caption stay intact. [Correct visual memory](docs/guides/chat.en.md#visual-corrections)

**“Is this the picture we saw last time?”** Select a picture to find identical files first. An optional image embedding model can also find similar pictures. Each match has its own label and links back to the original message. [Search by image](docs/guides/chat.en.md#visual-memory)

**“What time did that poster say?”** With visual memory enabled, Aster can read a new poster and find it again in the same conversation after the topic has changed. Administrators can check the original image, caption and recognized text side by side. [Try visual memory](docs/guides/chat.en.md#visual-memory)

**Make the console your own.** Switch between English and Chinese, follow your system theme or create separate palettes for light and dark modes. [Language and theme](docs/guides/chat.en.md#appearance)

**Choose a model for each task.** Test vision, text embeddings and image embeddings separately. Set temperature and reasoning effort by task, then fine-tune individual models. [Assign models](docs/guides/providers.en.md#task-models) · [Tune parameters](docs/guides/providers.en.md#parameters)

**One life across conversations.** A good moment in a private chat can shape Aster’s mood in a group. One personality state spans the conversations, while access to their original messages follows source permissions. Choose models, learning settings and plugins once per LifeId.

**“How many stars have we collected?”** With Starlight enabled, Aster can check the count for this chat and answer in its own words. Install once and each chat keeps its own stars. [Try planner tools in the `alpha.25` source build](docs/guides/plugins.en.md#planner-tools)

**“What time did we agree to meet?”** [`/catchup`](docs/guides/plugins.en.md#plugin-history) recaps the chat in two sentences, separating plans from suggestions. Use [`/fieldnote`](docs/guides/plugins.en.md#model-service) to jot down what you see along the way and [`/sparkline`](docs/guides/plugins.en.md#command-images) to plot your daily counts.

**Give Aster a new command.** Use the standalone [Aionema-SDK `0.2.0-alpha.1`](https://github.com/Aionema/Aionema-SDK) to [write your first Python command](https://github.com/Aionema/Aionema-SDK/blob/main/docs/guide.en.md). Test it locally, bundle it with its runtime and [import one file into the `alpha.25` source build](docs/guides/plugins.en.md#native-package). You can also [filter memories and learning proposals](docs/guides/plugins.en.md#catalog-filters), edit replies and [observe messages and receipts](docs/guides/plugins.en.md#subscriptions).

Search the [marketplace](docs/guides/plugins.en.md) by [MaiBot 1.3, 1.4 or SDK version](docs/guides/plugins.en.md#maibot-versions), or [pin a development commit](docs/guides/plugins.en.md#development-branches) before trying a branch-only plugin. The [adapter](docs/guides/plugins.en.md#maibot-rpc) runs locally. Each plugin can use [its own Python packages](docs/guides/plugins.en.md#dependencies). Enable it once for the whole Life.

## A conversation that leaves a record

Teach Aster a group expression or share a sticker, then ask about it later. The operator console brings the conversation and its scoped learning catalog together. Administrators can open an entry, inspect its sources, and follow its revisions. Group members interact through their chat adapter.

![Aionema operator console](assets/screens/console.png)

**QQ and Telegram.** Native OneBot v11 and Telegram Bot API adapters carry mentions, replies, pictures and delivery receipts into the same scoped conversation. Both contracts have been exercised on loopback. [Connect a platform](docs/guides/platforms.en.md)

**Two people, one name.** When two members share a display name, Aster can recall each person’s own promise. Ask about the shared name and it can ask which person you mean. [Group chat example](docs/guides/chat.en.md#speaker-recall)

## One promise, two histories

Aster and Crescent both remember your promise to bring a star chart on Saturday. Only Aster knows where to watch the sky tonight. Only Crescent knows where to meet in the morning. Open their catalogs side by side to see where their histories diverged. [Create a life branch](docs/guides/chat.en.md#life-branches)

## Try a different history

Open research mode on one conversation. Edit an expression, a slang meaning, a sticker, a profile or a memory on its checkpoint branch. Preview exactly what the model would receive. To repair the everyday history, review both versions and confirm the change against the same LifeId.

## A promise under the stars

> “Who has the chart?”<br>
> “I have the blue chart.”

A month ago Aster promised to bring a red star chart, then corrected the color. Tonight nobody calls Aster by name. An attention policy that only listens for mentions lets the question pass. A policy that checks for a relevant promise picks it up. The corrected message reaches Aster, and a simulated reply goes back to the group.

## What survives a conversation?

- **An identity you can return to.** Close the database and reopen it in a new process. Aster has the same LifeId and can still trace both colors to the messages where they were recorded.
- **A boundary around a confidence.** A private chat contains a different arrangement about the same chart. The group answer draws on the group’s own history.
- **A reason for silence.** The trace tells you when Aster declined, when someone else answered first and when the platform never delivered the question.

These are the beginnings of a research question. If the same digital mind had lived through something different, would it make the same choice?

## Would Aster still sing?

Aster likes to sing in private. Once, a crowd laughed. Ask it to sing again, this time in public. Five isolated branches let you hide the experience, the attitude it formed, both, or an unrelated memory. Compare fresh choices against the intact checkpoint. Each branch has its own record, and Aster’s original life keeps its history.

## A moment to speak

Two people ask about the same chart. Aster gets one opportunity to consider both messages. A later answer or withdrawal can close it before the reply goes out. On a quiet tick, Aster can pursue an interest grounded in its own history, rest, or stay quiet. Three native policies let you measure what reaches it in time under the same budget.

## What comes back after sleep?

Give a background job the group’s old promises and recent observations. It can consolidate verified extracts, explore a counterfactual, imagine a scene or write a personal narrative. Only current, source-backed extracts enter ordinary recall. Correcting a source invalidates the dependent result.

## What travels between conversations?

Tell Aster that a tide lantern marks the end of a night shift. When another group asks about it, Aster can pass on the meaning as something it heard. The topic, its relationships and the speaker’s boundaries shape that decision. The knowledge view also pairs Aster’s predictions with the messages or delivery receipts that settled them.

## Two observers on the night shift

The south observer passes a watchword to the north observer. Later, the other observer can explain the word from its own record of that exchange. Each life has its own ledger, channel permissions and daily budget. The society lab replays a month of synthetic shifts and compares memory retrieval against a frozen baseline. [Run the experiment](docs/guides/research.en.md#two-observers)

## Explore the preview

**Chat companion guide** — Meet Aster in the synthetic group and give its memories a database you can open again. [Start with the conversation](docs/guides/chat.en.md)

**Research guide** — Replay the same events under both policies. Check which evidence entered the model, how many calls each policy made and which replies were delivered. [Reproduce the star-chart study](docs/guides/research.en.md)

**Choose how Aster learns.** Learning and recommendation switches apply across the life. Aster can learn a group's slang while keeping it out of catalog suggestions. Authorized chat text remains available. [Learning settings](docs/guides/chat.en.md#catalog-settings)

**What changes from one conversation to the next?** [Ethos5M](https://huggingface.co/Kohaku2580/ethos-5m-open-v0.1.0) downloads on first use and maintains an evolving personality state locally. Every live turn goes to the external language model, which considers the personality summary and authorized memories, plans a response and may choose silence. [Enable persistent personality](docs/guides/ethos.en.md#live-personality) · [View eight readings](docs/guides/ethos.en.md#state-readout) · [Choose a branch starting state](docs/guides/chat.en.md#branch-personality) · [Try one invitation with two states](docs/guides/research.en.md#personality-study) · [Offline research](docs/guides/ethos.en.md#raw-text)

Inspect the actual inference settings and check every prediction head against the publisher’s reference vectors. The first trained export passed all five supplied numerical cases.

**Pick up the conversation on another machine.** One `.lifebundle` restores the same life, memories and conversations on another host running this alpha. Include the optional replay index to reconstruct Ethos5M locally. [Restore a life](docs/guides/import.en.md#life-archive) · [Continue personality](docs/guides/import.en.md#personality-continuation)

**Bring an old phrase into the next conversation.** Select an expression from a MaiBot archive, review the destination and import it. Ask Aster what the phrase means and open the sources beside its reply. Ctrl/Cmd K finds authorized rooms and material from the current conversation. [Review an archive](docs/guides/import.en.md)

A raw historical database can take the same route. A message without reliable receipt evidence stays in the administrator archive until an administrator verifies it for its room.

**Keep an identity across sealed backups.** Register the previous deployment once, then inspect its later snapshots and receipt evidence under the same LifeId in a read-only shadow console. [Offline continuity](docs/guides/import.en.md#offline-continuity)

**Bring your own model.** Choose OpenAI, DeepSeek, Qwen, Gemini or an OpenAI-compatible endpoint for this life. Compare services using selected evidence from one conversation, then switch the model for all chats. [Choose a provider](docs/guides/providers.en.md#switch-model)

The default replay runs locally with synthetic events, fixed model choices and a simulated sender. Live QQ and Telegram pilots await a designated test room.

[Documentation](docs/README.md) · [Source](crates) · [Give feedback](https://github.com/Aionema/Aionema/issues)

Aionema 恒宇 · [GNU Affero General Public License v3.0 only](LICENSE)
