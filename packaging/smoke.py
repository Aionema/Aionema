"""Verify extracted native packages or an isolated Compose deployment through the real console."""

import argparse
import base64
import http.cookiejar
import hashlib
import json
import math
import struct
import os
from pathlib import Path
import signal
import socket
import stat
import subprocess
import sys
import tarfile
import tempfile
import time
import urllib.error
import urllib.request
import urllib.parse
import uuid
import zipfile


def isolated_environment():
    # Keep compiler metadata for Compose without inheriting accounts or model paths.
    return {k: v for k, v in os.environ.items()
            if not k.startswith("AIONEMA_") or k in ("AIONEMA_BUILD_REVISION", "AIONEMA_BUILD_SOURCE_URL")}


def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


class Console:
    def __init__(self, port):
        self.base = f"http://127.0.0.1:{port}"
        self.client = urllib.request.build_opener(
            urllib.request.ProxyHandler({}), urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))

    def call(self, path, body=None, method=None):
        data = json.dumps(body).encode() if body is not None else None
        req = urllib.request.Request(self.base + path, data=data, method=method, headers={
            "X-Aionema-Request": "console", "Content-Type": "application/json", "Origin": self.base})
        with self.client.open(req, timeout=8) as response:
            return json.load(response) if response.status != 204 else None

    def verify_binding(self, room):
        path = f"/api/rooms/{room}/binding"
        for name in ("package-reference", "package-candidate"):
            self.call("/api/profiles", {"name": name, "config": {
                "provider": "openai_compatible", "model": name, "base_url": "http://127.0.0.1:1/v1"}})
        self.call("/api/profiles/active", {"room": room, "name": "package-reference", "version": 0})
        info = self.call(path)
        candidate = next(p for p in self.call("/api/state")["profiles"]["items"] if p["name"] == "package-candidate")
        pick = next(v["pick"] for v in info["evidence"] if v["label"] == "moonstep")
        review = self.call(path + "/reviews", {
            "id": str(uuid.uuid4()), "version": info["binding"]["version"],
            "candidate": candidate["name"], "generation": candidate["generation"], "objects": [pick],
            "prompts": ["Which commitment?", "What memory?", "What does moonstep mean?", "Would you accept?"]})
        assert review["remote_calls"] == 8 and not review["ready"]
        assert all("night walk" in str(pair["input"]["memories"]) for pair in review["probes"])
        self.call(path + "/reviews/" + review["id"], method="DELETE")
        self.call("/api/profiles/active", {"room": room, "name": None, "version": 1})
        restored = self.call(path + "/rollback", {"version": 2})
        assert restored["target"]["name"] == "package-reference"
        self.call("/api/profiles/active", {"room": room, "name": None, "version": 3})
        assert self.call(path)["binding"]["target"] is None

    def verify_import(self, state, seed):
        room = state["rooms"][0]
        path = f"/api/rooms/{room['id']}"
        if seed:
            source = {"type": "maibot.jargon.export", "version": 2, "count": 1, "jargons": [
                {"content": "tidemark", "meaning": "the observation bell", "is_complete": True, "is_jargon": True}]}
            upload = {"name": "slang.json", "data": base64.b64encode(json.dumps(source).encode()).decode()}
            inspection = self.call("/api/intake/inspect", upload)
            origin, = inspection["origins"]
            assert inspection["source"]["format"] == source["type"]
            body = {"file": upload, "mapping": {"life": state["life"], "namespace": "release-observatory",
                    "routes": {origin: {"source_audience": "group", "to": room["scope"]}}}}
            review = self.call("/api/intake/preview", body)
            assert review["review"]["isolated_replay"]
            assert review["review"]["impact"]["results"][0]["decision"] == "add"
            assert all(i["basis"] != "inherited" for i in self.call(path+"/catalog")["items"])
            commit = {**body,"receipt":review["review"]["impact"]["receipt"],"ticket":review["ticket"]}
            assert not self.call("/api/intake/apply", commit)["impact"]["replayed"]
            assert self.call("/api/intake/apply", commit)["impact"]["replayed"]
        item, = [v for v in self.call(path+"/catalog")["items"] if v["basis"] == "inherited" and v["label"] == "tidemark"]
        detail = self.call(path+"/catalog/"+item["id"])
        assert detail["archives"][0]["namespace"] == "release-observatory"
        assert detail["archives"][0]["archive_sha256"]
        if seed:
            result = self.call(path+"/messages", {"id":"release-archive","text":"What does tidemark mean?"})
            assert "According to the imported record" in str(result["messages"])
            assert "the observation bell" in str(result["messages"])
            proof = self.call(path+"/reply-sources?"+urllib.parse.urlencode({"event":result["messages"][-1]["event"]}))
            assert any(r["kind"] == "jargon" and r["text"] == "the observation bell" for r in proof["sources"])

    def verify_pending_messages(self, state, seed):
        name = "Release receipt review"
        if seed:
            room = self.call("/api/rooms", {"conversation": name})
        else:
            room = next(r for r in state["rooms"] if r["scope"]["conversation"] == name)
        path = "/api/rooms/" + room["id"]
        reviews = path + "/archive-reviews"
        marker = "quiet-orbit"
        if seed:
            fixture = Path(__file__).resolve().parents[1] / "crates/aionema-migration/tests/fixtures/instance-v149.zip"
            upload = {"name": fixture.name, "data": base64.b64encode(fixture.read_bytes()).decode()}
            inspection = self.call("/api/intake/inspect", upload)
            assert marker not in json.dumps(inspection)
            item = next(i for i in inspection["items"] if i["key"] == "instance/mai_messages/2")
            assert item["status"] == "pending_review"
            origin, = item["origins"]
            body = {"file": upload, "mapping": {"life": state["life"], "namespace": "release-old-instance",
                "routes": {origin["key"]: {"source_audience": "group", "to": room["scope"]}}, "only": [item["key"]]}}
            plan = self.call("/api/intake/preview", body)
            assert marker not in json.dumps(plan)
            self.call("/api/intake/apply", {**body,"receipt":plan["review"]["impact"]["receipt"],"ticket":plan["ticket"]})
            pending = self.call(reviews+"?status=pending_review")
            row, = pending["items"]
            assert not pending["has_more"] and marker not in json.dumps(pending)
            assert marker not in json.dumps(self.call(path+"/catalog"))
            def ask(message_id):
                result = self.call(path+"/messages", {"id": message_id, "text": "What do you remember?"})
                return next(v["text"] for v in reversed(result["messages"]) if v["from_subject"])
            assert marker not in ask("before-receipt-verification")
            detail_path = reviews+"/item?"+urllib.parse.urlencode({"event":row["event"]})
            detail = self.call(detail_path)
            assert marker in detail["source"]["text"] and not detail["history"]
            def submit(detail, action, reason):
                review = detail["review"]
                return self.call(reviews+"/item", {"event":review["event"],"version":review["version"],"action":action,
                    "reason":reason,"ticket":detail["ticket"]})
            result = submit(detail,"verify","Checked the synthetic reference transcript")
            assert result["review"]["status"] == "verified" and len(result["history"]) == 1
            reply = ask("after-receipt-verification")
            assert "According to the imported record" in reply and marker in reply
            latest = self.call(detail_path)
            result = submit(latest,"revoke","The synthetic intake observation was withdrawn")
            assert result["review"]["status"] == "revoked" and len(result["history"]) == 2
            assert marker not in ask("after-receipt-revocation")
        revoked = self.call(reviews+"?status=revoked")["items"]
        assert len(revoked) == 1 and revoked[0]["version"] == 2
        assert marker not in json.dumps(self.call(path+"/catalog"))

    def verify_learning_settings(self, state, seed):
        name = "Release learning modes"
        room = (self.call("/api/rooms", {"conversation": name}) if seed else
                next(r for r in state["rooms"] if r["scope"]["conversation"] == name))
        path = "/api/rooms/" + room["id"]
        url = "/api/learning-settings"
        route = self.call(url)
        default = {kind: {"learn": True, "use": True} for kind in ("expression", "jargon", "sticker", "person", "memory")}
        if seed:
            assert route["version"] == 0 and route["settings"] == default
            learning_off = {**default, "jargon": {"learn": False, "use": True}}
            stored = self.call(url, {"version": 0, "settings": learning_off})
            assert stored["version"] == 1 and stored["settings"] == learning_off
            try:
                self.call(url, {"version": 0, "settings": default})
            except urllib.error.HTTPError as error:
                assert error.code == 409
            else:
                raise RuntimeError("Stale settings unexpectedly replaced the current version")
            self.call(path+"/messages", {"id":"settings-learn-off","text":"winterbell means a morning shift"})
            assert not any(i["kind"] == "jargon" and i["label"] == "winterbell"
                           for i in self.call(path+"/catalog")["items"])
            assert "winterbell means a morning shift" in str(self.call(path+"/messages"))
            recommendation_off = {**default, "jargon": {"learn": True, "use": False}}
            stored = self.call(url, {"version": 1, "settings": recommendation_off})
            assert stored["version"] == 2 and stored["settings"] == recommendation_off
            self.call(path+"/messages", {"id":"settings-use-off","text":"sunmark means the noon shift"})
            current = self.call("/api/rooms/"+state["rooms"][0]["id"]+"/learning-settings")
            assert current["settings"] == recommendation_off and current["version"] == 2
            self.call(url, {"version": 2, "settings": default})
        assert self.call(url)["version"] == 3
        assert any(i["kind"] == "jargon" and i["label"] == "sunmark" for i in self.call(path+"/catalog")["items"])
        assert self.call("/api/rooms/"+state["rooms"][0]["id"]+"/learning-settings")["settings"] == default

    def verify_life_branch(self, state, seed):
        room = state["rooms"][0]["id"]
        base = f"/api/rooms/{room}"
        path = base + "/branches"
        listing = self.call(path)
        assert listing["parent"] == state["life"]
        if seed:
            source, = [v for v in listing["sources"] if v["kind"] == "jargon" and v["label"] == "moonstep"]
            selection = {"name":"Release branch", "items":[source["id"]]}
            preview = self.call(path + "/preview", selection)
            assert preview["parent"] == state["life"]
            assert [v["id"] for v in preview["items"]] == selection["items"]
            assert not self.call(path)["branches"]
            confirmed = {**selection, "receipt": preview["receipt"]}
            saved = self.call(path, confirmed)
            assert self.call(path, confirmed) == saved
            child = saved["branch"]
            assert child["life"] != state["life"] and child["parent"] == state["life"]
            assert child["checkpoint"] == preview["checkpoint"]
            assert child["checkpoint_hash"] == preview["checkpoint_hash"]
            assert not saved["messages"] and [v["id"] for v in saved["inherited"]] == selection["items"]
            send = path + "/" + child["life"] + "/messages"
            answer = self.call(send, {"id":"child-question", "text":"What does moonstep mean?"})
            assert "a night walk" in answer["messages"][-1]["text"]
            self.call(send, {"id":"child-fact", "text":"driftbell means a private shift"})
            listing = self.call(path)
        child, = listing["branches"]
        assert child["parent"] == state["life"] and child["life"] != state["life"]
        view = self.call(path + "/" + child["life"])
        assert view["branch"] == child
        assert view["branch"]["turns"] == 2
        assert "a night walk" in str(view["messages"])
        assert [v["label"] for v in view["inherited"]] == ["moonstep"]
        assert any(v["label"] == "driftbell" for v in view["catalog"])
        assert all(v["label"] != "driftbell" for v in self.call(base+"/catalog")["items"])
        assert "driftbell" not in str(self.call(base+"/messages"))

    def life_file(self, life):
        request = urllib.request.Request(self.base+"/api/life-archive/export")
        with self.client.open(request,timeout=20) as response:
            assert response.headers.get_content_type() == "application/octet-stream"
            assert response.headers.get_filename() == f"aionema-{life}.lifebundle"
            data = response.read()
        assert data.startswith(b"PK")
        return data

    def import_life(self, data):
        request = urllib.request.Request(self.base+"/api/life-archive/restore", data=data,
            headers={"X-Aionema-Request":"console", "Content-Type":"application/octet-stream","Origin":self.base})
        with self.client.open(request,timeout=20) as response:
            return json.load(response)

    def ready(self):
        for _ in range(120):
            try:
                health = self.call("/health")
                if health.get("app") == "aionema" and health.get("status") == "ok":
                    return
            except (OSError, ValueError):
                pass
            time.sleep(0.25)
        raise RuntimeError("The Aionema health endpoint did not become ready")

    def verify(self, token, seed, restored_parent=False):
        self.ready()
        try:
            self.call("/api/state")
        except urllib.error.HTTPError as error:
            assert error.code == 401
        else:
            raise RuntimeError("Unauthenticated request reached operator data")
        self.call("/api/login", {"token": token})
        state = self.call("/api/state")
        if state.get("setup_required"):
            assert seed and state["operator"]["owner"]
            self.call("/api/setup/life", {"name": "  星野 Orbit  "})
            state = self.call("/api/state")
        assert state["name"] == "星野 Orbit"
        if seed:
            catalog = self.call("/api/plugins?source=registry")
            assert catalog["registry"]["bundled"] and catalog["total"] >= 7
            assert not catalog["retained"] and not any(p["installed"] for p in catalog["items"])
            assert self.call("/api/plugins?source=maibot")["total"] == 0
        room = state["rooms"][0]["id"]
        personality = self.call("/api/personality")
        assert personality["life"] == state["life"]
        assert not personality["enabled"] and personality["observations"] == 0
        assert personality["model"] is None
        # A fresh host never requests a model solely to display its settings.
        compute = self.call("/api/local-compute")
        identity = self.call("/api/personality/identity")
        ranking = self.call("/api/memory-ranker")
        assert compute["life"] == identity["life"] == ranking["life"] == state["life"]
        assert not compute["enabled"] and compute["last"] is None
        assert not identity["controlled"] and not any(s["enabled"] for s in identity["sources"])
        assert ranking["mode"] == ranking["effective"] == "disabled"
        assert ranking["weights"] == "assets_missing"
        hub = personality["download"]
        assert hub["supported"] and hub["status"] == "not_installed"
        assert hub["bytes"] == 0 and hub["total"] > 470_000_000
        assert hub["repo"] == "Kohaku2580/ethos-5m-open-v0.1.0"
        assert hub["e5_repo"] == "intfloat/multilingual-e5-small"
        assert len(hub["revision"]) == len(hub["e5_revision"]) == 40
        if seed:
            turn = self.call(f"/api/rooms/{room}/messages", {
                "id": "release-smoke", "text": "moonstep means a night walk", "attachment": None})
            assert turn["delivery"]["delivered"] and len(turn["messages"]) == 2, turn
        items = self.call(f"/api/rooms/{room}/catalog")["items"]
        assert any(row["kind"] == "jargon" and row["detail"] == "a night walk" for row in items)
        if seed:
            self.verify_binding(room)
        self.verify_import(state, seed)
        self.verify_pending_messages(state, seed)
        self.verify_learning_settings(state, seed)
        if restored_parent:
            branch_info = self.call(f"/api/rooms/{room}/branches")
            assert not branch_info["sources"] and not branch_info["branches"]
        else:
            self.verify_life_branch(state, seed)
        if seed:
            restored = self.import_life(self.life_file(state["life"]))
            assert restored["disposition"] == "preserved" and restored["current"]
            assert restored["life"] == state["life"]
        return state["life"]


