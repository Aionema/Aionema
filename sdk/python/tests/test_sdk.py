"""Synthetic, dependency-free SDK checks. Run from sdk/python with unittest discover -s tests."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from zipfile import ZipFile

from aionema_plugin import HookResult, Image, Plugin, PluginError, Storage, __release__, __version__
from build_sdk import build_wheel

ROOT = Path(__file__).resolve().parents[1]
SAMPLE = ROOT / "examples" / "starlight"
HOOKS = ROOT / "examples" / "hooks"
OBSERVER = ROOT / "examples" / "observer"
UNITS = ROOT / "examples" / "units"
FILTERS = ROOT / "examples" / "filters"
COMPASS = ROOT / "examples" / "compass"
SPARKLINE = ROOT / "examples" / "sparkline"
CATCHUP = ROOT / "examples" / "catchup"
FIELDNOTE = ROOT / "examples" / "fieldnote"


def hook_request(kind):
    hook = {"group_id": None}
    if kind == "filter_history":
        hook["roles"] = ["assistant", "user", "assistant"]
    return {"protocol": 1, "request_id": "test", "action": "invoke", "kind": kind,
            "name": "sample", "text": "" if kind == "filter_history" else "original",
            "config": {}, "storage": {}, "hook": hook}


class PluginTests(unittest.TestCase):
    def test_preview_cli_examples_and_wheel_identify_the_same_alpha(self):
        self.assertRegex(__release__, r"^0\.\d+\.\d+-alpha\.\d+$")
        self.assertEqual(self.cli("--version").decode().strip(), __release__)
        self.assertEqual(__version__, __release__.replace("-alpha.", "a"))
        for sample in (SAMPLE, HOOKS, OBSERVER, UNITS, FILTERS, COMPASS, CATCHUP, SPARKLINE, FIELDNOTE):
            self.assertEqual(json.loads((sample / "manifest.json").read_bytes())["version"], __release__)
        with tempfile.TemporaryDirectory() as temp:
            wheel = build_wheel(temp)
            self.assertEqual(wheel, f"aionema_plugin-{__version__}-py3-none-any.whl")
            with ZipFile(Path(temp) / wheel) as archive:
                metadata = archive.read(f"aionema_plugin-{__version__}.dist-info/METADATA").decode()
            self.assertIn(f"\nVersion: {__version__}\n", metadata)

    def cli(self, *args, success=True):
        result = subprocess.run(
            [sys.executable, "-B", "-S", "-m", "aionema_plugin", *args],
            cwd=ROOT, capture_output=True, timeout=15, check=False,
        )
        self.assertEqual(result.returncode == 0, success, result.stderr)
        if not success:
            self.assertEqual(result.stdout, b"")
        return result.stdout

    def test_command_model_service_uses_one_bounded_request(self):
        plugin = Plugin()
        calls = []

        def simulate(method, params):
            calls.append((method, params))
            return dict(success=True, model="sky", model_name="sky", reasoning="", response="Two swifts")

        @plugin.command("note")
        def handle(ctx):
            self.assertEqual(ctx.llm.get_available_models(), ["sky"])
            for bad in ("", "a" * 16385, [], [{"role": "assistant", "content": "x"}],
                        [{"role": "user", "content": "x", "image": "x"}]):
                with self.assertRaises(PluginError):
                    ctx.llm.generate(bad)
            for invalid in [dict(temperature=True), dict(temperature=3), dict(max_tokens=0), dict(model="other")]:
                with self.assertRaises(PluginError):
                    ctx.llm.generate(ctx.text, **invalid)
            text = ctx.llm.generate(ctx.text)["response"]
            with self.assertRaises(PluginError):
                ctx.llm.generate("again")
            return text

        request = dict(protocol=1, request_id="trial", action="invoke", kind="command", name="note",
                       text="birds", config={}, storage={}, services=dict(models=["sky"], generate=True))
        self.assertEqual(plugin.invoke(request, host_call=simulate)["text"], "Two swifts")
        self.assertEqual(calls, [("llm.generate", dict(prompt="birds", model="", temperature=None, max_tokens=None))])
        for bad in [dict(models=["sky"], generate=False), dict(generate=True)]:
            with self.assertRaises(PluginError):
                plugin.invoke(dict(request, services=bad), host_call=simulate)
        self.assertEqual(len(calls), 1)

    def test_image_proposals_are_bounded_and_can_be_previewed_offline(self):
        for image in (Image(b"not an image"), Image(b"GIF89a", kind="video"),
                      Image(b"GIF89a" + bytes(2097152)), Image(b"GIF89a", caption="x" * 4097)):
            with self.assertRaises(PluginError):
                image.frame()
        plugin = Plugin()
        plugin.tool("test")(lambda ctx: Image(b"GIF89a"))
        with self.assertRaises(PluginError):
            plugin.invoke(dict(protocol=1, request_id="x", action="invoke", kind="tool", name="test",
                               text="", config={}, storage={}))
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "spark.aionema-plugin"
            output = Path(temp) / "chart.png"
            self.cli("pack", SPARKLINE, "-o", path)
            args = ("run", path, "--text", "4 7 6 12 10 16", "--image-out", output)
            preview = json.loads(self.cli(*args))
            self.assertEqual(preview["text"], "4 → 16")
            self.assertEqual(preview["image"]["bytes"], output.stat().st_size)
            self.assertTrue(output.read_bytes().startswith(b"\x89PNG\r\n\x1a\n"))
            self.cli(*args, success=False)
            package = json.loads(path.read_bytes())
            package["manifest"]["capabilities"] = ["send.emoji", "reply"]
            path.write_text(json.dumps(package), encoding="utf-8")
            self.cli("run", path, "--text", "1 2", success=False)

    def test_command_history_is_a_single_read_and_keeps_roles(self):
        plugin = Plugin()
        history = [dict(role="user", text="Meet by the bridge", at_ms=8)]
        calls = []

        @plugin.command("brief")
        def handle(ctx):
            self.assertFalse(hasattr(ctx, "llm"))
            for bad in [dict(limit=0), dict(limit=101), dict(hours=36), dict(include_replies=1)]:
                with self.assertRaises(PluginError):
                    ctx.message.get_recent(**bad)
            rows = ctx.message.get_recent(1, hours=2, include_replies=False)
            with self.assertRaises(PluginError):
                ctx.message.get_recent()
            self.assertEqual(rows[0].at_ms, 8)
            self.assertFalse(hasattr(rows[0], "speaker"))
            return ctx.message.build_readable(rows)

        def fetch(method, params):
            calls.append((method, params))
            return {"messages": history}

        args = dict(protocol=1, request_id="trial", action="invoke", kind="command", name="brief",
                    text="", config={}, storage={}, services=dict(recent=True, readable=True))
        self.assertEqual(plugin.invoke(args, host_call=fetch)["text"], "user: Meet by the bridge")
        self.assertEqual(calls, [("message.get_recent", dict(limit=1, hours=2, include_replies=False))])
        for bad in [dict(history[0], speaker="unknown"), dict(history[0], role="assistant")]:
            with self.assertRaises(PluginError):
                plugin.invoke(args, host_call=lambda *_: {"messages": [bad]})

    def test_catchup_uses_only_the_supplied_chat_and_mock_answer(self):
        sample = '[{"role":"user","text":"Seven at the bridge?"}]'
        self.assertEqual(json.loads(self.cli("run", CATCHUP))["text"], "")
        out = self.cli("run", CATCHUP, "--history", sample, "--model-response", "Seven is a suggestion.")
        self.assertEqual(json.loads(out)["text"], "Seven is a suggestion.")
        self.cli("run", CATCHUP, "--history", sample.replace("user", "system"), success=False)
        self.cli("run", SAMPLE, "--history", sample, success=False)

    def test_fieldnote_simulates_without_a_provider(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "fieldnote.aionema-plugin"
            self.cli("pack", FIELDNOTE, "-o", path)
            out = self.cli("run", path, "--text", "birds", "--model-response", "Two swifts")
            self.assertEqual(json.loads(out)["text"], "Two swifts")
            self.cli("run", SAMPLE, "--model-response", "unused", success=False)

    def test_candidate_filters_can_only_omit_existing_positions(self):
        item = {"kind": "jargon", "basis": "inference", "label": "Sandbox", "detail": "Temporary"}
        request = {**hook_request("filter_recall"), "text": "", "hook": {"candidates": [item]}}
        plugin = Plugin()

        @plugin.hook("filter_recall", "sample")
        def select(ctx):
            self.assertEqual(ctx.candidates[0].label, "Sandbox")
            self.assertEqual((ctx.roles, ctx.text, ctx.group_id), ((), "", None))
            self.assertFalse(hasattr(ctx.candidates[0], "speaker"))
            with self.assertRaises(AttributeError):
                ctx.candidates[0].label = "replacement"
            with self.assertRaises(PluginError):
                ctx.storage["label"] = "saved"
            with self.assertRaises(PluginError):
                ctx.log("private")
            return result

        result = HookResult(omit=(0,))
        self.assertEqual(plugin.invoke(request)["omit"], [0])
        for option in ({"text": "raw"}, {"storage": {"x": "1"}},
                       {"hook": {"roles": [], "candidates": [item]}},
                       {"hook": {"candidates": [item] * 10}},
                       {"hook": {"candidates": [{**item, "id": "private"}]}}):
            with self.assertRaises(PluginError):
                plugin.invoke({**request, **option})
        for result in (HookResult.block(), "replacement", *(HookResult(omit=indices)
                       for indices in [(True,), (-1,), (1,), (0, 0), (0.0,)])):
            with self.assertRaises(PluginError):
                plugin.invoke(request)

    def test_candidate_cli_keeps_recall_and_learning_separate(self):
        visible = {"kind": "jargon", "basis": "inference", "label": "Orion", "detail": "tentative"}
        hidden = {**visible, "label": "Sandbox", "detail": "temporary"}
        rows = json.dumps([visible, hidden])
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "filters.aionema-plugin"
            self.cli("pack", FILTERS, "-o", path)
            for stage, omitted in (("filter_recall", 1), ("filter_learning", 0)):
                reply = json.loads(self.cli("run", path, "--kind", stage, "--candidates", rows))
                self.assertEqual(reply["omit"], [omitted])
                self.assertEqual((reply["storage"], reply["logs"], reply["text"]), ({}, [], ""))
            for group in ([visible] * 5, [{**hidden, "kind": "sticker"}],
                          [{**hidden, "basis": "observation"}], [{**hidden, "detail": "x"*513}]):
                self.cli("run", path, "--kind", "filter_learning", "--candidates", json.dumps(group),
                         success=False)
            self.cli("run", path, "--kind", "filter_recall", "--text", rows, success=False)
            m = json.loads(path.read_bytes())
            m["manifest"]["capabilities"].remove("filter_recall")
            path.write_text(json.dumps(m), encoding="utf-8")
            self.cli("check", path, success=False)

    def test_dependencies_are_declarative_and_the_simulator_is_offline(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "compass.aionema-plugin"
            self.cli("pack", COMPASS, "-o", path)
            package = json.loads(path.read_bytes())
            spec = package["manifest"]["dependencies"][0]
            self.cli("run", path, "--name", "compass", "--text", "45", success=False)
            for bad in ([spec, dict(spec, name="Aionema_Example.Bearing")],
                        [dict(spec, type="plugin")], [dict(spec, name="--user")],
                        [dict(spec, name="pip")], [dict(spec, local_only=0)],
                        [dict(spec, version_spec=">=1 -r foo")], [dict(spec, version_spec="file:///tmp")],
                        [dict(spec, extra=True)], [spec]*17):
                package["manifest"]["dependencies"] = bad
                path.write_text(json.dumps(package), encoding="utf-8")
                self.cli("check", path, success=False)
            if subprocess.run([sys.executable, "-I", "-B", "-c", "import pip"],
                              capture_output=True).returncode == 0:
                wheelhouse = Path(temp) / "wheels"
                subprocess.run([sys.executable, "-I", "-B", COMPASS / "build_wheels.py", wheelhouse],
                               check=True)
                for version, reply in (("1.0", "NE"), ("2.0", "Northeast")):
                    package["manifest"]["dependencies"] = [dict(spec, version_spec="==" + version)]
                    path.write_text(json.dumps(package), encoding="utf-8")
                    out = self.cli("run", path, "--text", "45", "--wheelhouse", wheelhouse)
                    self.assertEqual(json.loads(out)["text"], reply)

    def test_scaffold_and_static_packaging_never_import_plugin(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            source = root / "hello"
            self.cli("new", source, "--id", "demo.hello")
            code = source / "plugin.py"
            marker = root / "unexpected-execution"
            guarded = f"from pathlib import Path\nPath({str(marker)!r}).touch()\n" + code.read_text("utf-8")
            code.write_text(guarded, encoding="utf-8")
            target = root / "hello.aionema-plugin"
            self.cli("check", source)
            self.cli("pack", source, "-o", target)
            self.cli("check", target)
            self.assertFalse(marker.exists())
            package = json.loads(target.read_bytes())
            self.assertEqual(package["manifest"]["id"], "demo.hello")
            self.assertEqual(package["manifest"]["version"], "0.1.0-alpha.1")
            self.assertEqual(package["code"], guarded)
            code.write_text(guarded.replace('@plugin.command("hello")', '@plugin.command("x")'),
                            encoding="utf-8")
            self.cli("check", source, success=False)
            self.assertFalse(marker.exists())

    def test_isolated_process_has_one_response_even_with_prints(self):
        with tempfile.TemporaryDirectory() as temp:
            source = Path(temp) / "noisy"
            self.cli("new", source)
            path = source / "plugin.py"
            code = path.read_text("utf-8")
            path.write_text("import os\nprint('import')\nos.write(1, b'noise')\n" + code.replace(
                "    name =", "    print(ctx.text)\n    name ="), encoding="utf-8")
            data = self.cli("run", source, "--text", "Mira")
            self.assertEqual(len(data.splitlines()), 1)
            self.assertEqual(json.loads(data)["text"], "Hello, Mira!")
            path.write_text(code.replace("    name =", "    raise RuntimeError(ctx.text)\n    name ="),
                            encoding="utf-8")
            self.cli("run", source, "--text", "private fixture", success=False)

    def test_starlight_command_tool_and_event(self):
        with tempfile.TemporaryDirectory() as temp:
            target = Path(temp) / "stars.aionema-plugin"
            self.cli("pack", SAMPLE, "-o", target)
            result = json.loads(self.cli("run", target, "--name", "starlight", "--text", "Mira",
                                         "--config", '{"greeting":"晚安","step":3,"show_count":false}'))
            self.assertEqual(result["text"], "晚安，Mira！")
            self.assertEqual(result["storage"], {"count": "3"})
            self.assertEqual(result["logs"], ["Star count updated."])
            count = json.loads(self.cli("run", target, "--kind", "tool", "--name", "count",
                                        "--storage", json.dumps(result["storage"])))
            self.assertEqual((count["text"], count["storage"], count["logs"]), ("3", {}, []))
            self.cli("run", target, "--kind", "tool", "--arguments", '{"extra":1}', success=False)
            self.cli("run", target, "--arguments", '{}', success=False)
            event = json.loads(self.cli("run", target, "--kind", "event", "--name", "observe"))
            self.assertEqual(event["text"], "")
            self.assertEqual(event["logs"], ["Chat observation received."])
            self.cli("run", target, "--config", '{"step":true}', success=False)

    def test_planner_tool_parameters_are_explicit_and_bounded(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "units.aionema-plugin"
            self.cli("pack", UNITS, "-o", path)
            package = json.loads(path.read_bytes())
            manifest = package["manifest"]
            component = manifest["components"][0]
            param = component["parameters"][0]

            def check(success=False):
                path.write_text(json.dumps(package), encoding="utf-8")
                self.cli("check", path, success=success)

            self.assertEqual(component["argument_example"], {"value": 5, "unit": "km"})
            for value in (None, [], {"unit": "km"}, {"unit": "km", "value": False}):
                component["argument_example"] = value
                check()
            del component["argument_example"]
            del component["parameters"]
            check()
            component["parameters"] = []
            check(True)
            manifest["capabilities"] = []
            check()
            manifest["capabilities"] = ["planner_tool"]
            twelve = [dict(param, name=f"x{i}", description="星" * 66 + "!!") for i in range(12)]
            component["parameters"] = twelve
            check(True)
            without_required = {k: v for k, v in param.items() if k != "required"}
            for invalid in (None, {}, [param, param], [*twelve, param], [without_required]):
                component["parameters"] = invalid
                check()
            for change in ({"kind": "strings"}, {"name": "Bad"}, {"required": 1},
                           {"description": " "}, {"description": "星" * 67}, {"extra": True}):
                component["parameters"] = [{**param, **change}]
                check()
            component.update(kind="command", parameters=[])
            package["code"] = package["code"].replace("@plugin.tool", "@plugin.command")
            check()

    def test_packed_planner_tool_checks_arguments_before_execution(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "units.aionema-plugin"
            self.cli("pack", UNITS, "-o", path)
            command = ("run", path, "--kind", "tool")
            data = {"value": 5, "unit": "km"}
            result = json.loads(self.cli(*command, "--arguments", json.dumps(data)))
            self.assertEqual((result["text"], result["storage"], result["logs"]), ("3.11 mi", {}, []))
            values = {"value": 1.5, "unit": "mi", "precision": 6, "show_unit": False}
            result = json.loads(self.cli(*command, "--arguments", json.dumps(values)))
            self.assertEqual(result["text"], "2.414016")
            package = json.loads(path.read_bytes())
            marker = Path(temp) / "unexpected-execution"
            package["code"] = f"from pathlib import Path\nPath({str(marker)!r}).touch()\n" + package["code"]
            path.write_text(json.dumps(package), encoding="utf-8")
            self.cli(*command, success=False)
            self.cli(*command, "--arguments", json.dumps(data), "--text", "hidden", success=False)
            self.cli(*command, "--arguments", json.dumps(data), "--storage", '{"key":"v"}', success=False)
            for invalid in ('[]', '{"value":1}', '{"value":1,"value":2,"unit":"mi"}',
                            '{"value":1e999,"unit":"mi"}'):
                self.cli(*command, "--arguments", invalid, success=False)
            for change in ({"value": True}, {"value": 2**63}, {"precision": 1.0},
                           {"precision": False}, {"show_unit": 1}, {"unit": None}, {"other": 1}):
                self.cli(*command, "--arguments", json.dumps({**data, **change}), success=False)
            self.assertFalse(marker.exists())

    def test_planner_invocations_are_read_only_and_limit_encoded_argument_bytes(self):
        plugin = Plugin()
        request = {"protocol": 1, "request_id": "test", "action": "invoke", "kind": "tool",
                   "name": "sample", "text": "", "config": {}, "storage": {"count": "7"}}

        @plugin.tool("sample")
        def count(ctx):
            self.assertEqual(ctx.arguments, values)
            with self.assertRaises(TypeError):
                ctx.arguments["key"] = True
            with self.assertRaises(PluginError):
                ctx.storage["count"] = "8"
            with self.assertRaises(PluginError):
                del ctx.storage["count"]
            with self.assertRaises(PluginError):
                ctx.log("forbidden")
            return ctx.storage["count"]

        limit = {f"x{i}": "星" * 341 + "!" for i in range(3)}
        limit["last"] = ""
        length = len(json.dumps(limit, ensure_ascii=False, separators=(",", ":")).encode())
        limit["last"] = "x" * (4096 - length)
        for values in ({}, limit, {"min": -(2**63), "max": 2**63 - 1, "flag": True, "value": 0.125}):
            result = plugin.invoke({**request, "arguments": values})
            self.assertEqual((result["text"], result["storage"], result["logs"]), ("7", {}, []))
        for bad in (None, [], {"x": []}, {"x": None}, {"x": float("inf")}, {"Bad": 0},
                    {"x": -(2**63) - 1}, {"x": 2**63}, {"x": "星" * 342},
                    {f"x{i}": i for i in range(13)}, {**limit, "last": limit["last"] + "!"}):
            with self.assertRaises(PluginError):
                plugin.invoke({**request, "arguments": bad})
        with self.assertRaises(PluginError):
            plugin.invoke({**request, "arguments": {}, "text": "unexpected"})

    def test_manual_tools_keep_text_and_simulator_rejects_planner_side_effects(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "mixed.aionema-plugin"
            self.cli("pack", SAMPLE, "-o", path)
            package = json.loads(path.read_bytes())
            package["manifest"]["components"].append(
                {"kind": "tool", "name": "legacy", "description": "Manual only."})
            code = package["code"] + '''
@plugin.tool("legacy")
def legacy(ctx):
    assert not hasattr(ctx, "arguments")
    ctx.storage["saved"] = ctx.text
    ctx.log("saved")
    return ctx.text
'''
            package["code"] = code
            path.write_text(json.dumps(package), encoding="utf-8")
            command = ("run", path, "--kind", "tool", "--name")
            result = json.loads(self.cli(*command, "legacy", "--text", "hello"))
            self.assertEqual((result["text"], result["storage"], result["logs"]),
                             ("hello", {"saved": "hello"}, ["saved"]))
            self.cli(*command, "legacy", "--arguments", "{}", success=False)
            response = {"protocol": 1, "request_id": "local-simulation",
                        "text": "7", "logs": [], "storage": {}}
            for change in ({"logs": ["extra"]}, {"storage": {"count": "8"}}, {"blocked": True}):
                frame = json.dumps({**response, **change}).encode() + b"\n"
                package["code"] = code + f"\nplugin.serve = lambda pipe: pipe.write({frame!r})\n"
                path.write_text(json.dumps(package), encoding="utf-8")
                self.cli(*command, "count", "--arguments", "{}", success=False)

    def test_packed_observer_and_subscription_scaffolds(self):
        with tempfile.TemporaryDirectory() as temp:
            target = Path(temp) / "observer.aionema-plugin"
            self.cli("pack", OBSERVER, "-o", target)
            self.cli("check", target)
            message = ("message_observed", "--text", "星", "--audience", "direct")
            receipt = ("delivery_recorded", "--status", "rejected", "--platform", "sample")
            for args, log in ((message, "Observed direct message (3 bytes)."),
                              (receipt, "Delivery status on sample is rejected.")):
                source = Path(temp) / args[0]
                self.cli("new", source, "--kind", args[0])
                self.cli("run", source, "--kind", *args)
                result = json.loads(self.cli("run", target, "--kind", *args))
                self.assertEqual((result["text"], result["storage"], result["logs"]), ("", {}, [log]))
            for args in (("delivery_recorded",), (*receipt, "--text", "hidden"),
                         (*message, "--status", "delivered"), (*message, "--platform", "")):
                self.cli("run", target, "--kind", *args, success=False)
            self.cli("run", SAMPLE, "--kind", "message_observed", success=False)
            self.cli("run", SAMPLE, "--kind", "event", "--audience", "direct", success=False)

    def test_subscription_declarations_and_response_validation(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "observer.aionema-plugin"
            self.cli("pack", OBSERVER, "-o", path)
            package = json.loads(path.read_bytes())
            manifest = package["manifest"]
            component = manifest["components"][0]
            component["order"] = 0
            path.write_text(json.dumps(package), encoding="utf-8")
            self.cli("check", path, success=False)
            del component["order"]
            manifest["capabilities"].remove("message_observed")
            path.write_text(json.dumps(package), encoding="utf-8")
            self.cli("check", path, success=False)
            manifest["capabilities"].extend(["message_observed", "reply", "storage"])
            code = package["code"]
            package["code"] = code.replace(', on="message_observed"', '')
            path.write_text(json.dumps(package), encoding="utf-8")
            self.cli("check", path, success=False)
            response = {"protocol": 1, "request_id": "local-simulation", "text": "", "logs": [], "storage": {}}
            for change in ({"text": "replacement"}, {"storage": {"k": "v"}}, {"blocked": True}):
                frame = json.dumps({**response, **change}).encode() + b"\n"
                package["code"] = code + f"\nplugin.serve = lambda pipe: pipe.write({frame!r})\n"
                path.write_text(json.dumps(package), encoding="utf-8")
                self.cli("run", path, "--kind", "message_observed", success=False)

    def test_subscriptions_require_exact_read_only_inputs_and_no_return_value(self):
        plugin = Plugin()
        event = {"id": "0" * 64, "message_id": "a" * 64, "platform": "local",
                 "audience": "direct", "status": None}
        request = {"protocol": 1, "request_id": "test", "action": "invoke", "kind": "message_observed",
                   "name": "sample", "text": "星" * 5461 + "!", "config": {}, "storage": {}, "event": event}

        @plugin.event("sample", on="message_observed")
        @plugin.event("sample", on="delivery_recorded")
        def watch(ctx):
            self.assertEqual(ctx.event.message_id, event["message_id"])
            self.assertEqual(ctx.text, request["text"] if ctx.event.status is None else "")
            with self.assertRaises(AttributeError):
                ctx.event.id = "changed"
            with self.assertRaises(PluginError):
                ctx.storage["word"] = "denied"
            return result

        result = None
        plugin.invoke(request)
        for status in ("delivered", "rejected", "suppressed", "uncertain"):
            plugin.invoke({**request, "kind": "delivery_recorded", "text": "",
                           "event": {**event, "status": status}})
        for change in ({"id": "A" * 64}, {"message_id": "f" * 63}, {"platform": "星" * 43},
                       {"audience": "private"}, {"status": "delivered"}, {"sender": "unexpected"}):
            with self.assertRaises(PluginError):
                plugin.invoke({**request, "event": {**event, **change}})
        for change in ({"text": request["text"] + "!"}, {"storage": {"k": "v"}}, {"hook": {}},
                       {"event": {}}, {"kind": "delivery_recorded", "text": ""}):
            with self.assertRaises(PluginError):
                plugin.invoke({**request, **change})
        for result in ("", "text", HookResult.block()):
            with self.assertRaises(PluginError):
                plugin.invoke(request)

    def test_packed_hook_example(self):
        with tempfile.TemporaryDirectory() as temp:
            target = Path(temp) / "hooks.aionema-plugin"
            self.cli("pack", HOOKS, "-o", target)
            self.cli("check", target)

            def run(kind, *args):
                result = json.loads(self.cli("run", target, "--kind", kind, *args))
                self.assertEqual(result["storage"], {})
                return result

            roles = '["user","assistant","user","assistant","assistant"]'
            trim = run("filter_history", "--roles", roles)
            self.assertEqual((trim["text"], trim["omit"]), ("", [1]))
            trim = run("filter_history", "--roles", roles, "--config", '{"keep_ratio":0}')
            self.assertEqual(trim["omit"], [1, 3, 4])
            self.assertEqual(run("before_plan", "--text", "好？")["text"], "Answer the question first.")
            self.assertEqual(run("before_plan", "--text", "好")["text"], "")
            self.assertEqual(run("after_reply", "--text", "助手： Ready!")["text"], "Ready!")
            self.assertEqual(run("after_reply", "--text", "  original ")["text"], "  original ")
            muted = ("--config", '{"muted_groups":["7"]}', "--text", "Hello")
            self.assertEqual(run("before_send", *muted)["text"], "Hello")
            for result in (run("before_send", *muted, "--group-id", "7"),
                           run("before_send", "--text", "[draft] Hello")):
                self.assertIs(result["blocked"], True)
                self.assertEqual((result["text"], result["logs"]), ("", ["Reply held by guard_send."]))

    def test_hook_order_and_capabilities_match_static_decorators(self):
        with tempfile.TemporaryDirectory() as temp:
            source = Path(temp)
            manifest = json.loads((HOOKS / "manifest.json").read_bytes())
            config = source / "manifest.json"
            handler = source / "plugin.py"
            handler.write_text((HOOKS / "plugin.py").read_text("utf-8") + '''
@plugin.hook(kind="before_send", name="first", order=-100)
def first(ctx):
    return "early"
''', encoding="utf-8")
            component = {"kind": "before_send", "name": "first", "description": "First", "order": -100}
            manifest["components"].append(component)
            config.write_text(json.dumps(manifest), encoding="utf-8")
            result = self.cli("run", source, "--kind", "before_send", "--text", "hello")
            self.assertEqual(json.loads(result)["text"], "early")
            result = self.cli("run", source, "--kind", "before_send", "--text", "hello",
                              "--name", "guard_send")
            self.assertEqual(json.loads(result)["text"], "hello")
            for order in (-101, 101, False, -100.0, -99):
                component["order"] = order
                config.write_text(json.dumps(manifest), encoding="utf-8")
                self.cli("check", source, success=False)
            component["order"] = -100
            manifest["capabilities"].remove("before_send")
            config.write_text(json.dumps(manifest), encoding="utf-8")
            self.cli("check", source, success=False)

    def test_hook_cli_rejects_misplaced_inputs_and_invalid_settings(self):
        for args in (("filter_history", "--text", "no history text"),
                     ("filter_history", "--roles", '["system"]'),
                     ("filter_history", "--roles", json.dumps(["assistant"] * 65)),
                     ("before_plan", "--roles", '["user"]'),
                     ("after_reply", "--group-id", "7"),
                     ("before_send", "--group-id", "星" * 342),
                     ("before_send", "--config", '{"keep_ratio":1e999}'),
                     ("before_send", "--config", '{"keep_ratio":true}'),
                     ("before_send", "--config", '{"blocked_terms":[42]}')):
            with self.subTest(args=args):
                self.cli("run", HOOKS, "--kind", *args, success=False)

    def test_hook_worker_requires_one_bounded_input_frame(self):
        worker = ("from aionema_plugin import Plugin\nplugin = Plugin()\n"
                  "@plugin.hook('before_send', 'sample')\ndef keep(ctx): pass\nplugin.serve()")
        payload = json.dumps(hook_request("before_send")).encode()
        for data in (payload, payload.ljust(256 * 1024) + b"\n"):
            result = subprocess.run([sys.executable, "-B", "-S", "-c", worker], cwd=ROOT,
                                    input=data, capture_output=True, timeout=5, check=False)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(result.stdout, b"")
            self.assertNotIn(b"original", result.stderr)

    def test_simulator_checks_hook_response_even_with_a_custom_serve_method(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            manifest = json.loads((HOOKS / "manifest.json").read_bytes())
            manifest["capabilities"].extend(["reply", "storage"])
            (root / "manifest.json").write_text(json.dumps(manifest), encoding="utf-8")
            code = (HOOKS / "plugin.py").read_text("utf-8")
            response = {"protocol": 1, "request_id": "local-simulation",
                        "text": "replacement", "logs": [], "storage": {}}
            for change in ({"blocked": True}, {"storage": {"k": "v"}}, {"omit": [0]},
                           {"text": "x" * (64 * 1024)}):
                frame = json.dumps({**response, **change}).encode() + b"\n"
                (root / "plugin.py").write_text(
                    code + f"\nplugin.serve = lambda pipe: pipe.write({frame!r})\n", encoding="utf-8")
                self.cli("run", root, "--kind", "before_send", "--text", "Hello", success=False)

    def test_hook_data_is_scoped_read_only_and_bounded(self):
        plugin = Plugin()

        @plugin.hook("filter_history", "sample")
        def filter_history(ctx):
            self.assertEqual(ctx.roles, ("assistant", "user", "assistant"))
            self.assertEqual(ctx.text, "")
            self.assertIsNone(ctx.group_id)
            self.assertEqual(ctx.config.strings("terms"), ("x", "y"))
            with self.assertRaises(TypeError):
                ctx.config["terms"][0] = "change"
            with self.assertRaises(PluginError):
                ctx.storage["word"] = "denied"
            return HookResult(omit=(0, 2))

        request = hook_request("filter_history")
        request["config"] = {"terms": ["x", "y"]}
        self.assertEqual(plugin.invoke(request)["omit"], [0, 2])
        for update in ({"storage": {"word": "secret"}}, {"hook": {"group_id": None}},
                       {"hook": {"group_id": None, "roles": [], "text": "hidden"}},
                       {"config": {"terms": ["星" * 86]}}, {"config": {"terms": [""] * 65}},
                       {"config": {f"k{i}": ["x" * 256] * 64 for i in range(8)}}):
            with self.assertRaises(PluginError):
                plugin.invoke({**request, **update})

    def test_hook_results_cannot_exceed_stage_permissions(self):
        plugin = Plugin()
        for kind in ("filter_history", "before_plan", "after_reply", "before_send"):
            plugin.hook(kind, "sample")(lambda ctx: result)
        history = hook_request("filter_history")
        for result in (HookResult.block(), "unexpected text",
                       *(HookResult(omit=indices) for indices in
                         ((1,), (-1,), (3,), (False,), (0.0,), (0, 0), (2, 0), ("0",)))):
            with self.assertRaises(PluginError):
                plugin.invoke(history)
        for result in (HookResult.block(), HookResult(omit=(0,)), "x" * 4097):
            with self.assertRaises(PluginError):
                plugin.invoke(hook_request("before_plan"))
        for kind in ("after_reply", "before_send"):
            request = hook_request(kind)
            result = HookResult.block()
            self.assertTrue(plugin.invoke(request)["blocked"])
            result = HookResult(text="edited")
            self.assertEqual(plugin.invoke(request)["text"], "edited")
            for result in ("", "  ", HookResult(omit=(0,)), HookResult(blocked=1),
                           HookResult(text="reply", blocked=True)):
                with self.assertRaises(PluginError):
                    plugin.invoke(request)

    def test_inputs_are_immutable_and_storage_is_a_bounded_copy(self):
        plugin = Plugin()

        @plugin.command("hello")
        def greet(ctx):
            with self.assertRaises(AttributeError):
                ctx.text = "replacement"
            with self.assertRaises(TypeError):
                ctx.config["greeting"] = "replacement"
            with self.assertRaises(PluginError):
                ctx.config.integer("enabled")
            ctx.storage["word"] = "new"
            ctx.log("completed")
            return ctx.config.text("greeting")

        request = {"protocol": 1, "action": "invoke", "kind": "command", "name": "hello",
                   "text": "test", "request_id": "request-1", "storage": {"word": "old"},
                   "config": {"greeting": "Hello", "enabled": True}}
        result = plugin.invoke(request)
        self.assertEqual(result["storage"], {"word": "new"})
        self.assertEqual(request["storage"], {"word": "old"})
        self.assertEqual(result["request_id"], request["request_id"])
        for update in ({"protocol": True}, {"config": {"a": 2**31}}, {"text": "星" * 1366},
                       {"storage": {"bad key": "x"}}, {"extra": "denied"}):
            with self.assertRaises(PluginError):
                plugin.invoke({**request, **update})
        storage = Storage({f"key{i}": "x" for i in range(32)})
        with self.assertRaises(PluginError):
            storage["another"] = "entry"
        with self.assertRaises(PluginError):
            storage["key0"] = "星" * 342
        self.assertEqual(storage["key0"], "x")


if __name__ == "__main__":
    unittest.main()
