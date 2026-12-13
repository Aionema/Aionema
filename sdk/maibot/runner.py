"""One local command from the pinned Birthday Plugin 1.1.0.

The host owns installation, isolation, authorization and delivery. This adapter
collects one reply candidate. It never registers hooks or forwards a chat ID.
"""
import asyncio
import hashlib
import json
import os
from pathlib import Path
import sys
from types import ModuleType, SimpleNamespace


# SodaCodeSave/MaiBot-Birthday-Plugin at f6a9cb489595a29ad10ea3827923cf94b4d4d06f.
SOURCE_SIZE = 7741
SOURCE_SHA256 = "78e6ab4a5fdfbedc5849f81621d4d2049c8075b03261a3ffc1ba66c91801cd0a"
STREAM = "local-command"
FIELDS = {"protocol", "action", "kind", "name", "text", "config", "storage", "request_id"}


def require(ok):
    if not ok:
        raise ValueError("unsupported birthday command invocation")


def unique(pairs):
    values = dict(pairs)
    require(len(values) == len(pairs))
    return values


def parse(line):
    require(0 < len(line) <= 256 * 1024)
    request = json.loads(line.decode("utf-8"), object_pairs_hook=unique)
    require(type(request) is dict and request.keys() == FIELDS)
    require(type(request["protocol"]) is int and request["protocol"] == 1)
    require(request["action"] == "invoke" and request["kind"] == "command")
    require(request["name"] == "birthday" and request["text"] in ("", "/birthday"))
    require(request["storage"] == {})
    token = request["request_id"]
    require(type(token) is str and token.strip() and len(token.encode("utf-8")) <= 512)
    config = request["config"]
    require(type(config) is dict and config.keys() <= {"enabled", "month", "day"})
    settings = {"enabled": True, "month": 1, "day": 1, **config}
    require(type(settings["enabled"]) is bool)
    for key, maximum in (("month", 12), ("day", 31)):
        require(type(settings[key]) is int and 1 <= settings[key] <= maximum)
    return token, settings


class Field:
    def __init__(self, *, default=None, default_factory=None, description=""):
        self.default = default
        self.factory = default_factory


class PluginConfigBase:
    def __init__(self):
        for key, field in vars(type(self)).items():
            if isinstance(field, Field):
                setattr(self, key, field.default if field.factory is None else field.factory())


class MaiBotPlugin:
    def __init__(self):
        self.config = self.config_model()


def command(name, *, description, pattern):
    require(name == "birthday" and pattern == "^/birthday$")

    def register(handler):
        handler.birthday_command = True
        return handler

    return register


def skip_hook(hook, *, name, description, mode, order, error_policy):
    require(hook == "maisaka.replyer.before_request" and name == "birthday_prompt_injector")
    require((mode, order, error_policy) == ("blocking", "late", "skip"))
    # Accept the pinned declaration only. There is deliberately no callable hook.
    return lambda handler: None


def install_facade():
    sdk = ModuleType("maibot_sdk")
    sdk.CONFIG_RELOAD_SCOPE_SELF = "self"
    sdk.MaiBotPlugin = MaiBotPlugin
    sdk.PluginConfigBase = PluginConfigBase
    sdk.Field = Field
    sdk.Command = command
    sdk.HookHandler = skip_hook
    sdk.types = ModuleType("maibot_sdk.types")
    sdk.types.ErrorPolicy = SimpleNamespace(SKIP="skip")
    sdk.types.HookMode = SimpleNamespace(BLOCKING="blocking")
    sdk.types.HookOrder = SimpleNamespace(LATE="late")
    sys.modules[sdk.__name__] = sdk
    sys.modules[sdk.types.__name__] = sdk.types


class Candidate:
    def __init__(self):
        self.active = False
        self.message = None

    async def text(self, message, stream_id):
        require(self.active and stream_id == STREAM and self.message is None)
        require(type(message) is str and 0 < len(message.encode("utf-8")) <= 4096)
        self.message = message


def discard(*args):
    pass


async def invoke(source, settings):
    install_facade()
    module = ModuleType("plugin")
    module.__file__ = "plugin.py"
    exec(compile(source, module.__file__, "exec"), vars(module))
    plugin = module.create_plugin()
    require(isinstance(plugin, MaiBotPlugin) and plugin.handle_birthday.birthday_command)
    plugin.config.plugin.enabled = settings["enabled"]
    plugin.config.birthday.month = settings["month"]
    plugin.config.birthday.day = settings["day"]
    candidate = Candidate()
    logger = SimpleNamespace(info=discard, warning=discard, debug=discard)
    plugin.ctx = SimpleNamespace(send=SimpleNamespace(text=candidate.text), logger=logger)
    await plugin.on_load()
    try:
        candidate.active = True
        success, _, level = await plugin.handle_birthday(stream_id=STREAM)
        require(success is True and level == 2 and candidate.message is not None)
    finally:
        candidate.active = False
        await plugin.on_unload()
    # The upstream final line describes prompt injection, which is not supported
    # here. Preserve the command's date and configuration, and state that limit.
    lines = candidate.message.splitlines()
    require(len(lines) == 3 and lines[2].startswith("今天（") and "）：" in lines[2])
    lines[2] = lines[2].split("）：", 1)[0] + "）：仅命令兼容，不支持生日提示注入（Hook）。"
    return "\n".join(lines)


def main():
    request_id, settings = parse(sys.stdin.buffer.readline(256 * 1024 + 1))
    path = Path(__file__).with_name("plugin.py")
    require(not path.is_symlink() and path.is_file())
    with path.open("rb") as stream:
        source = stream.read(SOURCE_SIZE + 1)
    require(len(source) == SOURCE_SIZE and hashlib.sha256(source).hexdigest() == SOURCE_SHA256)
    # Keep both Python and direct descriptor writes away from the protocol stream.
    with os.fdopen(os.dup(sys.stdout.fileno()), "wb") as channel:
        with open(os.devnull, "wb") as sink:
            os.dup2(sink.fileno(), sys.stdout.fileno())
            os.dup2(sink.fileno(), sys.stderr.fileno())
        text = asyncio.run(invoke(source, settings))
        response = dict(protocol=1, request_id=request_id, text=text, storage={}, logs=[])
        channel.write(json.dumps(response, ensure_ascii=False, allow_nan=False).encode("utf-8") + b"\n")


if __name__ == "__main__":
    try:
        main()
    except Exception:
        # Neither the input nor exceptions from a plugin belong in host diagnostics.
        sys.exit(1)
