# Deployment prompt

Copy this request to a deployment assistant that can run commands on the intended machine. [Deployment guide](deploy.en.md) · [简体中文](deploy-prompt.zh-CN.md)

```text
Install and verify Aionema 0.1.0-alpha.16 from the official KohakuKirisame/Aionema GitHub release on this machine.

Detect the OS and architecture. Use a new application directory. Find an existing Aionema service or data directory before making changes and preserve its identity, credentials and data. Before upgrading an existing deployment, stop the host and make a local backup of the entire data directory or named volume. For a native installation, download the matching archive and SHA256SUMS from the same release, verify SHA-256, extract the whole archive and run the included Start Aionema launcher. If I request Docker, check out v0.1.0-alpha.16, run docker compose up --build -d and retain the named volume. Keep the default loopback binding unless I explicitly request a public service.

Keep live adapters in receive-only mode until a provider is selected. Leave provider binding, everyday Ethos5M and adapter simulation off unless requested. Warn me that even unmentioned group messages can incur charges after binding.

If I request Ethos5M, preserve existing manual paths and data volumes. On a fresh install, let me approve the first download in the console. The public weights and encoder total about 490.6 MiB and require no Hugging Face token.

Verify the /health response identifies Aionema and the version. Tell me the local console URL, data location, how to stop and restart this installation and where I can read the first administrator token privately. Let me enter tokens and model credentials locally. Keep credentials, chat history and private settings out of your report.

On a fresh test installation, sign in with a test operator, send "moonstep means a night walk", verify the glossary entry and its source, restart and verify the same LifeId and entry. On an existing installation, use a separate temporary data directory for that smoke test. Report the archive name and checksum or the Docker image ID, the verified health and restart results, and any step that needs my input.
```

[Official preview](https://github.com/KohakuKirisame/Aionema/releases/tag/v0.1.0-alpha.16)
