# Bring an archive into a conversation

Deployers and authorized administrators can bring an old expression, a profile claim or a memory into a specific room. Aionema marks these records as inherited and retains the source ID and file fingerprint.

<a id="life-archive"></a>

## Restore a native life from one file

Each archive represents one LifeId. [Independent children](chat.en.md#life-branches) remain on the original installation. Operators can review restored history within the original room permissions. Restoring messages does not grant permission to copy them into new branches.

All conversations under one LifeId share the same learning and recommendation settings. The archive preserves those settings and the provenance of each conversation’s material. On the new host, rebind the external model and optionally enable Ethos5M for the whole life. Local model consent, the incremental cache, plugin installations and plugin grants stay on the original host.

1. Sign in as the deployer or an authorized administrator. Choose **生命档案** and download the current life as a `.lifebundle`.
2. On the destination host, choose the file in **生命档案** and press **恢复到本机**. The original machine can be offline. Aionema checks the version, size, internal digests and native records automatically.
3. The result shows the LifeId, local directory, snapshot time and ledger revision. Choose a room to inspect its catalog. If the running console belongs to a different life, the archive opens in `recovered/<LifeId>/` under the local data directory. Start the host with that directory to continue the conversation.

```sh
AIONEMA_DATA="/path/from/restore-result" AIONEMA_LISTEN="127.0.0.1:8788" ./aionema serve
```

A fresh destination generates a local administrator token on first launch. The console accepts archives up to 32 MiB with a 64 MiB expanded limit. The command-line tool accepts native payloads up to 256 MiB. The first command alone restores the archive. The other commands export an existing ledger or inspect a manifest.

```sh
./aionema-import life-restore Aster.lifebundle
./aionema-import life-export /path/to/data/life.db Aster-backup.lifebundle
./aionema-import life-inspect Aster.lifebundle
```

The file-only command creates `aionema-restored/<LifeId>/` in the current directory. An optional second argument selects a destination directory. On Windows, use `aionema-import.exe` and set `$env:AIONEMA_DATA` and `$env:AIONEMA_LISTEN` in PowerShell before starting `.\aionema.exe serve`.

| Disposition | Result |
| --- | --- |
| `restored` | Created a new ledger with the archived LifeId. |
| `advanced` | Atomically advanced an unchanged prior restoration to a proven successor. |
| `preserved` | Kept the local ledger when data was already present, locally changed, withdrawn or divergent. The time and revision reflect the retained copy. |

An archive carries the permitted life state, conversations, memories, media, provenance and known erasure markers. A restored offline shadow remains read-only. Manage credentials, external sending authority, outstanding actions, temporary research sessions, separate Ethos replay checkpoints and model weights independently. Configure platform accounts and model providers on the destination host.

In the `alpha.25` source build, disabled sources stay disabled on restore. Previously active platform sources return as **Receive only**. Verify the account and topic, then restore sending in [Sources & usage](chat.en.md#source-access). Proactive messages require fresh authorization.

A v1 `.lifebundle` is a readable ZIP. Keep it private. Anyone holding the file can read its history. Changes made on the original host after export require a later snapshot. Restoring offline leaves the original machine’s running state outside the destination’s control.

![Inspecting restored rooms in a synthetic life archive](../../assets/screens/life-archive.png)

<a id="personality-continuation"></a>

### Continue an Ethos5M trajectory on a new host

Use the same alpha on both hosts. This build supports two archive formats, v1 and v2. Other alpha builds may use different archive and data formats.

1. In **生命档案**, select **附带 Ethos5M 延续信息** before downloading. The exporter produces v2 if the life has eligible observations. The default export and an empty selection produce v1.
2. Restore the file on the destination. The original machine can be offline. The result shows one personality timeline and the number of conversations represented. Start the restored life from the displayed directory. Ethos5M, external model access and platform sending remain inactive.
3. Under **模型服务**, [bind an external model](providers.en.md#switch-model) for the restored LifeId. If prompted to use **比较后切换**, choose authorized samples from one conversation. Comparison makes separate provider calls. Confirming the switch sets the service for every conversation.
4. Open **模型服务 → 持续人格 → 启用 Ethos5M**. Under **档案中的人格状态**, review the observation count and model fingerprints. With matching Ethos5M and E5 assets, choose continuation and select **授权并启用**. **One confirmation resumes the entire life’s shared trajectory.** The public pair supports first-use downloads.
5. The host replays the approved observations locally in ledger order, using each observation’s original conversation metadata and retrieving memories within that conversation. Replay sends no history to the planner or chat platform. Check the [eight readings](ethos.en.md#state-readout).

If the fingerprints differ, restore the original files and restart or choose **从新状态开始（放弃此次延续）**. Starting fresh discards the entire pending trajectory for this life on the destination host. The original archive remains intact.

For the CLI, append the opt-in flag to the export command. Inspection and restore use the same commands as above.

```sh
./aionema-import life-export /path/to/data/life.db Aster-v2.lifebundle --with-personality
```

The v2 archive adds one ordered index of eligible observation references, a model binding and a checksum for the whole life. Withdrawn, confidential or superseded observations are excluded. An experience in a private conversation may affect the life’s mood in a later group chat. Access to the original text still depends on its source and intended use. Weights, caches, research trials and sending credentials stay on the source host. Both formats contain unencrypted private history. Transfer files only between trusted devices. Floating-point results may vary slightly across machines.

## Review a file

1. In the learning library (学习目录), choose **从文件导入**. The browser accepts files up to 2 MiB and 2,000 items. Larger inputs use the local executable.
2. Name the source deployment. Reuse that name on subsequent imports. For each source conversation, confirm its audience and choose an authorized destination. An expressions export may omit the source conversation. Each private conversation has its own mapping.
3. Adjust the selection and choose **预览导入结果**. Aionema replays the operation on a temporary SQLite copy. The review shows destinations, additions, archival records, duplicates, conflicts, withdrawals and unmapped items. Changing the selection or destination requires a fresh review.
4. Confirm the write and open the destination library. Entries have a source ID and file SHA-256. A repeated import preserves the original object. The local chat model attributes imported information. From a delivered reply, **查看回答依据** opens the same-room evidence still available from that decision. A message source links back to the conversation.

![Aionema archive review](../../assets/screens/import-review.png)

## Supported inputs

Contracts were checked against the pinned MaiBot exporter and WebUI formats. [MaiBot 1.4.9](https://github.com/Mai-with-u/MaiBot/releases/tag/v1.4.9)

| File | Material |
| --- | --- |
| Personality JSON v1 or fenced JSON text | Name, description, behavior, reply style, audience instructions, alternatives and probability. |
| `bot_config.toml` with personality fields | Current fields and saved profiles appear separately. Other configuration sections stay in the source file. |
| Expression v1 and jargon v1/v2 JSON | Situations, styles, words, meanings and source state. Unjudged terms remain archival. A known direct source can only map to a direct conversation. |
| Knowledge and full `.amembundle` v1/v2 | Passages, entities and triples. A full bundle adds episodes, claims, profile statements and evidence links. Version 2 can include historical images and descriptions. Component and semantic digests are verified. Vector files are inventoried. Retrieval uses Aionema's local index. |
| WebUI backup ZIP v1 | Checks each part and reads the persona, portable memory bundles, sealed `data/MaiBot.db` and referenced image files. Other configuration, plugins and logs remain inventory entries. |
| Sealed instance directory (local executable) | Reads the primary database, persona fields and supported image references. Messages, expressions, jargon and people retain their provenance. The inspector reports unknown tables, unsupported message payloads, unavailable images and ambiguous source rooms. |

## Verify receipt of a historical message

After importing a database, open its destination room and choose **学习目录 → 旧档核实**. Messages lacking reliable evidence of receipt stay in the administrator archive. Search, chat, model inputs and background reflection exclude their text.

1. Select the pending filter (**待核实**) and open a single record. Check the original sender, source deployment, source row ID, original timestamps and file fingerprints.
2. Once there is evidence that the old bot received the message, enter the reason and choose **核实收件并允许引用**. Aionema records the administrator, time, reason and revision. Missing source timestamps remain unknown. Verification establishes receipt. Claims and opinions in the message retain their original epistemic status.
3. To withdraw verification, open the verified filter (**已核实**) and record the reason. The room stops using that source. Dependent queued actions, study comparisons and answers lose their evidence. Administrators can still inspect the original and audit history under **已撤销**. Copies already delivered on an external platform follow that platform’s withdrawal rules. Erasing a source follows the separate governance operation and removes dependent material.

Use a stopped, checkpointed copy of the source instance. A nonempty SQLite WAL or rollback journal blocks intake. A database copied without its journal cannot prove that the omitted file held no committed changes. ZIP and directory intake share stable source row IDs. Keep the sealed source separate from the destination ledger. [Public synthetic backup](../../crates/aionema-migration/tests/fixtures/instance-v149.zip)

![Administrator audit after verifying receipt](../../assets/screens/receipt-review.png)

## Local review

Run these commands from the extracted package. On Windows, use `aionema-import.exe`.

```sh
./aionema-import inspect old.amembundle
./aionema-import inspect /path/to/sealed-maibot-instance
./aionema-import scopes /path/to/data/life.db
./aionema-import plan /path/to/data/life.db old.amembundle mapping.json
./aionema-import apply /path/to/data/life.db old.amembundle mapping.json RECEIPT
```

Copy the actual LifeId, source key and authorized destination from the first two outputs into the mapping. Pass the resulting `impact.receipt` to `apply`. A synthetic group mapping looks like this.

```json
{
  "life": "00000000-0000-4000-8000-000000000001",
  "namespace": "observatory-old",
  "routes": {
    "chat/stream-observatory": {
      "source_audience": "group",
      "to": {"platform":"console","account":"local","audience":"group","conversation":"Observatory","topic":null}
    }
  }
}
```

`only` selects source keys and their dependencies. `exclude` omits particular objects. Missing dependencies appear in the review. An optional per-route `actors` map connects verified source person IDs to native speakers. Display names do not establish identity.

To give a new life a persona, prepare a native birth profile with `name`, `source` and `grants`. Run `aionema-import init life.db birth.json` inside a new data directory. Map the `persona-library` source, set `birth_persona` to the item key printed by `inspect`, then review and apply before starting the host. The new life receives group or direct guidance according to the current audience. An active life can retain a persona as an archive record. Online account handover is a separate operation.

<a id="offline-continuity"></a>

## Keep an identity across sealed backups

For offline continuity, identify the previous deployment and source instance and record how you matched them. The first confirmed enrollment creates a LifeId. Later snapshots reuse it. Confirmed incoming messages retain their historical attribution, independent knowledge keeps its provenance, and messages with uncertain receipt remain in the administrator archive.

Inspect a sealed ZIP or instance directory containing the primary database. Create a private custody directory with `mkdir -m 700 custody` on Unix or a private user directory on Windows. Save a declaration as `declaration.json`. Its watermark is the operator's nonnegative sequence number for that source. Advance it for new content.

```json
{"deployment":"observatory","source_id":"receiver-a","operator":"local-admin","evidence":"Matched the instance and account in the sealed deployment inventory.","watermark":125}
```

For the first enrollment, supply a `rooms.json` with a `name` and the `routes` format described above. Use the actual source keys from inspection. Each route declares a source audience and a destination. Optional `only` and `exclude` lists select entries. Review any new receive-only scopes before the first LifeId is issued.

```sh
./aionema-import continuity-plan ./custody ./sealed.zip declaration.json rooms.json
./aionema-import continuity-apply ./custody ./sealed.zip declaration.json rooms.json RECEIPT
```

Replace `RECEIPT` with the preview's `receipt`, valid for 15 minutes. Keep the custody root, deployment and source ID for subsequent sealed inputs. Review their watermark, hashes, scopes and conflicts. If the result of a submission is unknown, plan again to find its registered LifeId. A replay of the same accepted input preserves its revision. Source erasures remain effective.

Open the reported `data_directory` in the shadow console on a separate port.

```sh
AIONEMA_DATA="/path/from/data_directory" AIONEMA_LISTEN="127.0.0.1:8788" ./aionema serve
```

Administrators can inspect room material, the source declaration, current watermark and fingerprints. The ledger remains staged. A live platform cutover requires separate evidence that the old writer stopped, the final increment arrived and sending authority transferred. [Synthetic backup](../../crates/aionema-migration/tests/fixtures/instance-v149.zip)

![Offline shadow console](../../assets/screens/continuity.png)
