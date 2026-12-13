"""Contract checks with self-contained, synthetic source only."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import textwrap
import unittest

BRIDGE = Path(__file__).with_name("bridge.py").resolve()
EXAMPLE = r'''
from __future__ import annotations
from maibot_sdk import Command, EventHandler, Field, MaiBotPlugin, PluginConfigBase
from maibot_sdk.components import Tool
from maibot_sdk.types import EventType, ToolParameterInfo, ToolParamType

DEFAULT = "Welcome"
class Greetings(PluginConfigBase):
    salutation: str = Field(default=DEFAULT, description="Opening word")
    loud: bool = Field(False)

class Options(PluginConfigBase):
    names: Greetings = Field(default_factory=Greetings)
    points: int = Field(default=4)

class Example(MaiBotPlugin):
    config_model = Options

    async def on_load(self):
        self.ctx.logger.info("load %s", self.config.points)

    async def on_unload(self):
        self.ctx.logger.debug("unload")

    @Command("greet", description="Greet a visitor", pattern=r"^/hello\s+(?P<visitor>\w+)$")
    async def say(self, stream_id, match, visitor, **kwargs):
        print("not a protocol frame")
        assert match.group(1) == visitor
        assert kwargs["plain_text"] == "/hello " + visitor
        cfg = await self.ctx.config.get_all()
        assert cfg["names"]["salutation"] == self.config.names.salutation
        line = (await self.ctx.config.get("names.salutation")) + " " + visitor
        if self.config.names.loud:
            line = line.upper()
        assert await self.ctx.send.text(text=line, stream_id=stream_id)
        return True, "internal success", 2

    @Tool(name="add", parameters=[
        ToolParameterInfo(name="n", param_type=ToolParamType.INTEGER, required=True),
        ToolParameterInfo(name="stream_id", param_type=ToolParamType.STRING, required=True)])
    async def add(self, n: int, stream_id: str):
        assert stream_id == "local-command"
        return {"success": True, "content": str(n+self.config.points)}

    @EventHandler("observe", event_type=EventType.ON_MESSAGE)
    async def observe(self, plain_text, **kwargs):
        self.ctx.logger.info("length %s", len(plain_text))

def create_plugin():
    return Example()
'''


def source(body, decoration='@Command("test", pattern=r"^/test$")'):
    return """from maibot_sdk import Command, MaiBotPlugin, HookHandler
class Demo(MaiBotPlugin):
    %s
    async def handler(self, **kwargs):
%s
def create_plugin():
    return Demo()