def unpack(package, directory):
    if package.suffix == ".zip":
        with zipfile.ZipFile(package) as archive:
            for entry in archive.infolist():
                path = Path(entry.filename)
                if path.is_absolute() or ".." in path.parts:
                    raise ValueError(f"Unsafe archive path: {path}")
                archive.extract(entry, directory)
                mode = entry.external_attr >> 16
                if mode and os.name != "nt":
                    (directory / path).chmod(stat.S_IMODE(mode))
    else:
        with tarfile.open(package) as archive:
            archive.extractall(directory, filter="data")
    roots = list(directory.iterdir())
    assert len(roots) == 1 and roots[0].is_dir()
    return roots[0]


def stop(process):
    if process.poll() is not None:
        return
    if os.name == "nt":
        subprocess.run(["taskkill", "/T", "/F", "/PID", str(process.pid)], check=False, capture_output=True)
    else:
        process.send_signal(signal.SIGINT)
    try:
        process.wait(timeout=12)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait()


def check_society(command, module, env=None):
    raw = subprocess.check_output(command + ["--wasm", module, "--days", "1"], env=env, timeout=60)
    comparison = json.loads(raw)
    assert comparison["peer_relay"]["delivered_hops"] == 3
    for name in ("baseline", "evaluated", "wasm"):
        assert comparison[name]["total"]["private_inputs"] == 0
        assert comparison[name]["total"]["grounded"] > 0


