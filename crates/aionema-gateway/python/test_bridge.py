"""Contract checks with self-contained, synthetic source only."""

import io
import json
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import textwrap
import unittest

from aionema_msgpack import encode_frame, read_frame

BRIDGE = Path(__file__).with_name("bridge.py").resolve()
PLUGIN = "synthetic.demo"
RUNNER = "test-runner"
TOKEN = "test-token"
VERSION = "1.0.0"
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


def handler(body, point="send_service.before_send"):
    return source(body, f'@HookHandler("{point}", name="test")')


def envelope(number, method, plugin, payload, kind="request"):
    return dict(protocol_version="1.0.0", request_id=number, message_type=kind, method=method,
                plugin_id=plugin, payload=payload, error=None, timestamp_ms=0,
                timeout_ms=5000 if kind == "request" else 0)


def host_reply(result, number=4, **overrides):
    frame = envelope(number, "cap.call", PLUGIN, dict(success=True, result=result), "response")
    return encode_frame(frame | overrides)


def component_kind(kind):
    if kind in ("event", "message_observed", "delivery_recorded"):
        return "event_handler"
    return kind if kind in ("command", "tool") else "hook"


def host_frames_for(profile, request, replies, fault):
    args = request.copy()
    name = args.pop("name")
    component = component_kind(args["kind"])
    method = "plugin.emit_event" if component == "event_handler" else "plugin.invoke_" + component
    hello = dict(accepted=True, host_version=profile[0], reason="")
    frames = [
        envelope(1, "runner.hello", "", hello, "response"),
        envelope(2, "plugin.register_components", PLUGIN, dict(accepted=True), "response"),
        envelope(3, "runner.ready", "", dict(accepted=True), "response"),
        envelope(101, "plugin.health", "", {}),
        envelope(102, method, PLUGIN, dict(component_name=name, args=args)),
        envelope(103, "plugin.shutdown", "", dict(reason="completed", drain_timeout_ms=0)),
    ]
    if fault and isinstance(fault[1], dict):
        frames[fault[0]].update(fault[1])
    wire = list(map(encode_frame, frames))
    if fault and callable(fault[1]):
        wire[fault[0]] = fault[1](wire[fault[0]])
    return method, b"".join(wire[:-1]) + replies + wire[-1]


LINE = dict(role="user", text="Two swifts", at_ms=1234000)
GENERATION = dict(success=True, model="sky", model_name="sky", reasoning="", response="Two swifts")
HOOK = {"roles": [], "group_id": None}
HISTORY = {"roles": ["assistant", "user", "assistant", "user"], "group_id": None}
MESSAGE = {"id": "a" * 64, "message_id": "b" * 64, "platform": "local", "audience": "direct", "status": None}
DELIVERY = dict(MESSAGE, id="c" * 64, status="delivered")
OBSERVERS = '''
from maibot_sdk import EventHandler, HookHandler, MaiBotPlugin
from maibot_sdk.types import EventType as Event, HookMode

class Observers(MaiBotPlugin):
    @EventHandler("watch", event_type=Event.ON_MESSAGE, intercept_message=False)
    async def watch(self, message, event_type, event, **kwargs):
        assert event_type is Event.ON_MESSAGE
        assert set(kwargs) == {"text", "message_text", "raw_message", "plain_text"}
        assert message["raw_message"] == message["processed_plain_text"] == kwargs["plain_text"]
        assert set(message) == {"message_id", "platform", "audience", "raw_message", "processed_plain_text"}
        assert event["message_id"] == message["message_id"] and event["status"] is None
        assert not hasattr(self.ctx, "storage") and not hasattr(self.ctx, "send")
        self.ctx.logger.debug("observed %s", len(message["raw_message"]))

    @EventHandler("receipt", event_type=Event.AFTER_SEND)
    def receipt(self, message, **kwargs):
        assert kwargs["event_type"] is Event.AFTER_SEND
        assert set(kwargs) == {"event_type", "event", "status"}
        self.report(message)

    @HookHandler("send_service.after_send", mode=HookMode.OBSERVE)
    async def audit(self, **kwargs):
        assert set(kwargs) == {"message", "event", "status"}
        self.report(kwargs["message"])

    def report(self, message):
        assert set(message) == {"message_id", "platform", "audience", "status"}
        self.ctx.logger.info("status %s", message["status"])

def create_plugin():
    return Observers()
'''


