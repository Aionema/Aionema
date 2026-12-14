"use strict";

// Only match host diagnostics. Leave unrecognized messages and their contents intact.
(() => {
  const english = new Map([
    ["请选择最近 1 至 1000 张图片。", "Choose between 1 and 1,000 recent pictures."],
    ["请先启用图文记忆。", "Enable visual memory first."],
    ["请先预览要重建的图片。", "Preview the pictures to rebuild first."],
    ["每日调用上限应为 1 至 10000。", "Set a daily limit of 1–10,000 calls."],
    ["请先绑定规划模型，并试测和应用所需的视觉或文字向量服务。", "Choose a planner and apply the required vision and text embedding services first."],
    ["图片检索条件过长。", "The picture search is too long."],
    ["请先试测并应用图片向量服务。", "Test and apply an image embedding service first."],
    ["请单独选择一张图片进行检索。", "Select one image to search by."],
    ["请核对模型参数范围。", "Check the allowed range for each model parameter."],
    ["嵌入任务仅支持超时时间。", "Embedding tasks only support timeout settings."],
    ["该模型不支持所选思考力度。", "This model does not support the selected reasoning effort."],
    ["请选择一个任务或一份模型配置。", "Choose a task or a model profile."],
    ["任务参数已变化，请重新测试。", "Task parameters changed. Run a fresh test."],
    // Console and platform access
    ["导入结果已改变，请重新预览。", "The import results changed. Preview them again."],
    ["无法读取文件或完成隔离回放。", "Couldn’t read the file or complete the isolated replay."],
    ["平台服务暂时不可用。", "The platform service is temporarily unavailable."],
    ["请使用管理员访问令牌登录。", "Sign in with an administrator access token."],
    ["此操作未获授权。", "You don’t have permission to do this."],
    ["没有找到这项资料。", "Item not found."],
    ["此会话未获授权。", "Access to this chat hasn’t been granted."],
    ["消息或图片格式无效。", "Invalid message or image format."],
    ["主体状态已变化，请刷新后重试。", "The Life’s state changed. Refresh and try again."],
    ["消息编号已经用于其他内容。", "Another message already uses this ID."],
    ["本地服务未能完成此操作。", "The local service couldn’t complete the operation."],
    ["请填写平台的数字账号与会话 ID", "Enter the numeric platform account and chat ID."],
    ["话题 ID 仅用于 Telegram 的数字话题", "Use a numeric topic ID for Telegram topics only."],
    ["关闭研究会话后才能向日常主线发送消息", "Close the research session before sending a message to the mainline."],

    // Model comparison and replay
    ["请先用所选会话的资料比较模型，再为整个主体切换绑定。", "Compare models using the selected chat before switching models for the entire Life."],
    ["上个版本的服务配置已变化，请重新比较。", "The previous service profile changed. Compare the models again."],
    ["所选资料版本已改变或超出会话范围。", "Selected items changed or belong to a different chat."],
    ["找不到本次登录在当前会话创建的比较。", "No comparison was created in this chat during the current sign-in session."],
    ["模型比较授权已过期。", "Authorization for this comparison expired."],
    ["四项比较问题均需填写，每项最多 512 字。", "Complete all four questions. Each allows up to 512 characters."],
    ["所选资料超过每次比较 32 KiB 的输入上限。", "Selected material exceeds the 32 KiB input limit per comparison."],
    ["比较服务的版本或输出用量与授权不符。", "The comparison service version or output usage differs from what was authorized."],
    ["请先完成并查看四组模拟结果。", "Complete and review all four simulations first."],
    ["比较记录已清理或不属于此会话。", "The comparison was cleared or belongs to a different chat."],
    ["人格状态重放失败，原观察仍保留。", "Personality replay failed. The original observations are still available."],
    ["人格状态计算失败，未请求外部模型。", "Personality processing failed. The external model wasn’t called."],

    // Branches and local probes
    ["本机 Ethos5M 与 E5 版本不匹配，请重新核对分支起点。", "The local Ethos5M and E5 versions don’t match. Review the branch starting point."],
    ["请恢复创建分支时使用的本机模型。", "Restore the local model used to create this branch."],
    ["本机正在运行其他人格试验，请稍后重试。", "Another personality trial is running locally. Try again shortly."],
    ["请检查人格干预的参数与确认信息。", "Check the intervention settings and confirm your choice."],
    ["已设置手动模型路径，不能自动覆盖。", "Automatic updates are off for this custom model path."],
    ["本机正在下载模型，请等待安装完成。", "The model is downloading. Wait for installation to finish."],
    ["当前部署的神经探针不可用。", "The neural probe is unavailable on this deployment."],
    ["本机文本编码器不可用。请使用预编码样本。", "The local text encoder is unavailable. Use a pre-encoded sample."],
    ["原文样本须包含 1 至 8 个事件，最多 8 个候选。", "Text samples need 1–8 events and up to 8 candidates."],
    ["每条文本最多 1 KiB，合计最多 8 KiB。", "Each text entry can contain up to 1 KiB, with a total limit of 8 KiB."],
    ["无法编码原文样本，请检查事件顺序、文本、元数据与候选。", "Couldn’t encode the text sample. Check event order, text, metadata and candidates."],
    ["本机探针正在计算，请稍后重试。", "The local probe is busy. Try again shortly."],
    ["每个样本须包含 1 至 8 个事件。", "Each sample must contain 1–8 events."],
    ["网页探针仅接受 active、idle 或 padding 事件，身份写入上限须为零，证据引用须留空。", "Use active, idle or padding events. Set the identity write limit to zero and leave evidence references empty."],
    ["样本未通过推理检查，请核对事件序号、特征与候选。", "The sample failed validation. Check event numbers, features and candidates."],
    ["样本请求超过 256 KiB。", "The sample request exceeds 256 KiB."],
    ["样本请求须使用 JSON。", "Submit the sample as JSON."],
    ["样本格式无效，请检查样本类型和字段。", "Check the sample type and fields."],
    ["本机计算已超时，请缩短样本后重试。", "Local processing timed out. Try a shorter sample."],

    // Model downloads and Life archives
    ["内置模型清单无效，请更新程序。", "The built-in model manifest is invalid. Update Aionema."],
    ["模型目录包含链接或非常规路径，已停止安装。", "Installation stopped because the model folder contains a link or an unexpected path."],
    ["目标目录已有其他文件，已保留原件。请检查本机模型目录。", "The destination already contains files. Aionema kept them intact. Check the local model folder."],
    ["另一进程正在安装模型，请稍后重试。", "Another process is installing the model. Try again shortly."],
    ["无法读写本机模型目录，请检查权限和可用空间。", "Can’t read or write the local model folder. Check permissions and free space."],
    ["下载中断，请检查网络后重试。已校验的文件会保留。", "Download interrupted. Check the network and retry. Verified files are kept."],
    ["模型服务返回了不受信任的下载地址。", "The model service returned an untrusted download URL."],
    ["模型文件大小或 SHA-256 校验失败，未启用。", "The model failed the file size or SHA-256 check and remains disabled."],
    ["模型与本机推理程序不兼容，未启用。", "This model is incompatible with the local inference engine and remains disabled."],
    ["另一个生命档案操作正在运行，请稍后重试。", "Another Life archive operation is in progress. Try again shortly."],
    ["档案超过网页传输上限，请使用本机 life-export。", "The archive exceeds the web transfer limit. Run life-export locally."],

    // Model tasks
    ["请选择支持这项任务的模型接口。", "Choose a model endpoint that supports this task."],
    ["测试超时，请检查模型服务或延长超时时间。", "The test timed out. Check the model service or increase the timeout."],
    ["连接失败，请检查服务地址和网络。", "Connection failed. Check the service URL and network."],
    ["请检查密钥和模型访问权限。", "Check the API key and model access permissions."],
    ["服务限流，请稍后再试或检查账户额度。", "The service is rate limiting requests. Try again later or check your quota."],
    ["服务响应超过大小上限。", "The response exceeds the size limit."],
    ["未收到有效描述，请检查模型是否支持图片输入和文字输出。", "No valid description received. Check that the model accepts images and returns text."],
    ["未收到有效向量，请检查嵌入模型和接口格式。", "No valid vector received. Check the embedding model and endpoint format."],
    ["模型拒绝了测试样本。", "The model declined the test sample."],
    ["模型输出中断，请检查输出长度限制。", "The model stopped early. Check the output limit."],
    ["请检查模型服务配置和任务类型。", "Check the model profile and task type."],
    ["本次测试已取消。", "Test cancelled."],

    // Personality
    ["请在启用人格时选择如何处理档案中的观察。", "Choose how to handle archived observations when enabling this personality."],
    ["停用人格时不能请求下载。", "Downloads are unavailable while disabling the personality."],
    ["本程序未包含 Ethos5M。", "This build doesn’t include Ethos5M."],
    ["延续需要档案中记录的模型版本。请先恢复原有文件。", "Restore the original files to continue with the model version recorded in the archive."],
    ["请先为当前人格绑定外部模型。", "Assign an external model to this personality first."],
    ["当前人格授权的是其他模型版本，请恢复原有文件。", "Restore the model files authorized for this personality."],
    ["本机尚未加载匹配的 Ethos5M 和 E5 资产。", "Load matching Ethos5M and E5 assets on this host."],
    ["本机模型版本与原档案不符，已保留待延续的记录。", "The local model differs from the archived version. Observations are saved for later continuation."],
    ["人格模型已改变。请检查原模型，或明确停用后重新启用。", "The personality model changed. Check the original model or disable and re-enable the personality."],
    ["当前人格需要外部模型。未调用模拟回复，请重新绑定模型。", "This personality requires an external model. Assign one again to resume replies. No simulation ran."],
    ["当前人格模型与授权版本不符或不可用，已停止本轮决策。", "The authorized personality model is unavailable or its version changed. This turn stopped."],
    ["本程序未启用所需的 Ethos5M 支持，未发送回复。", "This build lacks the required Ethos5M support. No reply was sent."],

    // Plugin catalog and execution
    ["MaiBot 目录格式异常，请保留上次同步结果。", "The MaiBot catalog format is invalid. Keep the last synced copy."],
    ["同步 MaiBot 目录超时，请稍后重试。", "MaiBot catalog sync timed out. Try again shortly."],
    ["无法连接 MaiBot 官方目录，请检查网络。", "Couldn’t connect to the official MaiBot catalog. Check the network."],
    ["读取 MaiBot 目录时网络中断。", "Connection lost while reading the MaiBot catalog."],
    ["无法初始化目录连接。", "Couldn’t open a connection to the catalog."],
    ["上游插件版本或文件校验值不匹配。未安装，请先重新同步目录。", "Version or checksum mismatch. Sync the catalog again before installing."],
    ["清除概率须在 0 和 1 之间。", "Enter a removal probability between 0 and 1."],
    ["请核对生日的月份和日期。", "Check the birthday month and day."],
    ["本机需要 Python 3.10 或更新版本才能分析此插件。", "Plugin analysis requires Python 3.10 or later on this host."],
    ["无法读取发布版本的清单与入口文件。请检查网络或插件结构。", "Couldn’t read the release manifest or entry point. Check the network and plugin structure."],
    ["插件未声明发送文本的权限，未安装。", "Installation stopped because the plugin didn’t declare permission to send text."],
    ["无法解析模块，单个插件最多加载 8 个同目录 Python 文件。", "Couldn’t resolve the module. Each plugin can load up to eight Python files from the same folder."],
    ["请选择模拟回执状态。", "Choose a simulated receipt status."],
    ["订阅需要 Python 3.10 或更新版本。", "Subscriptions require Python 3.10 or later."],
    ["插件提示合计超过 8 KiB。", "Combined plugin hints exceed 8 KiB."],
    ["该标识属于内置或受支持的上游插件，请为自建插件选择其他标识。", "A built-in or supported upstream plugin already uses this ID. Choose another ID for your plugin."],
    ["同一插件的不同内容需要更高的版本号。", "Publishing different content under the same plugin ID requires a higher version number."],
    ["本机插件库已达到 256 项。", "The local library has reached its limit of 256 plugins."],
    ["搜索词最多 120 个字符。", "Search terms can contain up to 120 characters."],
    ["相同 ID 的另一个来源已安装。请先核对来源并卸载旧包。", "A plugin with this ID is installed from another source. Verify the source and uninstall the old package first."],
    ["插件状态、确认或 Python 环境不满足该操作。", "Check the plugin status, required confirmation and Python environment."],
    ["插件设置的字段、类型或长度不符合清单。", "Check the setting names, types and lengths against the plugin manifest."],
    ["请检查插件清单、组件、权限、配置和源文件。每个注入点都要声明同名权限。", "Check the plugin manifest, components, permissions, settings and source files. Each hook needs a permission with the same name."],
    ["插件运行失败。请检查 Python 版本、插件入口、声明的能力与配置。", "Plugin execution failed. Check the Python version, entry point, declared capabilities and settings."],
    ["插件返回的内容超出授权或格式不正确，已拒绝结果。", "The host rejected the plugin result because its format was invalid or it exceeded the granted permissions."],
    ["请选择已注册的组件。消息和钩子输入上限为 16 KiB，其他组件为 4 KiB。", "Choose a registered component. Message and hook inputs allow 16 KiB, other components 4 KiB."],
    ["当前插件需要尚未支持的模块、配置或接口，未安装。", "Installation stopped because this plugin requires an unsupported module, setting or interface."],
    ["插件执行超时，结果未提交。", "Plugin execution timed out. The result was discarded."],
    ["本机插件正在运行，请稍后再试。", "A local plugin is running. Try again shortly."],
    ["运行插件需要 Python 3.10 或更新版本。", "Plugins require Python 3.10 or later."],
    ["目录正在同步。", "Catalog sync is in progress."],
    ["请使用 SDK 生成的原生插件包，文件上限为 512 KiB。", "Use a native plugin package created by the SDK, up to 512 KiB."],
    ["请用英文逗号分隔 user 和 assistant，最多 64 条。", "Enter up to 64 roles using user and assistant, separated by commas."],

    // Reflection and predictions
    ["关闭研究分支后再调度日常反思任务", "Close the research branch before scheduling a daily reflection."],
    ["请先为当前会话选用模型服务", "Select a model service for this chat first."],
    ["关闭研究分支后再预测日常会话", "Close the research branch before making predictions in daily chat."],
  ]);

  const chinese = new Map([
    ["missing settings directory", "找不到本机设置目录。"],
    ["invalid selected model profile", "已选模型配置无效，请重新选择。"],
    ["unknown profile", "找不到该模型配置。"],
    ["unsupported operator settings database version", "管理台设置数据库版本不受支持，请更新恒宇。"],
    ["administrator tokens need at least 24 characters", "管理员访问令牌至少需要 24 个字符。"],
    ["invalid administrator name", "管理员名称无效。"],
    ["invalid profile name", "模型配置名称无效。"],
    ["expected model profile", "请提供模型配置。"],
    ["environment variable access is managed by the deployer", "通过环境变量读取密钥的权限由部署者管理。"],
    ["invalid model profile", "模型配置无效。"],
    ["check the model, API base and credential", "请核对模型名称、服务根地址和密钥。"],

    // File uploads and archives
    ["invalid upload name", "上传文件名无效。"],
    ["invalid file encoding", "文件编码无效。"],
    ["birth requires a staged ledger", "请在待启用的账本中创建主体。"],
    ["invalid local archive directory", "本机档案目录无效。"],
    ["invalid archive filename", "档案文件名无效。"],

    // Platform adapters
    ["invalid platform API base", "平台接口根地址无效。"],
    ["invalid platform identifier", "平台标识无效。"],
    ["platform payload exceeds its limit", "平台消息超过大小上限。"],
    ["invalid OneBot event", "OneBot 事件格式无效。"],
    ["invalid Telegram update", "Telegram 更新格式无效。"],
    ["OneBot self ID is required", "请填写 OneBot 自身账号 ID。"],
    ["OneBot callback secret is required", "请填写 OneBot 回调密钥。"],
    ["invalid OneBot message segments", "OneBot 消息段格式无效。"],
    ["invalid OneBot media", "OneBot 媒体格式无效。"],
    ["unsupported adapter image", "适配器不支持这种图片。"],
    ["invalid Telegram bot token format", "Telegram 机器人令牌格式无效。"],
    ["Telegram webhook secret is required", "请填写 Telegram webhook 密钥。"],
    ["invalid Telegram webhook secret format", "Telegram webhook 密钥格式无效。"],
    ["invalid Telegram media", "Telegram 媒体格式无效。"],
    ["invalid Telegram media path", "Telegram 媒体路径无效。"],

    // Console validation
    ["unknown reflection provider", "找不到所选反思服务。"],
    ["adapter token needs at least 24 characters", "适配器令牌至少需要 24 个字符。"],
    ["local worker stopped", "本机工作进程已停止。"],
    ["an active research branch is required", "请先打开研究分支。"],
    ["unsupported platform", "当前平台不受支持。"],
    ["invalid conversation", "会话标识无效。"],
    ["image exceeds 2 MiB", "图片上限为 2 MiB。"],
    ["invalid image encoding", "图片编码无效。"],
    ["invalid message id", "消息 ID 无效。"],
    ["invalid delivery receipt", "投递回执无效。"],

    // Research and operator permissions
    ["scope temporarily paused for a mainline repair", "主线修订期间，该会话已暂停。"],
    ["open an authorized research session first", "请先开启获准的研究会话。"],
    ["operator or scope mismatch", "操作员或授权范围不匹配。"],
    ["item is outside the authorized research object set", "该条目超出研究授权范围。"],
    ["unknown checkpoint item", "检查点中没有该条目。"],
    ["a native life is required", "此操作需要恒宇原生主体。"],
    ["a daily operator login is required", "请使用日常操作员身份登录。"],
    ["the operator login is revoked", "当前登录授权已被撤销，请重新登录。"],
    ["close this room's research session before modifying mainline state", "请先关闭此会话的研究分支，再修改主线。"],
    ["invalid research authorization", "研究授权无效。"],
    ["close the open experiment before switching", "请先关闭当前实验，再切换。"],
    ["the conversation has no catalog items to edit", "该会话暂无可编辑的学习条目。"],
    ["research branch changed", "研究分支已变化，请重新打开。"],
    ["item unavailable", "条目暂不可用。"],
    ["a bounded label, value and edit reason are required", "请填写名称、内容和修订原因，并检查长度。"],
    ["native fact keys are stable", "原生事实的标识不可更改。"],
    ["only stickers accept image replacements", "仅表情包支持替换图片。"],
    ["research mode required", "请先开启研究模式。"],
    ["save a branch edit before preparing a repair", "请先保存分支修订，再预览主线修订。"],
    ["another editor has paused this scope", "另一位编辑已暂停该会话。"],
    ["this room requires a verified personality readout", "此会话需要经过验证的人格状态读数。"],
    ["a verified personality and a bound external model are required", "请先验证人格并绑定外部模型。"],

    // Archive intake
    ["browser upload exceeds 2 MiB; use the local importer", "网页上传上限为 2 MiB，请改用本机 aionema-import。"],
    ["expanded archive exceeds browser limit; use the local importer", "档案解压后超过网页上限，请改用本机 aionema-import。"],
    ["expanded components exceed browser limit; use the local importer", "组件解压后超过网页上限，请改用本机 aionema-import。"],
    ["more than 2000 objects; use the local importer", "条目超过 2000 项，请改用本机 aionema-import。"],
    ["invalid source size", "来源文件为空或超过大小上限。"],
    ["source text must be UTF-8", "请使用 UTF-8 编码的来源文件。"],
    ["selection refers to an unknown item", "所选条目已变化，请重新选择。"],
    ["duplicate source object", "来源条目重复。"],
    ["mapping names an absent source scope", "映射的来源范围不存在。"],
    ["invalid actor mapping", "发言人映射无效。"],
    ["separate source conversations require separate destination rooms", "请将不同来源会话分别映射到不同的目标会话。"],
    ["selected image unavailable", "所选图片不可用。"],
    ["invalid source database digest", "来源数据库校验值无效。"],
    ["mapping belongs to a different life", "该映射属于另一个主体。"],

    // Provider transport
    ["model service timed out", "模型服务超时，请稍后重试。"],
    ["could not connect to the configured model service", "无法连接模型服务，请检查地址和网络。"],
    ["model response exceeded the size limit", "模型响应超过大小上限。"],
    ["model service blocked or refused the request", "模型服务拒绝了请求。"],
    ["model service returned an incomplete generation", "模型输出不完整。"],
    ["this provider has no grant for the requested evidence scope", "模型服务未获准读取这些来源。"],
    ["unknown provider profile", "找不到所选服务配置。"],
  ]);

  // Only a three-digit HTTP status can vary in these messages.
  const httpErrors = [
    [/^模型下载服务返回 HTTP ([1-5]\d{2})，请稍后重试。$/, "The model download service returned HTTP $1. Try again later."],
    [/^模型服务返回 HTTP ([1-5]\d{2})，请检查接口地址和模型名称。$/, "The model service returned HTTP $1. Check the endpoint URL and model name."],
    [/^MaiBot 目录返回 HTTP ([1-5]\d{2})，请稍后再试。$/, "The MaiBot catalog returned HTTP $1. Try again later."],
  ];

  window.uiError = (message) => {
    if (typeof message !== "string") return message;
    if (uiLocale() !== "en")
      return chinese.get(message) ??
        message.replace(/^model service returned HTTP ([1-5]\d{2})$/, "模型服务返回 HTTP $1。");
    if (english.has(message)) return english.get(message);
    for (const [pattern, translation] of httpErrors) {
      if (pattern.test(message)) return message.replace(pattern, translation);
    }
    return message;
  };
})();