def check_continuity(host, importer, root):
    fixture = Path(__file__).resolve().parents[1] / "crates/aionema-migration/tests/fixtures/instance-v149.zip"
    custody = root / "custody"
    custody.mkdir(mode=0o700)

    def cli(*args):
        return json.loads(subprocess.check_output([importer, *args], text=True, timeout=30))

    source = cli("inspect", fixture)
    key = "instance/mai_messages/1"
    original = next(row for row in source["objects"] if row["key"] == key)
    origin, = original["origins"]
    archived = "instance/mai_messages/2"
    target = {"platform":"console","account":"local","audience":"group","conversation":"Night shift","topic":None}
    declaration = root / "declaration.json"
    declaration.write_text(json.dumps({"deployment":"preview-observatory","source_id":"receiver-a",
        "operator":"fixture-admin","evidence":"Synthetic installation inventory record 42","watermark":9007199254740993}))
    mapping = root / "mapping.json"
    mapping.write_text(json.dumps({"name":"Earlier observer","routes":{origin["key"]:{"source_audience":"group","to":target}},
        "only":[key, archived]}))
    args = [custody,fixture,declaration,mapping]
    preview = cli("continuity-plan",*args)
    assert preview["life"] is None and not preview["blocked"] and not Path(preview["ledger"]).exists()
    saved = cli("continuity-apply",*args,preview["receipt"])
    assert saved["new_registration"] and saved["life"] and Path(saved["ledger"]).is_file()
    again = cli("continuity-plan",*args)
    assert again["life"] == saved["life"] and cli("continuity-apply",*args,again["receipt"])["replayed"]
    port = free_port()
    token = str(uuid.uuid4())
    env = dict(isolated_environment(), AIONEMA_LISTEN=f"127.0.0.1:{port}", AIONEMA_DATA=saved["data_directory"],
        AIONEMA_ADMIN_TOKEN=token,AIONEMA_NO_BROWSER="1",AIONEMA_GATEWAY_TOKEN="short",
        AIONEMA_REFLECTION_INTERVAL_SECONDS="unused",AIONEMA_ONEBOT_API_BASE="invalid")
    with (root/"shadow.log").open("wb") as stream:
        process = subprocess.Popen([host,"serve"],env=env,stdin=subprocess.DEVNULL,stdout=stream,stderr=stream)
        try:
            console = Console(port)
            console.ready()
            console.call("/api/login",{"token":token})
            state = console.call("/api/state")
            assert state["life"] == saved["life"] and state["lifecycle"] == "staged"
            assert state["continuity"]["latest"]["watermark"] == "9007199254740993"
            assert all(not value for value in state["platforms"].values())
            room, = state["rooms"]
            url = "/api/rooms/"+room["id"]
            items = console.call(url+"/catalog")["items"]
            assert any(row["basis"] == "continued" and "amber-meridian" in row["detail"] for row in items)
            assert "quiet-orbit" not in json.dumps(items)
            pending, = console.call(url+"/archive-reviews?status=pending_review")["items"]
            detail = console.call(url+"/archive-reviews/item?"+urllib.parse.urlencode({"event":pending["event"]}))
            assert "quiet-orbit" in detail["source"]["text"] and detail["ticket"] is None
            for path,body in [(url+"/messages",{"id":"no-delivery","text":"hello"}),("/api/lifecycle",{"active":True}),
                    ("/api/profiles",{}),("/platforms/telegram",{}),("/gateway/messages",{}),(url+"/archive-reviews/item",{})]:
                try:
                    console.call(path,body)
                except urllib.error.HTTPError as error:
                    assert error.code in (404,405), (path,error.code)
                else:
                    raise RuntimeError(f"Shadow unexpectedly mounted {path} for writing")
            subprocess.run([host,"launch"],env=env,timeout=10,check=True,capture_output=True)
            different = dict(env,AIONEMA_DATA=str(root/"unrelated"))
            wrong = subprocess.run([host,"launch"],env=different,timeout=10,capture_output=True)
            assert wrong.returncode != 0 and not (root/"unrelated").exists()
            console.call("/api/logout",{})
        finally:
            stop(process)


