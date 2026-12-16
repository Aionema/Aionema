"""Read only authorized, digest-pinned, text-free workstation shards."""

import hashlib
import json
import math
import random
import re
from collections import Counter, defaultdict
from dataclasses import dataclass
from pathlib import Path

FEATURES = [
    "exact",
    "bm25",
    "dense",
    "episode",
    "graph",
    "time",
    "multimodal",
    "same_target",
    "same_topic",
    "quoted_ancestor",
    "time_match",
    "participated",
    "shared",
    "open_goal",
    "commitment",
    "latest_revision",
    "direct_evidence",
    "conflict",
    "support",
    "recency",
    "importance",
    "accessibility",
    "explicit",
    "original",
]
RELATIONS = [
    "self",
    "same_episode",
    "same_subject",
    "same_fact",
    "supports",
    "refutes",
    "revises",
    "revised_by",
    "causes",
    "caused_by",
    "same_goal",
    "quotes",
    "time_gap",
    "path",
    "cosine",
    "evidence_jaccard",
]
STATES = ["fast", "affect", "slow", "identity", "readout", "affect_change"]
HASHES = [
    "e5",
    "ethos",
    "ethos_config",
    "extractor",
    "labels",
    "projection",
    "relation_dictionary",
    "sources",
    "split",
    "tokenizer",
]
BUCKETS = (8, 16, 32, 64)
SPLITS = ("train", "dev", "calibration")
LINE_LIMIT = 12 << 20


def require(condition, message):
    if not condition:
        raise ValueError(message)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def encode(obj):
    return (json.dumps(obj, sort_keys=True, allow_nan=False, separators=(",", ":")) + "\n").encode()


def parse(data):
    def unique(pairs):
        obj = dict(pairs)
        require(len(obj) == len(pairs), "duplicate JSON key")
        return obj

    def invalid(_):
        raise ValueError("nonfinite JSON")

    return json.loads(data, object_pairs_hook=unique, parse_constant=invalid)


def regular(path):
    require(not path.is_symlink() and path.is_file(), "expected a regular file")
    return path


def small(path):
    require(regular(path).stat().st_size <= 1 << 20, "oversized metadata")
    return path.read_bytes()


def keys(obj, names):
    require(isinstance(obj, dict) and set(obj) == set(names.split()), "unexpected schema fields")


def token(key):
    return isinstance(key, str) and 0 < len(key) <= 512 and key == key.strip() and key.isprintable()


def number(x):
    return type(x) in (float, int) and math.isfinite(x) and abs(x) <= 3.4028234e38


def vector(row, n, predicate=number):
    require(
        type(row) is list and len(row) == n and all(predicate(v) for v in row), "invalid feature vector"
    )


