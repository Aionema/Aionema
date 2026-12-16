"""Publish a data-only ZIP32 archive after verification on synthetic inputs."""

import io
import os
import struct
import zipfile
from datetime import datetime, timezone

import torch

from . import fixtures, graph
from .model import HEADS, WIDTHS
from .protocol import digest, encode, require

LIMITS = {
    "manifest.json": 4 << 10,
    "features.json": 16 << 10,
    "model.json": 128 << 10,
    "calibration.json": 64 << 10,
    "training_config.json": 256 << 10,
    "ranker.onnx": 19 << 20,
    "ranker.safetensors": 17 << 20,
    "golden.json": 24 << 20,
}
POLICY = {
    "version": 4,
    "personal_scope": "mutual-same-goal-v1",
    "requires_policy_support": True,
    "anchor": "stable highest legal score without personal delta, strictly above STOP",
    "eligible": "positive caps and both unadjusted scores above current STOP boundary",
    "fallback": "retain base scores if no eligible peers, no nonzero offsets or no adjusted peer beats STOP",
    "golden_delta": "per step, top-level delta is the first step",
    "peers": "bidirectional visible known same_goal (10,26), no exclusions or known dependencies (4..9)",
    "selection": "rank only the winning peer group on this step, then recompute all legal items",
}


def weights(net):
    """Flat, sorted F32 tensor names, contiguous offsets and no executable metadata."""
    state = net.state_dict()
    require(len(state) == 114 and sum(v.numel() for v in state.values()) == 4152158, "weight count")
    entries, header, payload = {}, {}, bytearray()
    for name in sorted(state):
        t = state[name].detach().cpu().contiguous()
        require(t.dtype == torch.float32 and torch.isfinite(t).all(), "invalid export tensor")
        start = len(payload)
        payload.extend(t.numpy().astype("<f4", copy=False).tobytes())
        entries[name] = {"dtype": "F32", "shape": list(t.shape)}
        header[name] = dict(entries[name], data_offsets=[start, len(payload)])
    raw = encode(header).rstrip()
    raw += b" " * (-len(raw) % 8)
    return entries, struct.pack("<Q", len(raw)) + raw + payload


def metadata(parts, tensors, revision, dropout, inputs, outputs):
    onnx = {
        "file": "ranker.onnx",
        "external_data": False,
        "precision": "FP32",
        "opset": 18,
        "sha256": digest(parts["ranker.onnx"]),
        "features_sha256": digest(parts["features.json"]),
        "calibration_sha256": digest(parts["calibration.json"]),
        "inputs": inputs,
        "outputs": outputs,
        "order_contract": "Do not re-rank, reapply temperatures or add a second personal delta.",
    }
    return {
        "model_schema": "aionema-memory-ranker-4m-v1",
        "feature_schema": "aionema-memory-set-features-v1",
        "plan": "Beta.MemoryRanker4M",
        "revision": revision,
        "onnx": onnx,
        "selection_policy": POLICY,
        "weights_sha256": digest(parts["ranker.safetensors"]),
        "tensors": tensors,
        "candidate_width": 1584,
        "relation_width": 32,
        "state_widths": WIDTHS,
        "past_width": 9,
        "d_model": 256,
        "heads": 8,
        "set_layers": 3,
        "ffn": 768,
        "cross_layers": 2,
        "relation_hidden": 64,
        "max_candidates": 64,
        "max_picks": 16,
        "activation": "silu",
        "layer_norm_eps": 1e-5,
        "dropout": dropout,
        "output_heads": HEADS,
        "trainable_parameters": 4152158,
        "export_tensors": 114,
        "export_dtype": "F32",
        "attention": {
            "layout": "separate q,k,v,o [out,in]",
            "head_width": 32,
            "empty_row": "zero",
            "bias_order": "layer,head,receiver,observed",
        },
        "caps": {
            "autobiography": 0.4,
            "commitment": 0.0,
            "episode": 0.2,
            "exact": 0.0,
            "implicit": 0.3,
            "knowledge": 0.05,
            "reflection": 0.4,
            "time": 0.0,
        },
        "operations": [
            "input: (linear,layernorm,silu) x2",
            "relation: linear,silu,linear",
            "3x pre-LN residual attention then pre-LN residual FFN",
            "final_norm",
            "base",
            "state projections, past projection",
            "read_set",
            "read_person",
            "personal",
            "pick,stop with shared cached representations",
        ],
    }