def reference_case(model):
    """A raw operator check for the release fixture with one nonzero action bias."""
    shapes = {
        "in_dt":[1], "in_active":[1], "in_caps":[1,3], "in_x":[1,512],
        "in_candidates":[1,32,416], "in_type_ids":[1,32], "in_valid":[1,32],
        "out_z":[1,384], "out_scores":[1,32], "out_types":[1,16],
        "out_next_event":[1,384], "out_outcome":[1,32,8], "out_affect":[1,8], "out_attention":[1,1],
    }
    for key, shape in {"f":[384], "a":[128], "p":[320], "i":[192], "P":[128,128]}.items():
        shapes["in_"+key] = shapes["out_"+key+"1"] = [1]+shape
    header, data = {}, bytearray()
    for name, shape in shapes.items():
        dtype = {"in_type_ids":"I64", "in_active":"U8", "in_valid":"U8"}.get(name,"F32")
        size = math.prod(shape)*{"I64":8,"U8":1,"F32":4}[dtype]
        offset = len(data)
        data.extend(bytes([1 if dtype == "U8" else 0])*size)
        if name == "out_types":
            struct.pack_into("<f",data,offset+4,0.25)
        header["zero__"+name] = {"shape":shape, "dtype":dtype, "data_offsets":[offset,len(data)]}
    encoded = json.dumps(header,separators=(",",":")).encode()
    encoded += b" " * (-len(encoded) % 8)
    payload = struct.pack("<Q",len(encoded))+encoded+data
    path = model/"examples"/"synthetic_golden_vectors.safetensors"
    path.parent.mkdir()
    path.write_bytes(payload)
    return path


