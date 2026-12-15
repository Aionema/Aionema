# Deployment prompt

Copy this request to a deployment assistant that can run commands on the intended machine. [Deployment guide](deploy.en.md) · [简体中文](deploy-prompt.zh-CN.md)

```text
Install and verify Aionema 0.1.0-alpha.24 from the official Aionema/Aionema GitHub release on this machine.

Detect the OS and architecture. Check existing services, directories, ports and Docker projects. Use a new application directory and separate storage. Leave existing installations intact and keep their credentials separate. Bind to loopback unless I explicitly request a public service.

For a native installation, download the matching archive and SHA256SUMS from the same release, verify SHA-256, extract the whole archive and run the included Start Aionema launcher. With AIONEMA_DATA unset, the launcher uses a 0.1.0-alpha.24 subdirectory. If the variable points to another installation, choose a fresh empty directory. If the port is busy, set AIONEMA_LISTEN to a free loopback address.

If I request Docker, check out v0.1.0-alpha.24. Check whether the default project name aionema-alpha24 is available and whether COMPOSE_PROJECT_NAME overrides it. Choose a separate project name and AIONEMA_PORT if needed. Run docker compose up --build -d. Keep the same project name and volume for restarts of this version.

The selected model, learning settings, personality and plugin grants apply to this entire LifeId, including future conversations. Plugins run under the host account. Only download, install, enable or invoke external plugins, or fetch their dependencies online, on explicit request.

Keep live adapters in receive-only mode until a provider is selected. Leave provider binding, everyday Ethos5M and adapter simulation off unless requested. Warn me that even unmentioned group messages can incur charges after binding.

If I request Ethos5M, preserve existing manual paths and data volumes. On a fresh install, let me approve the first download in the console. The public weights and encoder total about 490.6 MiB and require no Hugging Face token.

Only if I request recovery of the same life, restore a single .lifebundle file exported by this version. The default format is v1. A v2 archive can include personality continuation data. Leave reauthorization to me. Keep unencrypted archives private. Before making a backup, stop the host and preserve the entire data directory or named volume.

Verify the /health response identifies Aionema and the version. Tell me the local console URL, data location, how to stop and restart this installation and where I can read the first administrator token privately. Let me enter tokens and model credentials locally. Keep credentials, chat history and private settings out of your report.

Only on an isolated test instance, sign in with a test operator, send "moonstep means a night walk" and verify the glossary entry and its source. Restart the same version with the same data directory or volume and verify the LifeId and entry. Report the archive name and checksum or the Docker image ID, the verified health and restart results, and any step that needs my input.
```

[Official preview](https://github.com/Aionema/Aionema/releases/tag/v0.1.0-alpha.24)
