"""Synthetic, dependency-free SDK checks. Run from sdk/python with unittest discover -s tests."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from aionema_plugin import Plugin, PluginError, Storage

ROOT = Path(__file__).resolve().parents[1]
SAMPLE = ROOT / "examples" / "starlight"


class PluginTests(unittest.TestCase):
    def cli(self, *args, success=True):
        result = subprocess.run(
            [sys.executable, "-B", "-S", "-m", "aionema_plugin", *args],
            cwd=ROOT, capture_output=True, timeout=15, check=False,
        )
        self.assertEqual(result.returncode == 0, success, result.stderr)
        if not success:
            self.assertEqual(result.stdout, b"")
        return result.stdout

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
            count = self.cli("run", target, "--kind", "tool", "--name", "count",
                             "--storage", json.dumps(result["storage"]))
            self.assertEqual(json.loads(count)["text"], "3")
            event = json.loads(self.cli("run", target, "--kind", "event", "--name", "observe"))
            self.assertEqual(event["text"], "")
            self.assertEqual(event["logs"], ["Chat observation received."])
            self.cli("run", target, "--config", '{"step":true}', success=False)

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