def check_ethos(binary, root):
    """Exercise the shipped FP32 executable with temporary synthetic tensors."""
    def call(*args, ok=True):
        result = subprocess.run([binary, *args], capture_output=True, text=True, timeout=30)
        assert (result.returncode == 0) == ok, (args[0], result.stderr)
        return json.loads(result.stdout) if ok else None

    model = root / "synthetic-ethos"
    model.mkdir()
    abi = call("describe")
    assert len(abi["parameters"]) == 46 and abi["parameter_count"] == 5018404
    assert abi["state_bytes_fp32"] == 69632
    text = call("example-text")
    assert [event.get("remember", False) for event in text["events"]] == [True, False]
    assert [candidate["type_id"] for candidate in text["candidates"]] == [0, 1, 2, 15]
    assert text["candidates"][-1]["valid"] is False

    def tensors(path, rows):
        header, payload = {}, bytearray()
        for name, shape in rows:
            start = len(payload)
            payload.extend(bytes(4 * math.prod(shape)))
            if name == "action_type.bias":
                struct.pack_into("<f", payload, start+4, 0.25)
            if name == "projection":
                struct.pack_into("<f", payload, start, 1.0)
            header[name] = {"shape":shape, "dtype":"F32", "data_offsets":[start,len(payload)]}
        encoded = json.dumps(header,separators=(",",":")).encode()
        encoded += b" " * (-len(encoded) % 8)
        with path.open("wb") as target:
            target.write(struct.pack("<Q",len(encoded)))
            target.write(encoded)
            target.write(payload)
        with path.open("rb") as source:
            return hashlib.file_digest(source,"sha256").hexdigest()

    weights = tensors(model/"model.safetensors", [(r["name"],r["shape"]) for r in abi["parameters"]])
    projection = tensors(model/"memory_projection.safetensors", [("projection",[384,64])])
    manifest = {"model_id":"synthetic-release-check","architecture":abi["architecture"],
        "parameter_count":abi["parameter_count"],"state_shapes":abi["state_shapes"],"state_schema":"ethos-state-v1",
        "feature_schema":"ethos-event-v1","action_schema":"ethos-action-v1","dtype":{"weights":"float32","state":"float32"},
        "artifacts":{"model.safetensors":weights,"memory_projection.safetensors":projection}}
    (model/"manifest.json").write_text(json.dumps(manifest))
    assert call("inspect",model)["model"]["model_sha256"] == weights
    # Exporters can defer pinning an external text encoder while providing a complete FP32 core.
    manifest["encoder"] = {"id":"intfloat/multilingual-e5-small","revision":"pinned-on-download"}
    config = {
        "schema_version":"ethos-model-v1", "state_schema":"ethos-state-v1",
        "architecture":abi["architecture"], "parameter_count":abi["parameter_count"],
        "dims":{"event_input":512, "semantic":384, "metadata_values":32, "metadata_mask":32,
            "memory_readout":64, "enc_hidden":384, "fast":384, "affect":128, "slow":320,
            "identity":192, "readout_in":1024, "readout_out":384, "key":128, "value":128,
            "plastic_matrix":[128,128], "action_types":16, "candidate_input":416, "candidate_proj":128,
            "outcome_hidden":128, "outcome_dim":8, "affect_dim":8, "attention_dim":1, "max_candidates":32},
        "dtype":manifest["dtype"], "memory_projection":{"shape":[384,64]},
        "half_life_seconds":{"fast":60, "affect":7200, "plastic":86400},
        "plasticity":{"eta":0.15, "frobenius_bound":8, "normalize_eps":1e-6},
        "caps_max":{"identity":0.005,"slow":0.03,"plastic":1},
        "layernorm_eps":1e-5, "gru_gate_order":"pytorch_r_z_n",
        "score_temperature_scale":8, "invalid_candidate_fill":-1e9,
    }
    case = reference_case(model)
    key = case.relative_to(model).as_posix()
    manifest["artifacts"][key] = hashlib.sha256(case.read_bytes()).hexdigest()
    config_bytes = json.dumps(config).encode()
    (model/"model_config.json").write_bytes(config_bytes)
    call("inspect",model,ok=False)
    manifest["artifacts"]["model_config.json"] = hashlib.sha256(config_bytes).hexdigest()
    (model/"manifest.json").write_text(json.dumps(manifest))
    inspected = call("inspect",model)
    assert abs(inspected["operators"]["plasticity"]["eta"]-0.15) < 1e-6
    reference = call("verify-vectors",model)
    assert reference["compared"] == 18489 and reference["max_abs_error"] == 0
    original = case.read_bytes()
    case.write_bytes(original[:-4]+struct.pack("<f",0.5))
    manifest["artifacts"][key] = hashlib.sha256(case.read_bytes()).hexdigest()
    (model/"manifest.json").write_text(json.dumps(manifest))
    call("verify-vectors",model,ok=False)
    case.write_bytes(original)
    manifest["artifacts"][key] = hashlib.sha256(original).hexdigest()
    (model/"manifest.json").write_text(json.dumps(manifest))
    call("verify-text-assets",model,ok=False)
    # A missing or unsuitable detached encoder must never change the FP32 core.
    sample = root / "text-request.json"
    sample.write_text(json.dumps(text))
    empty = root / "empty-handoff"
    empty.mkdir()
    (empty / "inventory.json").write_text(json.dumps({
        "revision": "pinned-on-download", "model_id": "intfloat/multilingual-e5-small", "files": {}}))
    call("verify-text-assets", model, empty, ok=False)
    call("verify-text", model, empty, ok=False)
    call("replay-text", model, empty, sample, ok=False)
    assert call("inspect", model) == inspected
    (model/"model_config.json").write_bytes(config_bytes+b" ")
    call("inspect",model,ok=False)
    (model/"model_config.json").write_bytes(config_bytes)
    selection = root / "memories.json"
    selection.write_text(json.dumps({"vectors":[[1]+[0]*383]}))
    projected = call("project",model,selection)
    assert projected["projection_sha256"] == projection and projected["memory"] == [1]+[0]*63
    request = call("example")
    req, saved = root/"shadow.json", root/"shadow-checkpoint.json"
    req.write_text(json.dumps(request))
    first = call("replay",model,req,"--save",saved)
    assert first["heads"]["scores"] == [0,0.25] and first["ranks"][-1]["best"] == 1
    assert first["checkpoint"]["sequence"] == 1
    repeated = call("replay",model,req,"--resume",saved)
    assert repeated["checkpoint"] == first["checkpoint"]
    request["scope"]["conversation"] = "Other room"
    req.write_text(json.dumps(request))
    call("replay",model,req,"--resume",saved,ok=False)


