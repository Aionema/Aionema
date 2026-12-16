# Aionema plugin catalog

[简体中文](README.zh-CN.md) · [Install a plugin](https://docs.aionema.chat/en/plugins/#native-catalog) · [Author guide](https://github.com/Aionema/Aionema-SDK/blob/main/docs/guide.en.md#catalog)

The [release index](index.json) lists native packages reviewed for the Aionema marketplace. A release identifies its publisher, source repository, Git revision, supported systems, permission list, runtime, file length and SHA-256. The catalog is shared across deployments. Each deployer chooses what to install and enable for their Life.

## Submit a release

1. Build your plugin with [Aionema-SDK](https://github.com/Aionema/Aionema-SDK). Commit the source in its own repository. Prepare a clean Aionema checkout alongside the plugin project.
2. Run `aionema-plugin catalog` in the plugin project. Supply your publisher name, a GitHub repository, the full source commit, release date and two short release notes. The CLI writes files locally.
3. Review the diff, run the validator below and submit a pull request containing the index change and the new file under `packages/<id>/<version>.aionema-plugin`. Include the command or event needed to try the plugin, permission changes and any external services or dependencies.

```sh
aionema-plugin catalog . --out ../Aionema/plugins \
  --publisher "<Your Publisher Name>" --repository "https://github.com/<Your Owner>/<Your Repository>" \
  --revision "$(git rev-parse HEAD)" --released "<YYYY-MM-DD>" \
  --notes-zh "<Your Chinese Release Notes>" --notes-en "<Your English Release Notes>" \
  --platforms linux,macos,windows
```

Replace the example metadata with your own. The submitted package and its runtime must be licensed for redistribution. The package can contain executable Python. Publish no credentials, private chats or local data.

## Verify the catalog

Run from the Aionema root. Validation checks the complete tree, parses each manifest and compares the package size, digest and runtime with the indexed record. A previous index additionally checks that older records remain intact. The verifier runs without a chat database or Python interpreter.

```sh
cargo run --locked -p aionema-gateway --bin aionema -- verify-catalog plugins
git show HEAD:plugins/index.json > previous-catalog.json
cargo run --locked -p aionema-gateway --bin aionema -- verify-catalog plugins previous-catalog.json
```

For the second check, use a baseline commit from before your proposed changes. Reviewers compare the package entry and worker source against the public commit, examine capabilities and dependencies, and test the requested behavior with synthetic inputs. The automated [PR check](../.github/workflows/plugin-catalog.yml) uses the base branch's validator and reads the proposed files without executing plugin code.

## Update or withdraw

Keep the same ID, publisher and repository. Use a higher version for any file or metadata change. Add the new record and retain all prior records. To withdraw a release, change only its `withdrawn` flag from `false` to `true`. Withdrawing a release disables that version when a deployment syncs. Previous versions remain identifiable by their original hashes.