def check_input(a, width, n):
    keys(
        a,
        "q v f known valid rel visible state state_mask past person_ok pattern cost budget cap tie entities exclude",
    )

    def boolean(v):
        return type(v) is bool

    def natural(v):
        return type(v) is int and 0 <= v < 2**31

    def unit(row):
        return abs(math.sqrt(sum(x * x for x in row)) - 1.0) < 1e-3

    vector(a["q"], 384)
    vector(a["state"], 1424)
    vector(a["state_mask"], 6, boolean)
    vector(a["budget"], 2, natural)
    vector(a["cost"], width, natural)
    vector(a["tie"], width, natural)
    vector(a["cap"], width, lambda x: number(x) and 0 <= x <= 0.4)
    vector(a["valid"], width, boolean)
    require(
        a["valid"] == [i < n for i in range(width)] and unit(a["q"]) and a["budget"][0] <= 16,
        "invalid query, budget or padding",
    )
    require(
        boolean(a["person_ok"])
        and natural(a["pattern"])
        and a["pattern"] == sum(int(v) << i for i, v in enumerate(a["state_mask"])),
        "invalid state mask",
    )
    offset = 0
    for use, size in zip(a["state_mask"], (384, 128, 320, 192, 384, 16), strict=False):
        require(use or not any(a["state"][offset : offset + size]), "data in hidden state")
        offset += size
    require(len(set(a["tie"][:n])) == n and all(x < 2**24 for x in a["tie"][:n]), "tie rank collision")
    for field in ("v", "f", "known", "rel", "visible", "past", "entities", "exclude"):
        vector(a[field], width, lambda row: type(row) is list)
    for i in range(width):
        for name, length in (("visible", width), ("exclude", width), ("known", 24), ("entities", 64)):
            vector(a[name][i], length, boolean)
        vector(a["v"][i], 384)
        vector(a["f"][i], 24, lambda x: number(x) and 0 <= x <= 1)
        vector(a["past"][i], 9)
        require(
            all(k or not f for f, k in zip(a["f"][i], a["known"][i], strict=False)),
            "unknown feature has value",
        )
        require(a["past"][i][8] == 1 or not any(a["past"][i]), "unmasked past affect")
        if i < n:
            require(unit(a["v"][i]) and a["cost"][i] > 0, "missing candidate data")
        else:
            require(
                not (
                    a["cost"][i]
                    or a["cap"][i]
                    or any(any(a[k][i]) for k in ("v", "known", "past", "entities"))
                ),
                "nonempty padding",
            )
        require(len(a["rel"][i]) == width, "invalid relation matrix")
        for j, r in enumerate(a["rel"][i]):
            vector(r, 32)
            require(
                all(
                    ((-1 if k in (12, 14) else 0) <= r[k] <= 1)
                    and (r[16 + k] == 1 or r[16 + k] == r[k] == 0)
                    for k in range(16)
                ),
                "invalid relation",
            )
            if max(i, j) >= n:
                require(not (any(r) or a["visible"][i][j] or a["exclude"][i][j]), "padded relation")


def check_row(row, split, width):
    keys(row, "group_id family_id source_id split language purpose pair_id candidate_ids input supervision")
    require(
        row["split"] == split
        and all(token(row[k]) for k in ("group_id", "family_id", "source_id", "purpose", "language")),
        "invalid group",
    )
    require(row["pair_id"] is None or token(row["pair_id"]), "invalid pair")
    ids = row["candidate_ids"]
    require(
        type(ids) is list and 1 <= len(ids) <= width and all(map(token, ids)) and len(set(ids)) == len(ids),
        "invalid candidate keys",
    )
    check_input(row["input"], width, len(ids))
    s = row["supervision"]
    keys(s, "labels slots acceptable duplicates counterevidence requires outcome origin")
    require(
        s["outcome"] in ("answerable", "miss", "unknown", "no_recall")
        and token(s["origin"])
        and (s["outcome"] == "answerable") == bool(s["slots"] or s["acceptable"]),
        "invalid outcome",
    )
    for key, label in s["labels"].items():
        keys(label, "r u m p weights origins")
        require(key in ids and len(label["origins"]) == len(label["weights"]) == 4, "unbound label")
        for head, w, origin in zip("rump", label["weights"], label["origins"], strict=False):
            y = label[head]
            require(
                number(w)
                and (
                    (y is None and w == 0 and origin is None)
                    or (number(y) and y in (0, 0.5, 1) and 0 < w <= 1 and token(origin))
                ),
                "invalid or imputed supervision",
            )
    for name in ("slots", "acceptable", "duplicates", "counterevidence", "requires"):
        for group in s[name]:
            require(
                type(group) is list
                and group
                and set(group) <= set(ids)
                and len(set(group)) == len(group)
                and (name != "requires" or len(group) == 2),
                "unbound evidence group",
            )


@dataclass(frozen=True)
class Ref:
    path: Path
    offset: int
    sha: str
    width: int
    personal: bool

    def read(self):
        with regular(self.path).open("rb") as f:
            f.seek(self.offset)
            raw = f.readline(LINE_LIMIT + 1)
        require(digest(raw) == self.sha, "shard changed after audit")
        return parse(raw)