def check_life_file(exe, importer, root, life, data):
    """The source service has stopped. A single file restores into a new local directory."""
    archive = root / "synthetic.lifebundle"
    archive.write_bytes(data)
    command = [importer, "life-restore", archive]
    result = json.loads(subprocess.check_output(command, cwd=root, timeout=30))
    assert result["life"] == life and result["disposition"] == "restored"
    again = json.loads(subprocess.check_output(command, cwd=root, timeout=30))
    assert again["disposition"] == "preserved" and again["revision"] == result["revision"]
    directory = Path(result["data_directory"])
    assert (directory / "life.db").is_file() and not (directory / "console.db").exists()
    port = free_port()
    token = str(uuid.uuid4())
    env = dict(isolated_environment(), AIONEMA_LISTEN=f"127.0.0.1:{port}", AIONEMA_DATA=str(directory),
               AIONEMA_ADMIN_TOKEN=token, AIONEMA_NO_BROWSER="1")
    with (root / "restored.log").open("wb") as stream:
        process = subprocess.Popen([exe,"serve"],env=env,stdout=stream,stderr=stream)
        try:
            restored = Console(port)
            assert restored.verify(token, False, restored_parent=True) == life
            state = restored.call("/api/state")
            assert state["profiles"]["items"] == []
            room = state["rooms"][0]["id"]
            answer = restored.call(f"/api/rooms/{room}/messages",
                {"id":"after-file-only-restore","text":"What does moonstep mean?"})
            assert "a night walk" in answer["messages"][-1]["text"]
        finally:
            stop(process)


