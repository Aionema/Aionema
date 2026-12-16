"""Public arithmetic cases. Never sample any training, calibration or live rows."""

import copy
import math

import torch

from .model import WIDTHS, choose, decode, scoped, tensors
from .objectives import reorder


def unit(seed):
    values = [((k + seed) * 67 % 521) - 260 for k in range(384)]
    norm = math.sqrt(sum(x * x for x in values))
    return [v / norm for v in values]


def inputs(n, width, pattern=63, phase=1):
    q = unit(3)
    v = [unit(i + 5) if i < n else [0.0] * 384 for i in range(width)]
    f = [[1.0 / (1 + i) if k < 7 and i < n else 0.0 for k in range(24)] for i in range(width)]
    state = [(((k + 1) * 101 * phase) % 255 - 127) / 256 for k in range(1424)]
    start = 0
    for bit, length in enumerate(WIDTHS):
        if not (pattern & (1 << bit)):
            state[start : start + length] = [0.0] * length
        start += length
    rel = [[[0.0] * 32 for _ in range(width)] for _ in range(width)]
    exclude = [[False] * width for _ in range(width)]
    for i in range(n):
        for j in range(n):
            r = rel[i][j]
            r[0] = float(i == j)
            r[1] = float(i // 3 == j // 3)
            r[6], r[7] = float((i, j) == (1, 0)), float((i, j) == (0, 1))
            r[10] = float(i >= 3 and j >= 3 and (i // 6 == j // 6))
            r[12] = math.copysign(math.log1p(abs(i - j)) / math.log1p(3650), i - j)
            r[14] = max(-1.0, min(1.0, sum(x * y for x, y in zip(v[i], v[j], strict=False))))
            r[15] = float(i == j or {i, j} == {0, 1})
            for k in (0, 1, 6, 7, 10, 12, 14, 15):
                r[k + 16] = 1.0
            exclude[i][j] = r[15] > 0.0
    return {
        "q": q,
        "v": v,
        "f": f,
        "rel": rel,
        "state": state,
        "pattern": pattern,
        "person_ok": bool(pattern),
        "state_mask": [bool(pattern & (1 << k)) for k in range(6)],
        "known": [[i < n and k != 23 for k in range(24)] for i in range(width)],
        "valid": [i < n for i in range(width)],
        "exclude": exclude,
        "visible": [[max(i, j) < n for j in range(width)] for i in range(width)],
        "cost": [4 + i if i < n else 0 for i in range(width)],
        "budget": [4, 40],
        "cap": [0.2 if 2 <= i < n else 0.0 for i in range(width)],
        "tie": [i if i < n else 1000 for i in range(width)],
        "entities": [[i < n and i % 7 == k for k in range(64)] for i in range(width)],
        "past": [
            [((k + i) * phase % 32 - 16) / 32 for k in range(8)] + [1.0]
            if i < n and i % 2 and pattern == 63
            else [0.0] * 9
            for i in range(width)
        ],
    }


def cases(patterns=()):
    # Keep one full-state control, and exercise each supported missing-token
    # pattern explicitly. An ordinary synthetic trajectory has no identity.
    original = inputs(5, 8)
    perm = {"input": copy.deepcopy(original), "candidate_ids": list("abcde")}
    reorder(perm, [3, 4, 2, 1, 0])
    masked, budget = inputs(8, 8), inputs(32, 32)
    masked["visible"] = [[False] * 8 for _ in range(8)]
    budget["budget"] = [4, 1]
    return {
        "single_state": inputs(1, 1, 1),
        "original": original,
        "paired": inputs(5, 8, phase=3),
        "permuted": perm["input"],
        "unpadded": inputs(5, 5),
        "masked": masked,
        "disabled": inputs(16, 16, 0),
        "budget": budget,
        "full": inputs(64, 64),
        **{f"pattern_{p}": inputs(5, 5, p) for p in sorted(({55} | set(patterns)) - {63})},
    }


@torch.inference_mode()
def golden(model, cal):
    result = [{"K": 0, "case": "empty", "delta": [], "selected": []}]
    raw = cases(cal["patterns"])
    for name, row in raw.items():
        a = tensors([row])
        layers = {}
        h, logits = model(a, layers)
        selected, _, steps = decode(model, a, h, logits, cal)
        result.append(
            {
                "case": name,
                "K": sum(row["valid"]),
                "padding_width": len(row["valid"]),
                "input": row,
                "H": h[0].tolist(),
                "logits": logits[0].tolist(),
                "sigmoid": logits[0].sigmoid().tolist(),
                "delta": steps[0]["delta"][0].tolist(),
                "selected": selected[0].tolist(),
                "layers": {k: v[0].tolist() for k, v in layers.items()},
                "steps": [{k: v[0].tolist() for k, v in step.items()} for step in steps],
            }
        )
    a = tensors([raw["unpadded"]] * 2)
    base = torch.tensor([[0.1, 0.15, 0.87, 0.91, 0.9], [0.1, 0.15, 0.87, 0.35, 0.9]])
    stop = torch.tensor([0.3, 0.3])
    legal = torch.ones_like(base, dtype=torch.bool)
    legal[1, 4] = False
    potential = torch.tensor([[0.0, 0.0, 0.19, -0.12, -0.04]] * 2)
    margin = cal["empty_margin"]
    scores, delta, mask = scoped(a, base, stop + margin, legal, potential)
    winner = choose(scores.masked_fill(~mask, -torch.inf), a["tie"], stop + margin)
    scope = {
        "input_case": "unpadded",
        "empty_margin": margin,
        "base": base.tolist(),
        "stop": stop.tolist(),
        "legal": legal.tolist(),
        "potential": potential.tolist(),
        "choice": winner.tolist(),
        "applied": delta.tolist(),
        "decision_mask": mask.tolist(),
    }
    ties = {
        "scores": [[0.75, 0.75], [0.5, 0.5]],
        "stop": [0.5, 0.5],
        "key_order": [[1, 0]] * 2,
        "choice": [1, -1],
    }
    return {"atol": 1e-5, "rtol": 1e-4, "cases": result, "scope_operator": scope, "ties": ties}