def proof_key(line, row):
    """Match the exporter's compact f32 JSON without rounding it through f64."""
    state = re.search(rb'"state":(\[[^]]*\])', line)
    mask = re.search(rb'"state_mask":(\[[^]]*\])', line)
    start = line.find(b'"v":[[')
    require(state and mask and start != -1, "expected compact native arrays")
    state_hash = digest(b"[" + mask[1] + b"," + state[1] + b"]")
    pos = start + 5
    vectors = []
    for key in row["candidate_ids"]:
        end = line.index(b"]", pos) + 1
        vectors.append([key, digest(line[pos:end])])
        pos = end + 1
    return digest(
        encode(
            [row["purpose"], row["supervision"]["outcome"], row["input"]["state_mask"], state_hash, vectors]
        )
    )


def verify_evidence(root, manifest, features, expected, own):
    side = manifest["evidence"]
    require(
        side["file"] == "evidence.jsonl"
        and manifest["source_manifest_sha256"] == features["hashes"]["sources"]
        and manifest["feature_schema"] == features["schema"]
        and manifest["state_schema"] == "aionema-personality-signals-v1",
        "invalid provenance metadata",
    )
    path = regular(root / side["file"])
    require(
        side["rows"] == len(expected) and side["bytes"] == path.stat().st_size, "evidence size mismatch"
    )
    sha = hashlib.sha256()
    with path.open("rb") as stream:
        for line in iter(lambda: stream.readline(LINE_LIMIT + 1), b""):
            require(len(line) <= LINE_LIMIT, "evidence row exceeds limit")
            sha.update(line)
            proof = parse(line)
            group = proof["group_id"]
            require(group in expected, "missing or repeated evidence key")
            split, key = expected.pop(group)
            vectors = [[c["id"], c["vector_sha256"]] for c in proof["candidates"]]
            require(
                key
                == digest(
                    encode(
                        [
                            proof["purpose"],
                            proof["outcome"],
                            proof["state_mask"],
                            proof["state_sha256"],
                            vectors,
                        ]
                    )
                ),
                "evidence or state digest mismatch",
            )
            status = proof["status"]
            bits = sum(1 << i for i, v in enumerate(proof["state_mask"]) if v)
            require(
                (status == "ordinary_synthetic" and bits == 55 and proof["clock"] == "synthetic_ms")
                or (status == "unavailable" and bits == 0 and proof["clock"] == "ordinal"),
                "unverified state provenance",
            )
            scope = proof["scope"]
            require(
                token(scope)
                and proof["query_ref"].startswith(scope + "/")
                and re.fullmatch("[0-9a-f]{64}", proof["prefix_sha256"]),
                "missing evidence origin",
            )
            own(("scope", scope), split)
            own(("query", proof["query_ref"]), split)
            own(("prefix", proof["prefix_sha256"]), split)
            for candidate in proof["candidates"]:
                require(
                    candidate["evidence_refs"] and candidate["revision"] > 0, "missing candidate provenance"
                )
                for ref in candidate["evidence_refs"]:
                    require(ref.startswith(scope + "/"), "wrong source scope")
                    own(("source", ref), split)
    require(not expected and sha.hexdigest() == side["sha256"], "missing or changed evidence")


