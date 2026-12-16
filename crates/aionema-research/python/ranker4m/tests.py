"""Small offline protocol tests. No training, checkpoints or live data."""

import copy
import tempfile
import unittest
from pathlib import Path

from .calibrate import handoff_profile
from .fixtures import cases, inputs
from .objectives import prepare, reorder, targets
from .protocol import (
    FEATURES,
    HASHES,
    RELATIONS,
    STATES,
    Data,
    check_input,
    check_row,
    digest,
    encode,
)


def example(branch):
    candidate_ids = ["A", "B", "C", "D", "E"]
    labels = {
        key: {
            "r": 1.0,
            "u": 1.0,
            "m": None,
            "p": float((key == "D") == (branch == 0)),
            "weights": [1.0, 1.0, 0.0, 0.5],
            "origins": ["direct", "direct", None, "goal"],
        }
        for key in ["D", "E"]
    }
    return {
        "group_id": f"example-{branch}",
        "family_id": "family",
        "source_id": "original",
        "split": "train",
        "language": "en",
        "purpose": "explicit",
        "pair_id": "pair",
        "candidate_ids": candidate_ids,
        "input": inputs(5, 8, pattern=55, phase=branch + 1),
        "supervision": {
            "outcome": "answerable",
            "origin": "synthetic_world",
            "labels": labels,
            "slots": [["D", "E"], ["C"]],
            "acceptable": [["D", "C"], ["E", "C"]],
            "duplicates": [["D", "E"]],
            "requires": [],
            "counterevidence": [],
        },
    }


def write(root, partitions):
    manifest = {"schema": "aionema-memory-set-data-v1", "shards": []}
    for split, rows in partitions.items():
        name = f"bucket-8-{split}.jsonl"
        payload = b"".join(encode(r) for r in rows)
        (root / name).write_bytes(payload)
        manifest["shards"].append(
            {"file": name, "rows": len(rows), "bytes": len(payload), "sha256": digest(payload)}
        )
    side = bytearray()
    for rows in partitions.values():
        for r in rows:
            a = r["input"]
            side.extend(
                encode(
                    {
                        "group_id": r["group_id"],
                        "scope": "test",
                        "clock": "synthetic_ms",
                        "prefix_sha256": digest(encode(r["group_id"])),
                        "query_ref": "test/query",
                        "purpose": r["purpose"],
                        "outcome": r["supervision"]["outcome"],
                        "status": "ordinary_synthetic",
                        "state_mask": a["state_mask"],
                        "state_sha256": digest(encode([a["state_mask"], a["state"]]).strip()),
                        "candidates": [
                            {
                                "id": key,
                                "vector_sha256": digest(encode(a["v"][i]).strip()),
                                "revision": 1,
                                "evidence_refs": [f"test/{key}"],
                            }
                            for i, key in enumerate(r["candidate_ids"])
                        ],
                    }
                )
            )
    (root / "evidence.jsonl").write_bytes(side)
    manifest.update(
        evidence={
            "file": "evidence.jsonl",
            "sha256": digest(side),
            "bytes": len(side),
            "rows": sum(map(len, partitions.values())),
        },
        source_manifest_sha256="0" * 64,
        state_schema="aionema-personality-signals-v1",
        feature_schema="aionema-memory-set-features-v1",
    )
    raw = encode(manifest)
    (root / "manifest.json").write_bytes(raw)
    (root / "features.json").write_bytes(
        encode(
            {
                "schema": "aionema-memory-set-features-v1",
                "features": FEATURES,
                "relations": RELATIONS,
                "states": STATES,
                "manifest_sha256": digest(raw),
                "hashes": {k: "0" * 64 for k in HASHES},
            }
        )
    )


class Contracts(unittest.TestCase):
    def test_pairs_and_digests(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            write(root, {"train": [example(0), example(1)]})
            data = Data(root)
            blocks = data.batches("train", [2] * 4, 17, "C")
            self.assertEqual(len(blocks), 1)
            rows, _, _, w, goals, pairs = prepare(blocks[0], "cpu")
            self.assertEqual(len(rows), 2)
            self.assertEqual(len(goals[0]), 2)
            self.assertEqual(len(pairs), 1)
            self.assertEqual(w[..., 2].sum().item(), 0.0)
            path = root / "bucket-8-train.jsonl"
            path.write_bytes(path.read_bytes().replace(b"direct", b"weak!!"))
            with self.assertRaises(ValueError):
                blocks[0][0].read()
            with self.assertRaises(ValueError):
                Data(root)

    def test_evidence_and_pattern_audit(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            write(root, {"train": [example(0), example(1)]})
            data = Data(root)
            self.assertEqual(data.patterns["train"]["55"], 2)
            self.assertEqual(data.labels["train"]["m"]["low"], 0)
            path = root / "evidence.jsonl"
            path.write_bytes(path.read_bytes().replace(b"test/query", b"test/other"))
            with self.assertRaises(ValueError):
                Data(root)
            write(root, {"train": [example(0), example(1)]})
            path.write_bytes(path.read_bytes().replace(b"ordinary_synthetic", b"invalid_provenance"))
            with self.assertRaises(ValueError):
                Data(root)

    def test_observation_profile_cannot_enable_adjustments(self):
        cal = handoff_profile(
            {
                "observation_only": True,
                "patterns": [55],
                "mention_threshold": 0.1,
                "personal_scale": 0.2,
                "empty_margin": 0.1,
            }
        )
        self.assertEqual((cal["patterns"], cal["personal_scale"], cal["empty_margin"]), ([], 0.0, 0.0))
        self.assertEqual(cal["mention_threshold"], 1.0)
        self.assertEqual(set(cal["temperatures"].values()), {1.0})
        for row in cases([63, 55, 3]).values():
            check_input(row, len(row["valid"]), sum(row["valid"]))
        self.assertEqual(cases()["pattern_55"]["state_mask"], [True, True, True, False, True, True])

    def test_partition_leakage_and_sealed_rejected(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            row = example(0)
            row["pair_id"] = None
            dev = dict(copy.deepcopy(row), group_id="held", split="dev")
            write(root, {"train": [row], "dev": [dev]})
            with self.assertRaises(ValueError):
                Data(root)
            write(root, {"sealed": [dict(row, split="sealed")]})
            with self.assertRaises(ValueError):
                Data(root)

    def test_unknown_missing_and_no_recall(self):
        row = example(0)
        s = row["supervision"]
        s.update(acceptable=[], slots=[])
        for outcome in ("unknown", "miss", "no_recall"):
            s["outcome"] = outcome
            self.assertEqual(targets(row), {frozenset()} if outcome == "no_recall" else set())
        s["labels"]["D"]["weights"][2] = 1.0
        with self.assertRaises(ValueError):
            check_row(row, "train", 8)

    def test_permutation_and_conditions(self):
        row = example(0)
        before = copy.deepcopy(row["input"]["rel"][1][0])
        reorder(row, [2, 4, 0, 1, 3])
        self.assertEqual(row["input"]["rel"][3][2], before)
        self.assertEqual(targets(row), {frozenset([0, 1]), frozenset([0, 4])})
        row["supervision"]["requires"] = [["C", "D"]]
        self.assertEqual(targets(row), {frozenset([0, 4])})
        row["input"]["budget"] = [1, 10]
        self.assertEqual(targets(row), set())


if __name__ == "__main__":
    unittest.main()