def archive(root, revision, parts, *, observation):
    parts["manifest.json"] = encode({k: {"bytes": len(v), "sha256": digest(v)} for k, v in parts.items()})
    require(
        set(parts) == set(LIMITS)
        and all(0 < len(v) <= LIMITS[k] for k, v in parts.items())
        and sum(map(len, parts.values())) <= 64 << 20,
        "invalid member names or extents",
    )
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", allowZip64=False) as out:
        for name, blob in parts.items():
            entry = zipfile.ZipInfo(name)
            entry.create_system = 3
            entry.external_attr = 0o100600 << 16
            out.writestr(entry, blob, compress_type=zipfile.ZIP_DEFLATED)
    payload = buf.getvalue()
    require(len(payload) <= 64 << 20, "oversized archive")
    mode = "observation" if observation else "active"
    path = root / f"Aionema-MemoryRanker4M-{revision}-{mode}-ONNX-FP32.zip"
    checksum = digest(payload)
    with path.with_suffix(".partial").open("xb") as file:
        file.write(payload)
        file.flush()
        os.fsync(file.fileno())
    require(not path.exists(), "existing archive")
    path.with_suffix(".partial").rename(path)
    with path.with_suffix(".zip.sha256").open("x", encoding="ascii") as output:
        output.write(f"{checksum}  {path.name}\n")
    return {
        "status": "observation_only" if observation else "pending_native_verification",
        "file": path.name,
        "sha256": checksum,
    }


def export(root, net, data, cal, info):
    import onnx

    from .runtime import verify

    observation = cal["observation_only"]
    require(
        cal["version"] == 4
        and info["executed_stages"] == "ABCD"
        and observation is (not cal["calibrated"])
        and observation is (not all(cal["supported"].values()))
        and observation is bool(cal["policy_check"]["declined"]),
        "inconsistent calibration profile",
    )
    if observation:
        require(
            cal["personal_status"] == "disabled"
            and cal["patterns"] == []
            and cal["personal_scale"] == cal["empty_margin"] == 0
            and cal["mention_threshold"] == 1.0
            and all(v == 1.0 for v in cal["temperatures"].values()),
            "observation profile must be neutral",
        )
    torch.set_num_threads(1)
    stamp = datetime.now(timezone.utc).strftime("%Y%m%d-%H%M%S-%f")
    revision = stamp + "-v4"
    net.eval()
    entries, raw = weights(net)
    golden = fixtures.golden(net, cal)
    fresh = graph.export(net, cal)
    onnx.checker.check_model(fresh)
    inputs, outputs = verify(fresh, golden, cal)
    require(
        tuple(t["name"] for t in inputs) == graph.FIELDS
        and tuple(t["name"] for t in outputs) == graph.OUTPUTS,
        "unexpected graph I/O",
    )
    train = dict(
        info,
        weights_sha256=digest(raw),
        exported_precision="float32",
        training_run=stamp,
        local_use={
            "scope": "local_observation_only" if observation else "local_opt_in",
            "native_parity_verified": False,
        },
    )
    parts = {
        "ranker.safetensors": raw,
        "ranker.onnx": fresh,
        "features.json": data.feature_bytes,
        "training_config.json": encode(train),
        "calibration.json": encode(cal),
        "golden.json": encode(golden),
    }
    parts["model.json"] = encode(
        metadata(parts, entries, revision, info["config"]["dropout"], inputs, outputs)
    )
    return archive(root, revision, parts, observation=observation)