class Data:
    def __init__(self, path):
        root = Path(path)
        require(root.is_dir() and not root.is_symlink(), "invalid data root")
        raw = small(root / "manifest.json")
        self.sha = digest(raw)
        self.feature_bytes = small(root / "features.json")
        self.features = f = parse(self.feature_bytes)
        keys(f, "schema features relations states hashes manifest_sha256")
        require(
            f["manifest_sha256"] == self.sha
            and f["schema"] == "aionema-memory-set-features-v1"
            and f["features"] == FEATURES
            and f["relations"] == RELATIONS
            and f["states"] == STATES
            and set(f["hashes"]) == set(HASHES)
            and all(re.fullmatch("[0-9a-f]{64}", x) for x in f["hashes"].values()),
            "invalid feature contract",
        )
        manifest = parse(raw)
        require(manifest["schema"] == "aionema-memory-set-data-v1", "unknown data schema")
        require("evidence" in manifest, "missing evidence manifest")
        proofs, files, pairs, ownership = {}, set(), {}, {}
        self.stats = Counter()
        self.patterns = {split: Counter() for split in SPLITS}
        self.labels = {split: {head: Counter(low=0, mid=0, high=0) for head in "rump"} for split in SPLITS}
        self.blocks = defaultdict(list)

        def own(k, split):
            require(ownership.setdefault(k, split) == split, "cross-split leakage")

        for item in manifest["shards"]:
            name = item["file"]
            match = re.fullmatch(r"bucket-(8|16|32|64)-(train|dev|calibration)\.jsonl", name)
            require(match and name not in files, "invalid or repeated shard")
            files.add(name)
            width, split = int(match[1]), match[2]
            path = regular(root / name)
            require(0 < item["bytes"] == path.stat().st_size, "shard size mismatch")
            sha = hashlib.sha256()
            count = 0
            with path.open("rb") as stream:
                while True:
                    pos = stream.tell()
                    line = stream.readline(LINE_LIMIT + 1)
                    if not line:
                        break
                    require(len(line) <= LINE_LIMIT, "row exceeds limit")
                    sha.update(line)
                    row = parse(line)
                    check_row(row, split, width)
                    count += 1
                    self.stats[split] += 1
                    self.stats[row["supervision"]["outcome"]] += 1
                    require(row["group_id"] not in proofs, "duplicate group")
                    proofs[row["group_id"]] = (split, proof_key(line, row))
                    self.patterns[split][str(row["input"]["pattern"])] += 1
                    for label in row["supervision"]["labels"].values():
                        for head in "rump":
                            if label[head] is not None:
                                self.labels[split][head][("low", "mid", "high")[int(label[head] * 2)]] += 1
                    own(("family", row["family_id"]), split)
                    for key in row["candidate_ids"]:
                        own(("event", key), split)
                    a = row["input"]
                    # Check query + candidate multiset independently of ordering.
                    vectors = sorted(digest(encode(v)) for v in a["v"][: len(row["candidate_ids"])])
                    own(("content", digest(encode([a["q"], vectors]))), split)
                    personal = (
                        a["person_ok"]
                        and sum(a["state_mask"]) >= 2
                        and any(y["p"] is not None for y in row["supervision"]["labels"].values())
                    )
                    ref = Ref(path, pos, digest(line), width, personal)
                    block = self.blocks[split, width]
                    pair = row["pair_id"]
                    if pair is None:
                        block.append([ref])
                    else:
                        own(("pair", pair), split)
                        signature = (
                            row["family_id"],
                            width,
                            digest(
                                encode([a["q"], sorted(zip(row["candidate_ids"], a["v"], strict=False))])
                            ),
                        )
                        if pair not in pairs:
                            unit = [ref]
                            pairs[pair] = (signature, unit)
                            block.append(unit)
                        else:
                            signature_a, unit = pairs[pair]
                            require(signature == signature_a and len(unit) == 1, "invalid pair membership")
                            unit.append(ref)
            require(
                sha.hexdigest() == item["sha256"] and count == item["rows"],
                "shard checksum or count mismatch",
            )
        require(
            files and all(len(unit) == 2 for _, unit in pairs.values()), "unpaired group or empty directory"
        )

        verify_evidence(root, manifest, f, proofs, own)

    def batches(self, split, sizes, seed=None, stage="A"):
        require(split in SPLITS, "sealed split is not available")
        rng = random.Random(seed)
        batches = []
        for width, size in zip(BUCKETS, sizes, strict=False):
            units = [u for u in self.blocks[split, width] if stage != "C" or any(r.personal for r in u)]
            if seed is not None:
                rng.shuffle(units)
            chunk = []
            for unit in units:
                if len(chunk) + len(unit) > size:
                    batches.append(chunk)
                    chunk = []
                chunk.extend(unit)
            if chunk:
                batches.append(chunk)
        if seed is not None:
            rng.shuffle(batches)
        return batches