def native(package):
    sidecar = package.with_name(package.name + ".sha256")
    manifest = sidecar if sidecar.exists() else package.with_name("SHA256SUMS")
    entries = [line.split("  ", 1) for line in manifest.read_text().splitlines() if line.strip()]
    matching = [entry for entry in entries if len(entry) == 2 and entry[1] == package.name]
    assert len(matching) == 1, "archive missing or repeated in checksum manifest"
    expected, filename = matching[0]
    with package.open("rb") as stream:
        assert filename == package.name and hashlib.file_digest(stream, "sha256").hexdigest() == expected
    with tempfile.TemporaryDirectory(prefix="Aionema release smoke ") as tmp:
        tmp = Path(tmp)
        extracted = tmp / "package with spaces"
        extracted.mkdir()
        folder = unpack(package, extracted)
        launchers = [f for f in folder.iterdir() if f.name.startswith("Start Aionema.")]
        assert len(launchers) == 1
        assert not (folder / "sdk").exists()
        start = (folder / "START-HERE.txt").read_text(encoding="utf-8")
        assert "https://github.com/Aionema/Aionema-SDK" in start
        assert "AIONEMA_LIFE_NAME" in start and "docs/guides/" not in start
        assert "https://docs.aionema.chat/deploy-prompt.md" in start
        assert all(f"https://docs.aionema.chat/{prefix}deploy/" in start for prefix in ("", "en/"))
        assert "GNU AFFERO GENERAL PUBLIC LICENSE" in (folder / "LICENSE").read_text()
        source_info = (folder / "SOURCE.txt").read_text().splitlines()
        source_revision = next(line.split(": ", 1)[1] for line in source_info if line.startswith("Revision: "))
        assert any(line.startswith("Corresponding source") for line in source_info)
        assert (folder / "THIRD-PARTY-NOTICES.txt").stat().st_size > 10000
        exe = folder / ("aionema.exe" if os.name == "nt" else "aionema")
        society = folder / ("aionema-society.exe" if os.name == "nt" else "aionema-society")
        importer = folder / ("aionema-import.exe" if os.name == "nt" else "aionema-import")
        assert "aionema-import plan" in subprocess.check_output([importer, "--help"], text=True)
        check_society([str(society)], str(folder / "examples" / "recall-policy.wasm"))
        ethos = folder / ("aionema-ethos.exe" if os.name == "nt" else "aionema-ethos")
        check_ethos(ethos, tmp)
        check_continuity(exe, importer, tmp)
        port = free_port()
        # Exercise the actual launcher defaults in a synthetic user directory.
        home = tmp / "test home"
        home.mkdir()
        env = dict(isolated_environment(), AIONEMA_LISTEN=f"127.0.0.1:{port}", AIONEMA_NO_BROWSER="1",
                   HOME=str(home), LOCALAPPDATA=str(home), XDG_DATA_HOME=str(home))
        base = home / ("Aionema" if os.name == "nt" else
                       "Library/Application Support/Aionema" if sys.platform == "darwin" else "aionema")
        expected_data = base / source_info[0].split()[1]
        launcher = ["cmd.exe", "/d", "/c", launchers[0].name] if os.name == "nt" else [str(launchers[0])]
        binary_version = subprocess.run([exe, "--version"], env=env, check=True, capture_output=True, text=True).stdout.strip()
        assert binary_version == f"{source_info[0]} ({source_revision})", binary_version
        identity = token = None
        for first in (True, False):
            log = tmp / ("first.log" if first else "restart.log")
            with log.open("wb") as stream:
                process = subprocess.Popen(launcher, cwd=folder, env=env, stdin=subprocess.DEVNULL, stdout=stream, stderr=stream)
                try:
                    console = Console(port)
                    console.ready()
                    assert (expected_data / "life.db").is_file() == (not first)
                    assert not (base / "life.db").exists()
                    subprocess.run([exe, "health"], env=env, check=True, capture_output=True)
                    if first:
                        # Reopening the launcher during setup must find the same service.
                        subprocess.run(launcher, cwd=folder, env=env, check=True, timeout=10, capture_output=True)
                        assert not (expected_data / "life.db").exists()
                        line = next(s for s in log.read_text(encoding="utf-8", errors="replace").splitlines() if s.startswith("First administrator token"))
                        token = line.rsplit(": ", 1)[1]
                    life = console.verify(token, first)
                    assert (expected_data / "life.db").is_file()
                    assert console.call("/api/state")["version"] == expected_data.name
                    if first:
                        identity = life
                        # A second launch opens the same service and returns.
                        subprocess.run(launcher, cwd=folder, env=env, check=True, timeout=10, capture_output=True)
                    else:
                        assert life == identity
                        data = console.life_file(life)
                finally:
                    stop(process)
        check_life_file(exe, importer, tmp, identity, data)
        print(f"Verified launcher, authentication, chat, learning, independent branches, restart and file-only recovery for {package.name}")