""" % (decoration, textwrap.indent(body, "        "))


class BridgeTests(unittest.TestCase):
    def call(self, code, *, probe=False, ok=True, **values):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "plugin.py"
            path.write_text(textwrap.dedent(code), encoding="utf-8")
            args = [sys.executable, "-I", "-B", "-S", "-X", "utf8", str(BRIDGE)]
            request = dict(protocol=1, request_id="synthetic", action="invoke", kind="command",
                           name="test", text="", config={}, storage={})
            request.update(values)
            if probe:
                args.append("inspect")
            result = subprocess.run(args, cwd=tmp, capture_output=True, timeout=6,
                                    input=json.dumps(request).encode() + b"\n")
            self.assertEqual(list(Path(tmp).iterdir()), [path])
        if not ok:
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(result.stdout, b"")
            self.assertNotIn(b"secret-marker", result.stderr)
            return
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.count(b"\n"), 1)
        output = json.loads(result.stdout)
        if not probe:
            self.assertEqual(set(output), {"protocol", "request_id", "text", "storage", "logs"})
            self.assertEqual((output["request_id"], output["protocol"]), ("synthetic", 1))
        return output

    def test_analysis_is_static_and_bounded(self):
        # Even a pre-declaration exception cannot run in inspection mode.
        doc = self.call(EXAMPLE.replace("DEFAULT =", "raise RuntimeError('secret-marker')\nDEFAULT ="),
                        probe=True)
        self.assertEqual([x["name"] for x in doc["components"]], ["greet", "add", "observe"])
        self.assertEqual(doc["capabilities"], ["log", "reply"])
        self.assertEqual({x["key"]: x["default"] for x in doc["settings"]},
                         {"names_salutation": "Welcome", "names_loud": False, "points": 4})
        self.assertTrue(doc["limitations"])
        for bad in [
            "open('marker','w')\n" + source("pass"),
            "from .helper import log\n" + source("pass"),
            "import subprocess\n" + source("pass"),
            source("return await self.ctx.llm.generate('secret-marker')"),
            source("return await self.ctx.config.get_plugin('other')"),
            source("pass", '@HookHandler("x")'),
            source("pass"),
            source('return "x"').replace("handler(self, **kwargs)", "handler(self, user_id)"),
            source('return "x"').replace("create_plugin()", "create_plugin(required)"),
            source('return "x"', r'@Command("test", pattern=r"^/foo (?P<stream_id>.*)$")'),
            source("pass", '@Command("NotAscii!")'),
            source("pass", '@Command("x", platforms=["qq"])'),
            EXAMPLE.replace('Field(default=4)', 'Field(default=make_default())'),
            " " * (128*1024+1),
        ]:
            with self.subTest(bad=bad[:40]):
                self.call(bad, probe=True, ok=False)

    def test_command_config_and_lifecycle(self):
        data = self.call(EXAMPLE, name="greet", text="Mira",
                         config={"names_salutation": "Hello", "names_loud": True, "points": 5})
        self.assertEqual(data["text"], "HELLO MIRA")
        self.assertEqual(data["logs"], ["load 5", "unload"])
        self.call(EXAMPLE, name="greet", text="too many parts", ok=False)
        self.call(EXAMPLE, name="greet", text="Mira", config={"points": True}, ok=False)

    def test_manual_tools_and_events(self):
        data = self.call(EXAMPLE, kind="tool", name="add", text='{"n":8}')
        self.assertEqual(data["text"], "12")
        for raw in ('{"n":true}', '{"n":3,"stream_id":"other"}', '{"n":1,"n":2}', '{}'):
            self.call(EXAMPLE, kind="tool", name="add", text=raw, ok=False)
        event = self.call(EXAMPLE, kind="event", name="observe", text="night")
        self.assertEqual(event["text"], "")
        self.assertIn("length 5", event["logs"])

    def test_alias_group_and_unregistered_hook(self):
        plugin = '''
import maibot_sdk as m
from maibot_sdk.components import Command as Cmd

class Commands(m.MaiBotPlugin):
    @m.HookHandler("ignored", name="not_callable")
    async def ignored(self):
        raise RuntimeError("secret-marker")

    @Cmd("test", pattern=r"^/(?:welcome|hey) (?P<who>.+)$")
    def run(self, who, plain_text):
        return True, who + " via " + plain_text, 2

def create_plugin():
    plugin = Commands()
    return plugin
'''
        info = self.call(plugin, probe=True)
        self.assertEqual(len(info["components"]), 1)
        self.assertIn("HookHandler", " ".join(info["limitations"]))
        self.assertEqual(self.call(plugin, text="Mira")["text"], "Mira via /welcome Mira")
        self.call(plugin, name="not_callable", ok=False)

    def test_storage_and_return_values(self):
        code = source('self.ctx.storage["key"] += "!"\nreturn True, self.ctx.storage["key"], 2')
        result = self.call(code, storage={"key": "value"})
        self.assertEqual(result["storage"], {"key": "value!"})
        self.assertEqual(result["text"], "value!")
        self.call(code, storage={"key": 3}, ok=False)
        self.call(source('return False, "secret-marker", 2'), ok=False)
        self.call(source('return "x" * 4097'), ok=False)

    def test_virtual_package_and_unsent_tool_candidate(self):
        plugin = '''
import shutil
from pathlib import Path
from maibot_sdk import MaiBotPlugin, Tool, Field, PluginConfigBase
from maibot_sdk.types import ToolParameterInfo, ToolParamType
ROUTE = "notice"
class Options(PluginConfigBase):
    delay: int = Field(default=1, ge=0)
class Annotator(MaiBotPlugin):
    config_model = Options
    @Tool(ROUTE, parameters=[ToolParameterInfo(name="text", param_type=ToolParamType.STRING)])
    async def draft(self, text="", **kwargs):
        receipt = await self.ctx.send.text(
            "draft " + text, kwargs["stream_id"], return_details=True,
            storage_message=False, sync_to_maisaka_history=True, maisaka_source_kind="draft")
        assert receipt["sent"] is False and receipt["simulated"] and receipt["message_id"] is None
        return {"success": receipt["sent"], "content": "secret-marker"}
def create_plugin():
    root = Path(__file__).resolve().parent
    assert (root / "plugin.py").exists()
    if (root / "extra.ini").exists():
        shutil.copy2(root / "extra.ini", root / "settings.ini")
    return Annotator()
'''
        info = self.call(plugin, probe=True)
        self.assertIn("sent=false", " ".join(info["limitations"]))
        for value in ("Mira", '{"text":"Mira"}'):
            result = self.call(plugin, kind="tool", name="notice", text=value)
            self.assertIn("未发送", result["text"])
            self.assertIn("draft Mira", result["text"])
            self.assertNotIn("secret-marker", result["text"])
        self.call(plugin, kind="tool", name="notice", text="Mira", config={"delay":-1}, ok=False)
        self.call(plugin.replace('if (root / "extra.ini").exists():', "if True:"),
                  kind="tool", name="notice", text="Mira", ok=False)
        self.call(plugin.replace('Path(__file__)', 'Path("/etc")'),
                  kind="tool", name="notice", text="Mira", ok=False)

    def test_reject_other_stream_and_duplicate_proposals(self):
        self.call(source('await self.ctx.send.text("secret-marker", "other")'), ok=False)
        self.call(source('await self.ctx.send.text("A", kwargs["stream_id"])\n'
                         'await self.ctx.send.text("B", kwargs["stream_id"])'), ok=False)
        self.call(source('return "secret-marker"'), protocol=True, ok=False)
        self.call(source('return "secret-marker"'), name="on_load", ok=False)


if __name__ == "__main__":
    unittest.main()