class BridgeTests(unittest.TestCase):
    def call(self, code, *, probe=False, ok=True, modules=None, packages="", site=None,
             model_call=None, history_call=None, host_frames=None, image=None, profile=("1.4.11", "2.24.0"),
             fault=None, report=None, **values):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "plugin.py"
            path.write_text(textwrap.dedent(code), encoding="utf-8")
            files = {path}
            for name, body in (modules or {}).items():
                sibling = Path(tmp) / (name + ".py")
                sibling.write_text(textwrap.dedent(body), encoding="utf-8")
                files.add(sibling)
            args = [sys.executable, "-I", "-B", "-S", "-X", "utf8", str(BRIDGE)]
            request = dict(kind="command", name="test", text="", config={}, storage={})
            request.update(values)
            if probe:
                args.append("inspect")
            env = dict(os.environ, AIONEMA_PYTHON_DISTRIBUTIONS=packages,
                       AIONEMA_MAIBOT_HOST=profile[0], AIONEMA_MAIBOT_SDK=profile[1])
            env.pop("AIONEMA_PYTHON_SITE", None)
            if site is not None:
                env["AIONEMA_PYTHON_SITE"] = str(site)
            frames = b""
            calls = []
            if not probe:
                env.update(AIONEMA_RPC_PLUGIN=PLUGIN, AIONEMA_RPC_VERSION=VERSION,
                           AIONEMA_RPC_RUNNER=RUNNER, AIONEMA_RPC_TOKEN=TOKEN)
                if history_call:
                    calls.append(("message.get_recent", history_call, dict(messages=[LINE])))
                if model_call:
                    calls.append(("llm.generate", model_call, GENERATION))
                if host_frames is None:
                    host_frames = b"".join(host_reply(reply, i) for i, (_, _, reply) in enumerate(calls, 4))
                method, frames = host_frames_for(profile, request, host_frames, fault)
            result = subprocess.run(args, cwd=tmp, capture_output=True, timeout=6, env=env, input=frames)
            self.assertEqual(set(Path(tmp).iterdir()), files)
        if ok:
            self.assertEqual(result.returncode, 0, result.stderr)
        else:
            self.assertNotEqual(result.returncode, 0)
            self.assertNotIn(b"secret-marker", result.stdout)
            self.assertNotIn(b"secret-marker", result.stderr)
        if probe:
            self.assertEqual(result.stdout.count(b"\n"), int(ok))
            if not ok:
                self.assertEqual(result.stdout, b"")
                return
            return json.loads(result.stdout)

        stream = io.BytesIO(result.stdout)
        received = []
        while stream.tell() < len(result.stdout):
            received.append(read_frame(stream))
        startup = ["runner.hello", "plugin.register_components", "runner.ready", "plugin.health"]
        expected = startup + ["cap.call"] * len(calls)
        if ok:
            expected += [method, "plugin.shutdown"]
        elif fault:
            index = fault[0]
            expected = (startup + [method])[:index + int(index < 3)]
        elif not calls:
            expected = startup[:len(received)]
        self.assertEqual([f["method"] for f in received], expected)
        if not ok and len(received) < 4:
            return

        def check(index, number, plugin, payload, kind="request"):
            actual = received[index]
            self.assertGreater(actual["timestamp_ms"], 0)
            self.assertEqual(actual | {"timestamp_ms": 0}, envelope(number, expected[index], plugin, payload, kind))

        check(0, 1, "", dict(runner_id=RUNNER, sdk_version=profile[1], session_token=TOKEN))
        registration = received[1]["payload"]
        components = []
        metadata = report["components"] if report else [c["metadata"] for c in registration["components"]]
        for meta in metadata:
            entry = dict(name=meta["name"], component_type=component_kind(meta["kind"]), plugin_id=PLUGIN,
                         metadata=meta, chat_scope="all", allowed_session=[])
            if profile[0].startswith("1.4."):
                entry["platforms"] = []
            components.append(entry)
        capabilities = report["capabilities"] if report else registration["capabilities_required"]
        check(1, 2, PLUGIN, dict(plugin_id=PLUGIN, plugin_version=VERSION, components=components,
                                 capabilities_required=capabilities))
        check(2, 3, "", dict(loaded_plugins=[PLUGIN], failed_plugins=[]))
        uptime = received[3]["payload"]["uptime_ms"]
        self.assertIs(type(uptime), int)
        self.assertGreaterEqual(uptime, 0)
        check(3, 101, "", dict(healthy=True, loaded_plugins=[PLUGIN], uptime_ms=uptime), "response")
        for i, (capability, params, _) in enumerate(calls, 4):
            check(i, i, PLUGIN, dict(capability=capability, args=params))
        if not ok:
            return
        output = received[-2]["payload"]["result"]
        check(-2, 102, PLUGIN, dict(success=True, result=output), "response")
        check(-1, 103, "", dict(acknowledged=True), "response")
        fields = {"text", "storage", "logs"}
        if image is not None:
            fields.add("image")
            self.assertEqual(output["image"], image)
        if request["kind"] == "filter_history":
            fields.add("omit")
        elif request["kind"] in {"before_send", "after_reply"}:
            fields.add("blocked")
        self.assertEqual(set(output), fields)
        return output

    def test_declared_python_imports_are_local_to_the_worker(self):
        code = "from aionema_example_bearing import direction\n" + source("return direction(45)")
        self.call(code, probe=True, ok=False)
        self.call("import os\n" + source("return 1"), packages="os", probe=True, ok=False)
        self.call(code, packages="aionema-example-bearing", probe=True)
        self.call(code, packages="aionema-example-bearing", ok=False)
        with tempfile.TemporaryDirectory() as tmp:
            module = Path(tmp) / "aionema_example_bearing.py"
            module.write_text('import os\nassert not any(k.startswith("AIONEMA_RPC_") for k in os.environ)\n'
                              'def direction(angle): return "NE" if angle == 45 else "N"', encoding="utf-8")
            self.call(code, site=tmp, ok=False)
            result = self.call(code, packages="aionema-example-bearing", site=tmp)
            self.assertEqual(result["text"], "NE")

    def test_versioned_sdk_exports_and_hook_result(self):
        old = ("1.3.19", "2.20.0")
        modern = ("1.4.3", "2.22.1")
        code = "import maibot_sdk as m\nfrom maibot_sdk import __version__ as v\n" + source(
            "assert m.__version__ == v\nreturn v")
        for profile in (old, modern):
            self.assertEqual(self.call(code, profile=profile)["text"], profile[1])
        hook = "from maibot_sdk import HookResult\n" + handler('return HookResult(action="abort")')
        self.call(hook, profile=old, probe=True, ok=False)
        self.call(hook, profile=modern, probe=True)
        self.assertTrue(self.call(hook, profile=modern, kind="before_send",
                                  text="draft", hook=HOOK)["blocked"])

    def test_registration_matches_static_report_and_profile(self):
        for profile in (("1.3.19", "2.20.0"), ("1.4.11", "2.24.0")):
            report = self.call(EXAMPLE, probe=True, profile=profile)
            self.call(EXAMPLE, name="greet", text="Mira", profile=profile, report=report)
        code = handler("return None")
        self.call(code, kind="before_send", hook=HOOK, report=self.call(code, probe=True))
        self.call(OBSERVERS, name="watch", kind="message_observed", event=MESSAGE,
                  report=self.call(OBSERVERS, probe=True))

    def test_session_rejects_mismatches_before_loading_plugin(self):
        # Loading the module prematurely would exit successfully.
        code = "raise SystemExit(0)\n" + source('return "ok"')
        for fault in (
            (0, dict(payload=dict(accepted=True, host_version="1.3.19", reason=""))),
            (0, dict(payload=dict(accepted=1, host_version="1.4.11", reason=""))),
            (0, dict(error={"message": "refused"})), (0, dict(request_id=3)),
            (1, dict(plugin_id="another")), (1, dict(payload=dict(accepted=False))),
            (1, dict(method="runner.ready")), (2, dict(message_type="request")),
            (2, dict(payload=dict(accepted=True, extra=False))),
            (3, dict(method="plugin.shutdown")), (3, dict(plugin_id=PLUGIN)),
            (3, dict(payload=dict(unexpected=True))), (4, dict(request_id=101)),
            (4, dict(plugin_id="another")), (4, dict(method="plugin.invoke_tool")),
            (4, lambda frame: (256 * 1024 + 1).to_bytes(4, "big") + frame[4:]),
        ):
            with self.subTest(fault=fault):
                self.call(code, fault=fault, ok=False)

    def test_shutdown_must_complete_the_session(self):
        for bad in (dict(request_id=102), dict(plugin_id=PLUGIN), dict(method="plugin.health"),
                    dict(payload=dict(reason="completed", drain_timeout_ms=False))):
            self.call(source('return "ok"'), fault=(5, bad), ok=False)

    def test_analysis_is_static_and_bounded(self):
        # Even a pre-declaration exception cannot run in inspection mode.
        doc = self.call(EXAMPLE.replace("DEFAULT =", "raise RuntimeError('secret-marker')\nDEFAULT ="),
                        probe=True)
        self.assertEqual([x["name"] for x in doc["components"]], ["greet", "add", "observe"])
        self.assertEqual(doc["capabilities"], ["log", "message_observed", "reply"])
        self.assertEqual({x["key"]: x["default"] for x in doc["settings"]},
                         {"names_salutation": "Welcome", "names_loud": False, "points": 4})
        self.assertTrue(doc["limitations"])
        for bad in [
            "open('marker','w')\n" + source("pass"),
            "from ..helper import log\n" + source("pass"),
            "import subprocess\n" + source("pass"),
            "from logging import os\n" + source("return 'x'"),
            "import logging\n" + source("return getattr(logging, 'sys')"),
            source("return __builtins__"),
            source("return await self.ctx.llm.generate_with_tools('secret-marker')"),
            source("return await self.ctx.llm.generate('secret-marker', stream=True)"),
            handler("return await self.ctx.llm.generate('secret-marker')"),
            source("return await self.ctx.config.get_plugin('other')"),
            source("pass", '@HookHandler("x")'),
            source("pass"),
            source('return "x"').replace("handler(self, **kwargs)", "handler(self, user_id)"),
            source('return "x"').replace("create_plugin()", "create_plugin(required)"),
            source('return "x"', r'@Command("test", pattern=r"^/foo (?P<stream_id>.*)$")'),
            source("pass", '@Command("NotAscii!")'),
            source("pass", '@Command("x", platforms=["qq"])'),
            source('return "x"', '@Command("x", operator_only=True)'),
            source('return "x"', '@Command("x", permission="admin")'),
            source('return "x"', '@Command("x", chat_scope="private")'),
            source('return "x"', '@HookHandler("send_service.before_send", name="x", order=101)'),
            source('return "x"', '@HookHandler("send_service.before_send", name="x", mode="async")'),
            handler('await self.ctx.send.text("x", "local-command")'),
            EXAMPLE.replace('Field(default=4)', 'Field(default=make_default())'),
            " " * (128*1024+1),
        ]:
            with self.subTest(bad=bad[:40]):
                self.call(bad, probe=True, ok=False)

    def test_image_candidates_stay_in_the_invoking_stream(self):
        picture = "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAEElEQVR4nGPwWDAbiBggFAApFgYNBnY7IQAAAABJRU5ErkJggg=="
        for kind in ("image", "emoji"):
            call = f'await self.ctx.send.{kind}("{picture}", kwargs["stream_id"])'
            code = source(call)
            self.assertEqual(self.call(code, probe=True)["capabilities"], ["send." + kind])
            self.assertEqual(self.call(code, image={"kind": kind, "data": picture})["text"], "")
            self.call(code.replace('kwargs["stream_id"]', '"other"'), ok=False)
            self.call(code.replace(picture, "not a picture"), ok=False)
            self.call(source(call + "\n" + call), ok=False)
            self.call(handler(call), probe=True, ok=False)
        self.call(source("await self.ctx.send.image('x', 'local-command', url='no')"), probe=True, ok=False)
        larger = source('await self.ctx.send.image("AAAA"*20000, kwargs["stream_id"])')
        self.call(larger, image={"kind": "image", "data": "AAAA"*20000})

    def test_v2_history_views_are_local_to_a_single_authorized_command(self):
        code = source("""
stream = kwargs["chat_id"]
rows = await self.ctx.call_capability("message.get_recent", chat_id=stream, limit=8)
identifier = rows[0]["message_id"]
rows[0]["processed_plain_text"] = "changed"
result = await self.ctx.message.get_by_id(identifier, stream_id=stream)
matches = await self.ctx.message.get_by_time_in_chat(stream, "1230", "1240")
count = await self.ctx.message.count_new(stream, "1229")
assert matches == [result] and count == 1
return result["processed_plain_text"]""")
        permissions = self.call(code, probe=True)["capabilities"]
        self.assertEqual(permissions, ["message.count_new", "message.get_by_id",
                                       "message.get_by_time_in_chat", "message.get_recent", "reply"])
        options = dict(services=dict(recent=True, readable=False, generate=False),
                       history_call=dict(limit=8, hours=24, include_replies=True))
        self.assertEqual(self.call(code, **options)["text"], "Two swifts")
        for bad in [code.replace("stream_id=stream", 'stream_id="other"'),
                    code.replace("get_by_id(identifier", 'get_by_id("remote"'),
                    code.replace("count_new(stream", 'count_new("other"'),
                    code.replace("get_by_time_in_chat(stream", 'get_by_time_in_chat("other"')]:
            self.call(bad, **options, ok=False)
        self.call(code.replace("stream_id=stream", "include_binary_data=True"), probe=True, ok=False)
        self.call(code.replace('"message.get_recent"', '"message.get_by_id"'), probe=True, ok=False)
        self.call(code.replace('"message.get_recent"', 'kwargs["text"]'), probe=True, ok=False)
        self.call(code.replace('"message.get_recent"', '"database.query"'), probe=True, ok=False)
        self.call(code.replace('"message.get_recent"', '"api.call"'), probe=True, ok=False)

    def test_v2_component_signatures_keep_permissions_and_argument_validation(self):
        code = '''
from maibot_sdk import Command, Action, Tool, MaiBotPlugin, SendResult
class Demo(MaiBotPlugin):
    @Command("test", "Greet", r"^/hello (\\w+)$", ["/hello"])
    async def greet(self, stream_id, match):
        await self.ctx.call_capability("send.text", text=match.group(1), stream_id=stream_id)

    @Action("legacy", "Preview", action_parameters={"word":"A word"})
    def old_tool(self, word):
        return {"content":word.upper()}

    @Tool("calc", "Increment", "", "",
          {"type":"object", "properties":{"number":{"type":"integer"}}, "required":["number"]})
    def add(self, number):
        return str(number+1)

def create_plugin():
    return Demo()
'''
        report = self.call(code, probe=True)
        self.assertEqual([entry["kind"] for entry in report["components"]], ["command","tool","tool"])
        self.assertEqual(self.call(code, text="word")["text"], "word")
        self.assertEqual(self.call(code, kind="tool", name="legacy", text="word")["text"], "WORD")
        self.assertEqual(self.call(code, kind="tool", name="calc", text='{"number":3}')["text"], "4")
        self.call(code, kind="tool", name="calc", text='{"number":"3"}', ok=False)
        self.call(code, kind="tool", name="calc", text='{"stream_id":"foreign"}', ok=False)
        self.call(code.replace("stream_id=stream_id", 'stream_id="foreign"'), text="word", ok=False)
        self.call(code.replace('"Preview", action_parameters', '"Preview", operator_only=True, action_parameters'),
                  probe=True, ok=False)
        self.call(code.replace('"send.text"', '"api.call"'), probe=True, ok=False)
        self.call(code.replace('"Preview", action_parameters', '"Preview", permission="owner", action_parameters'),
                  probe=True, ok=False)

    def test_command_history_can_only_read_the_current_stream(self):
        code = source("""
rows = await self.ctx.message.get_recent(chat_id, limit=8, filter_mai=True)
assert rows[0]["timestamp"] == "1234.0" and "account_id" not in rows[0]
return await self.ctx.message.build_readable(rows, timestamp_mode=None)""").replace(
            "handler(self, **kwargs)", "handler(self, chat_id)")
        self.assertEqual(self.call(code, probe=True)["capabilities"],
                         ["message.build_readable", "message.get_recent", "reply"])
        ops = dict(recent=True, readable=True, generate=False)
        params = dict(limit=8, hours=24, include_replies=False)
        self.assertEqual(self.call(code, services=ops, history_call=params)["text"], "user: Two swifts")
        self.call(code.replace("get_recent(chat_id", 'get_recent("other"'), services=ops, ok=False)
        self.call(code, services=dict(ops, recent=False), ok=False)
        self.call(code.replace("get_recent", "get_by_time"), probe=True, ok=False)
        self.call(handler("return await self.ctx.message.get_recent('chat')"), probe=True, ok=False)

    def test_command_can_read_and_generate_once_with_default_arguments(self):
        code = source("""
rows = await self.ctx.message.get_recent(kwargs["chat_id"])
prompt = [{"role": "system", "content": "Summarize"},
          {"role": rows[0]["role"], "content": rows[0]["processed_plain_text"]}]
out = await self.ctx.llm.generate(prompt)
return out["response"]""")
        history = dict(limit=10, hours=24, include_replies=True)
        prompt = [dict(role="system", content="Summarize"), dict(role="user", content="Two swifts")]
        model = dict(prompt=prompt, model="", temperature=None, max_tokens=None)
        ops = dict(generate=True, recent=True, readable=False)
        result = self.call(code, services=ops, history_call=history, model_call=model)
        self.assertEqual(result["text"], "Two swifts")
        self.call(code.replace('return out["response"]', 'await self.ctx.message.get_recent(kwargs["chat_id"])'),
                  services=ops, history_call=history, model_call=model, ok=False)

    def test_command_history_enforces_limits_and_filtering(self):
        ops = dict(generate=False, recent=True, readable=False)
        code = source('rows = await self.ctx.message.get_recent(kwargs["chat_id"], 100, hours=1.5, filter_mai=True)\n'
                      'return str(len(rows))')
        params = dict(limit=100, hours=1.5, include_replies=False)
        result = self.call(code, services=ops, history_call=params, host_frames=host_reply(dict(messages=[LINE]*32)))
        self.assertEqual(result["text"], "32")
        for rows in ([LINE]*33, [dict(LINE, role="assistant")], [dict(LINE, sender="secret-marker")],
                     [dict(LINE, text="云"*3000)]*2, [dict(LINE, at_ms=True)]):
            self.call(code, services=ops, history_call=params, host_frames=host_reply(dict(messages=rows)), ok=False)
        for bad in ("0", "True", "101", "1, hours=25", "1, hours=-1", "1, filter_mai=1"):
            self.call(code.replace("100, hours=1.5, filter_mai=True", bad), services=ops, ok=False)

    def test_command_model_operations_are_independent_and_limited(self):
        code = source("""
models = await self.ctx.llm.get_available_models()
out = await self.ctx.llm.generate("birds", model=models[0], temperature=0, max_tokens=16)
assert out["success"] and out["reasoning"] == "" and out["model_name"] == models[0]
return out["response"]""")
        self.assertEqual(self.call(code, probe=True)["capabilities"],
                         ["llm.generate", "llm.get_available_models", "reply"])
        ops = dict(generate=True, models=["sky"])
        params = dict(prompt="birds", model="sky", temperature=0, max_tokens=16)
        self.assertEqual(self.call(code, services=ops, model_call=params)["text"], "Two swifts")
        self.call(code, services=dict(ops, generate=False), ok=False)
        self.call(code, services=dict(generate=True), ok=False)
        self.call(code.replace('return out["response"]', 'return await self.ctx.llm.generate("again")'),
                  services=ops, model_call=params, ok=False)
        self.call(code, services=dict(ops, models=["sky", "other"]), ok=False)
        only = source("return ','.join(await self.ctx.llm.get_available_models())")
        self.call(only, services=dict(generate=True, models=["sky"]), ok=False)
        self.assertEqual(self.call(only, services=dict(generate=False, models=["sky"]))["text"], "sky")

    def test_command_rejects_bad_grants_and_model_arguments_before_sending(self):
        only = source("return ','.join(await self.ctx.llm.get_available_models())")
        for bad in (dict(generate=0), dict(recent=0), dict(readable=0), dict(unknown=True), dict(models=[" "])):
            self.call(only, services=dict(generate=False, models=["sky"]) | bad, ok=False)
        for bad in ("' '", "'birds', temperature=True", "'birds', temperature=2.1",
                    "'birds', max_tokens=0", "'birds', max_tokens=2**32",
                    '[{"role": "assistant", "content": "x"}]',
                    '[{"role": "user", "content": "云"*3000}]*2',
                    '[{"role": "user", "content": "x"}]*33'):
            self.call(source(f'await self.ctx.llm.generate({bad})\nreturn "ok"'),
                      services=dict(generate=True), ok=False)

    def test_command_rejects_invalid_host_frames_and_model_results(self):
        code = source('try:\n    await self.ctx.llm.generate("birds", "sky")\nexcept Exception:\n    pass\nreturn "ok"')
        params = dict(prompt="birds", model="sky", temperature=None, max_tokens=None)
        for bad in (host_reply(GENERATION).replace(b"1.0.0", b"2.0.0"), host_reply(GENERATION, request_id=5),
                    host_reply(GENERATION, method="runner.ready"), host_reply(GENERATION, plugin_id="other"),
                    host_reply(GENERATION, error=dict(message="refused")),
                    host_reply(GENERATION, payload=dict(success=True, result=GENERATION, extra=True)),
                    host_reply(GENERATION)[:4], host_reply(dict(GENERATION, response="x"*65536)),
                    host_reply(dict(GENERATION, reasoning="secret-marker")),
                    host_reply(dict(GENERATION, model="other", model_name="other")),
                    host_reply(dict(GENERATION, response="x"*16385))):
            self.call(code, services=dict(generate=True), model_call=params, host_frames=bad, ok=False)

    def test_sibling_discovery_and_static_analysis(self):
        plugin = "from . import core\n" + source('return core.run()')
        core = "from .words import GREETING\ndef run(): return GREETING"
        self.assertEqual(self.call(plugin, probe=True), {"missing": ["core"]})
        self.assertEqual(self.call(plugin, modules={"core": core}, probe=True), {"missing": ["words"]})
        self.call(plugin, modules={"core": core}, ok=False)
        modules = {"core": core, "words": 'GREETING = "hello"'}
        self.assertEqual(self.call(plugin, modules=modules)["text"], "hello")
        # A helper exception must never be reached while inspecting a package.
        modules["words"] += '\nraise RuntimeError("secret-marker")'
        self.assertEqual(self.call(plugin, modules=modules, probe=True)["capabilities"], ["reply"])
        for bad in ["from .sub.package import key", "from . import bridge", "from . import plugin",
                    "from . import aionema_msgpack", "from . import aionema_rpc",
                    "from .__hidden import value", "from . import aux", "from . import LPT1",
                    "from . import café", "from .words import *", "from . import a,b,c,d,e,f,g,h,i",
                    "import importlib", "import sys", "__import__('core')"]:
            self.call(bad + "\n" + plugin, probe=True, ok=False)
        for bad in ["import os", "import importlib.util", "from . import core", "from .core import run",
                    "open('test', 'w')", "from pathlib import Path\nPath('x').read_text()"]:
            self.call(plugin, modules={"core": core, "words": bad + '\nGREETING = "hello"'},
                      probe=True, ok=False)
        self.call("from . import a,b,c,d\n" + source('return "x"'),
                  modules={k: "#" * (128 * 1024) for k in "abcd"}, probe=True, ok=False)

    def test_history_omission_is_assistant_only(self):
        plugin = """
from maibot_sdk import MaiBotPlugin, HookHandler
from maibot_sdk.types import HookOrder, HookMode, ErrorPolicy
from .filter_core import retain
class Filter(MaiBotPlugin):
    @HookHandler("maisaka.planner.before_request", name="test", order=HookOrder.NORMAL,
                 mode=HookMode.BLOCKING, error_policy=ErrorPolicy.SKIP)
    async def filter(self, **kw):
        assert list(kw) == ["items"]
        return {"action": "continue", "modified_kwargs": {"items": retain(kw["items"])}}
def create_plugin():
    return Filter()
"""
        modules = {"filter_core": """
def retain(items):
    assert all(set(i) == {"index", "role", "item_type"} for i in items)
    return [i for i in items if i["item_type"] != "AssistantMessageItem"]
"""}
        info = self.call(plugin, modules=modules, probe=True)
        self.assertEqual(info["capabilities"], ["filter_history"])
        self.assertEqual(info["components"][0]["order"], 0)
        params = dict(kind="filter_history", hook=HISTORY)
        result = self.call(plugin, modules=modules, **params)
        self.assertEqual((result["text"], result["omit"]), ("", [0, 2]))
        for invalid in ["items[2:]", "items[::-1]", "items + items[:1]",
                        "[dict(items[0], index=False), *items[1:]]",
                        "[dict(items[0], role='user'), *items[1:]]",
                        "[dict(items[0], text='extra'), *items[1:]]",
                        "items[1].update(role='assistant') or items"]:
            self.call(plugin, modules={"filter_core": "def retain(items): return " + invalid},
                      ok=False, **params)
        self.call(plugin, modules=modules, text="hidden", ok=False, **params)
        for roles in [["system"], ["assistant"] * 65, "user"]:
            self.call(plugin, modules=modules, kind="filter_history",
                      hook=dict(HOOK, roles=roles), ok=False)

    def test_message_scoping_and_config_defaults(self):
        plugin = """
from maibot_sdk import HookHandler, MaiBotPlugin
from maibot_sdk.types import HookOrder
from .config import Config
class Cleaner(MaiBotPlugin):
    config_model = Config
    @HookHandler("send_service.before_send", name="test", order=HookOrder.LATE)
    def process(self, message):
        assert self.get_plugin_config_data()["rate"] == self.config.rate
        assert type(self.config.rate) is float
        group = message["message_info"].get("group_info", {}).get("group_id")
        if self.config.groups and group not in self.config.groups:
            return None
        raw = message["raw_message"][0]
        assert raw["data"] == message["processed_plain_text"]
        if self.config.rate == 1:
            raw["data"] = raw["data"].replace(self.config.words[0], "")
        return {"action": "continue", "modified_kwargs": {"message": message}}
def create_plugin():
    return Cleaner()
"""
        modules = {"config": """
from maibot_sdk import Field, PluginConfigBase
DEFAULTS = ("xyz",)
class Config(PluginConfigBase):
    rate: float = Field(0.5, ge=0.0, le=1.0)
    groups: list[str] = Field(default_factory=list)
    words: list[str] = Field(default_factory=lambda: list(DEFAULTS))
    examples: list[str] = Field(default_factory=lambda: ["one", "two"])
"""}
        info = self.call(plugin, modules=modules, probe=True)
        self.assertEqual(info["capabilities"], ["before_send"])
        self.assertEqual(info["components"][0]["order"], 50)
        self.assertEqual([(s["kind"], s["default"]) for s in info["settings"]],
                         [("number", 0.5), ("strings", []), ("strings", ["xyz"]),
                          ("strings", ["one", "two"])])
        params = dict(kind="before_send", text="xyzhello", modules=modules)
        config = {"rate": 1, "groups": ["A"]}
        changed = self.call(plugin, hook=dict(HOOK, group_id="A"), config=config, **params)
        self.assertEqual((changed["text"], changed["blocked"]), ("hello", False))
        self.assertEqual(self.call(plugin, hook=HOOK, config=config, **params)["text"], "xyzhello")
        for bad in [{"groups": ["a"] * 65}, {"words": ["字" * 86]}, {"words": [4]},
                    {"rate": True}, {"rate": 1.01}]:
            self.call(plugin, hook=HOOK, config=bad, ok=False, **params)
        # A conforming sender cannot encode non-finite floats. Corrupt the wire instead.
        for bad in (float("inf"), float("nan")):
            def nonfinite(frame):
                return frame.replace(struct.pack(">Bd", 0xcb, 0.5), struct.pack(">Bd", 0xcb, bad))
            self.call(plugin, hook=HOOK, config={"rate": 0.5}, fault=(4, nonfinite), ok=False, **params)
        for bad in ["lambda: [3]", "lambda: read()", "lambda: list(read())", "lambda: 1e500"]:
            altered = modules["config"].replace("lambda: list(DEFAULTS)", bad)
            self.call(plugin, modules={"config": altered}, probe=True, ok=False)

    def test_prompt_and_command_keep_separate_authority(self):
        plugin = """
from maibot_sdk import Command, HookHandler, MaiBotPlugin
class Reminder(MaiBotPlugin):
    @HookHandler("maisaka.replyer.before_request", name="remind")
    async def prompt(self, **kw):
        assert kw["extra_prompt"] == ""
        if kw["text"] == "today":
            kw["extra_prompt"] = "Join the celebration"
        return {"action": "continue", "modified_kwargs": kw}
    @Command("test", pattern="^/test$")
    async def status(self, **kw):
        await self.ctx.send.text("On", kw["stream_id"])
        return True, "done", 2
def create_plugin():
    return Reminder()
"""
        self.assertEqual(self.call(plugin, probe=True)["capabilities"], ["before_plan", "reply"])
        self.assertEqual(self.call(plugin)["text"], "On")
        params = dict(name="remind", kind="before_plan", hook=HOOK)
        self.assertEqual(self.call(plugin, text="today", **params)["text"], "Join the celebration")
        self.assertEqual(self.call(plugin, text="later", **params)["text"], "")
        self.call(plugin, hook=HOOK, ok=False)
        for bad in ["return {'action':'block'}", "kw['text'] = 'rewrite'",
                    "await self.ctx.send.text('no', 'local-command')"]:
            self.call(plugin.replace('kw["extra_prompt"] = "Join the celebration"', bad),
                      text="today", ok=False, **params)

    def test_post_hooks_only_change_text_or_block(self):
        point = "maisaka.reply.before_post_process"
        result = self.call(handler('kwargs["response"] += "!"\n'
                                   'return {"action": "continue", "modified_kwargs": kwargs}', point),
                           kind="after_reply", hook=HOOK, text="hello")
        self.assertEqual((result["text"], result["blocked"]), ("hello!", False))
        keep = self.call(handler('self.ctx.logger.debug("好" * 300)\nreturn None'),
                         kind="before_send", hook=HOOK, text="")
        self.assertEqual((keep["text"], keep["blocked"]), ("", False))
        self.assertEqual(keep["logs"], ["好" * 170])
        for hook_point, kind in [(point, "after_reply"), ("send_service.before_send", "before_send")]:
            blocked = self.call(handler('return {"action": "block"}', hook_point),
                                kind=kind, hook=HOOK, text="hello")
            self.assertEqual((blocked["text"], blocked["blocked"]), ("", True))
        params = dict(kind="before_send", hook=dict(HOOK, group_id="A"), text="hello")
        for bad in ["kwargs['message']['message_info']['group_info']['group_id'] = 'B'",
                    "kwargs['message']['processed_plain_text'] = 'hidden'",
                    "kwargs['message']['raw_message'][0]['type'] = 'image'",
                    "kwargs['message']['raw_message'][0]['data'] = 'x' * 16385",
                    "kwargs['message']['raw_message'].append({})",
                    "kwargs['stream_id'] = 'other'"]:
            self.call(handler(bad + '\nreturn {"action": "continue", "modified_kwargs": kwargs}'),
                      ok=False, **params)
        self.call(handler("return None"), kind="before_send", ok=False)
        self.call(handler("return None"), storage={"key": "x"}, ok=False, **params)
        self.call(handler("return None"), kind="before_send", hook=HISTORY, ok=False)
        self.call(handler("return None", point), kind="after_reply", hook=params["hook"], ok=False)

    def test_blocking_hooks_default_names_abort_and_short_deadlines(self):
        params = dict(kind="before_send", hook=HOOK, name="handler", text="draft")
        for name in ("", ', name=""'):
            deco = '@HookHandler("send_service.before_send", timeout_ms=1000' + name + ')'
            code = source('return {"action": "abort", "custom_result": {"reason": "secret-marker"}}', deco)
            self.assertEqual(self.call(code, probe=True)["components"][0]["name"], "handler")
            result = self.call(code, **params)
            self.assertEqual((result["text"], result["blocked"], result["logs"]), ("", True, []))
        bad = handler('return {"action": "abort", "modified_kwargs": kwargs}')
        self.call(bad, kind="before_send", hook=HOOK, ok=False)
        self.call(source("return None", '@HookHandler("send_service.before_send", timeout_ms=-1)'),
                  probe=True, ok=False)
        slow = source('import asyncio\nawait asyncio.sleep(0.1)\nreturn None',
                      '@HookHandler("send_service.before_send", timeout_ms=5)')
        self.call(slow, ok=False, **params)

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
        untyped = EXAMPLE.replace(", event_type=EventType.ON_MESSAGE", "")
        self.assertEqual(self.call(untyped, probe=True)["capabilities"], ["log", "reply"])
        self.call(untyped, kind="message_observed", event=MESSAGE, name="observe", ok=False)
        event = self.call(untyped, kind="event", name="observe", text="night")
        self.assertEqual(event["text"], "")
        self.assertIn("length 5", event["logs"])

    def test_explicit_read_only_subscriptions(self):
        info = self.call(OBSERVERS, probe=True)
        self.assertEqual(info["capabilities"], ["delivery_recorded", "log", "message_observed"])
        self.assertEqual([(c["name"], c["kind"], c.get("delivered_only")) for c in info["components"]],
                         [("watch", "message_observed", None), ("receipt", "delivery_recorded", True),
                          ("audit", "delivery_recorded", True)])
        self.assertFalse(any("order" in c for c in info["components"]))
        result = self.call(OBSERVERS, kind="message_observed", name="watch", text="星" * 5461, event=MESSAGE)
        self.assertEqual((result["text"], result["storage"], result["logs"]), ("", {}, ["observed 5461"]))
        for name in ("receipt", "audit"):
            result = self.call(OBSERVERS, kind="delivery_recorded", name=name, event=DELIVERY)
            self.assertEqual((result["text"], result["storage"], result["logs"]), ("", {}, ["status delivered"]))
            for status in ("uncertain", "rejected", "suppressed", None):
                self.call(OBSERVERS, kind="delivery_recorded", name=name, event=dict(DELIVERY, status=status),
                          ok=False)
        self.call(OBSERVERS, kind="delivery_recorded", name="receipt", event=DELIVERY, text="hidden", ok=False)
        self.call(EXAMPLE, kind="event", name="observe", ok=False)

    def test_subscription_scope_and_payload_validation(self):
        params = dict(kind="message_observed", name="watch", event=MESSAGE)
        for change in ({"event": None}, {"event": DELIVERY}, {"storage": {"k": "v"}}, {"hook": HOOK},
                       {"text": "星" * 5462}, {"event": dict(MESSAGE, stream_id="secret-marker")},
                       {"event": dict(MESSAGE, platform="星" * 43)}, {"event": dict(MESSAGE, audience="other")},
                       {"event": dict(MESSAGE, id="A" * 64)}, {"event": dict(MESSAGE, message_id="short")}):
            self.call(OBSERVERS, ok=False, **(params | change))
        for before, after in (("message, event_type", "message, stream_id, event_type"),
                              ("intercept_message=False", "user_id='123'"),
                              ("intercept_message=False", "weight=50"),
                              ('len(message["raw_message"])', "message.get('user_info')"),
                              ('len(message["raw_message"])', "kwargs['stream_id']"),
                              ('message["status"]', "message['recipient_id']"),
                              ('message["status"]', "message.get('raw_message')"),
                              ('message["status"]', "message.get('api_key')"),
                              ("self.report(message)", "return {'action':'abort'}"),
                              ("self.report(message)", "self.ctx.storage['k'] = 'v'"),
                              ("self.report(message)", "self.ctx.send.text('no', 'local-command')")):
            with self.subTest(after=after):
                self.call(OBSERVERS.replace(before, after), probe=True, ok=False)
        lifecycle = OBSERVERS.replace("    def report", "    def on_load(self): self.ctx.storage.clear()\n"
                                                       "    def report")
        self.call(lifecycle, probe=True, ok=False)
        helper = "from .helper import read\n" + OBSERVERS.replace("self.report(message)", "read(message)")
        self.call(helper, modules={"helper": "def read(m): return m['stream_id']"}, probe=True, ok=False)
        for before, after, name in (("intercept_message=False", "intercept_message=True", "watch"),
                                    ("Event.ON_MESSAGE,", "'on_message',", "watch"),
                                    ("Event.AFTER_SEND)", "Event.POST_SEND)", "receipt"),
                                    ("HookMode.OBSERVE", "HookMode.BLOCKING", "audit"),
                                    ("HookMode.OBSERVE", "'observe'", "audit")):
            info = self.call(OBSERVERS.replace(before, after), probe=True)
            self.assertNotIn(name, [c["name"] for c in info["components"]])
        for field in ("message", "event"):
            code = OBSERVERS.replace("assert event_type is Event.ON_MESSAGE", f"{field}['platform'] = 'other'")
            self.call(code, ok=False, **params)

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