def check_document_context():
    root = Path(__file__).resolve().parents[1]
    with tempfile.TemporaryDirectory(prefix="Aionema context ") as tmp:
        context = Path(tmp) / "context"
        context.mkdir()
        (context / ".dockerignore").write_bytes((root / ".dockerignore").read_bytes())
        public = {Path("docs/guides/recall-policy.wasm"), Path("docs/guides/recall-policy.wat")}
        for path in public:
            (context / path).parent.mkdir(parents=True, exist_ok=True)
            (context / path).write_bytes((root / path).read_bytes())
        for path in ("docs/PROPOSAL.md", "docs/sources/example.md", "docs/development/run.json", "docs/guides/scratch.md"):
            target = context / path
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text("synthetic build-context fixture")
        exported = Path(tmp) / "exported"
        subprocess.run(["docker", "buildx", "build", "--file", "-", "--output",
                        f"type=local,dest={exported}", str(context)],
                       input=b"FROM scratch\nCOPY docs/ /docs/\n", check=True)
        assert {file.relative_to(exported) for file in exported.rglob("*") if file.is_file()} == public


def container():
    check_document_context()
    port = free_port()
    token = "compose-smoke-only-operator-token"
    env = dict(isolated_environment(), AIONEMA_PORT=str(port), AIONEMA_ADMIN_TOKEN=token, AIONEMA_LIFE_NAME="星野 Orbit")
    prefix = ["docker", "compose", "-p", f"aionema-preview-smoke-{os.getpid()}"]
    try:
        subprocess.run(prefix + ["up", "--build", "-d"], env=env, check=True)
        ethos = subprocess.check_output(prefix + ["exec","-T","aionema","aionema-ethos","describe"],env=env)
        assert json.loads(ethos)["parameter_count"] == 5018404
        check_society(prefix + ["exec", "-T", "aionema", "aionema-society"], "/usr/share/doc/aionema/recall-policy.wasm", env)
        first = Console(port).verify(token, True)
        subprocess.run(prefix + ["restart"], env=env, check=True)
        assert Console(port).verify(token, False) == first
        binary = subprocess.run(prefix + ["exec", "-T", "aionema", "aionema", "health"], env=env, check=True, capture_output=True)
        assert b"ready" in binary.stdout
        print("Verified Compose health, authentication, chat, independent branches, named-volume persistence and restart")
    finally:
        subprocess.run(prefix + ["down", "--volumes"], env=env, check=False)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--archive", type=Path)
    group.add_argument("--compose", action="store_true")
    args = parser.parse_args()
    if args.compose:
        container()
    else:
        native(args.archive)
