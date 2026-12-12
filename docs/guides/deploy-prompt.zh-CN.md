# 给部署助手的 Prompt

将下列请求复制给能在目标机器执行命令的部署助手。[部署指南](deploy.zh-CN.md) · [English](deploy-prompt.en.md)

```text
请在本机从 GitHub 官方仓库 KohakuKirisame/Aionema 的 0.1.0-alpha.14 预览版安装并验证恒宇。

先识别操作系统和 CPU 架构，使用新的程序目录。检查是否已存在恒宇服务或数据目录，保留原 LifeId、凭据和资料。升级已有实例前，停止宿主并在本机备份整个数据目录或命名卷。本地安装时，从同一 Release 下载匹配的压缩包和 SHA256SUMS，验证 SHA-256，完整解压并运行随包的 Start Aionema 启动器。如果我指定 Docker，签出 v0.1.0-alpha.14，运行 docker compose up --build -d，保留命名数据卷。默认使用回环监听，公开服务需要我明确指定。

核对 /health 中的应用名与版本。告诉我本机管理台地址、数据位置、停止和重启方法，以及我可以在哪里私下读取首次管理员令牌。令牌与模型密钥由我在本机输入。报告只写验证结果，不包含凭据、聊天原文和私有设置。

对全新测试实例，用测试管理员登录，发送一句“星门就是集合地点”，验证黑话及对应来源，重启后再次核对相同 LifeId 和条目。如果机器上已有日常实例，请另用临时数据目录做这项测试。最后报告压缩包文件名及校验值，或 Docker 镜像 ID，并列出健康检查、重启结果和需要我决定的问题。
```

[官方预览版](https://github.com/KohakuKirisame/Aionema/releases/tag/v0.1.0-alpha.14)
