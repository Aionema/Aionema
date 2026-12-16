"""Stage D. Fit held-out scalars and verify the release policy on calibration only."""

from collections import Counter, defaultdict

import torch
import torch.nn.functional as F

from .model import HEADS, decode
from .objectives import prepare, teacher


def neutral():
    return {
        "temperatures": {k: 1.0 for k in (*HEADS, "pick", "stop")},
        "patterns": [],
        "personal_scale": 0.0,
        "empty_margin": 0.0,
        "mention_threshold": 0.5,
    }


def contrast(p, swap, active, order=None):
    """Count complete reversals by pair, requiring both histories to agree."""
    for b, other, pairs in swap:
        if not (active[b] and active[other]):
            continue

        def above(row, i, j):
            idx = [x for x in row if x == i or x == j]
            return bool(idx) and idx[0] == i

        correct = all(p[b][i] > p[b][j] and p[other][v] > p[other][u] for i, j, u, v in pairs)
        delivered = order is not None and all(
            above(order[b], i, j) and above(order[other], v, u) for i, j, u, v in pairs
        )
        yield b, other, correct, delivered


def fit_head(samples):
    if not samples:
        return 1.0, {"high": 0, "low": 0, "total": 0}, 0.5
    x, y, w = (torch.cat(z).float() for z in zip(*samples, strict=False))
    counts = {"high": int((y > 0.5).sum()), "low": int((y < 0.5).sum()), "total": y.numel()}
    if not min(counts.values()):
        return 1.0, counts, 0.5

    def loss(t):
        return float(F.binary_cross_entropy_with_logits(x / t, y, weight=w))

    t = min((2 ** (j / 10) for j in range(-20, 21)), key=lambda t: (loss(t), abs(1.0 - t)))
    prob = (x / t).sigmoid()

    def balanced(threshold):
        correct = (prob > threshold) == (y > 0.5)
        return sum(float((correct[k] * w[k]).sum() / w[k].sum()) for k in (y < 0.5, y > 0.5))

    cut = max((i / 20 for i in range(1, 20)), key=lambda u: (balanced(u), -abs(u - 0.5)))
    return t, counts, cut


def rates(counts):
    return {name: counts[name] / max(1, total) for name, total in denominators(counts).items()}


def denominators(counts):
    return {
        key: counts["n_" + key] for key in ("positive_exact", "multi_exact", "set_exact", "stop_on_empty")
    }


def tally(counts, picked, goals):
    for selection, options in zip(picked, goals, strict=False):
        if not options:
            continue
        chosen = frozenset(i for i, selected in enumerate(selection) if selected)
        names = ["set_exact", "stop_on_empty" if frozenset() in options else "positive_exact"]
        if min(map(len, options)) >= 2:
            names.append("multi_exact")
        for key in names:
            counts["n_" + key] += 1
            counts[key] += chosen in options


@torch.inference_mode()
def calibrate(net, data, config, device):
    net.eval()
    batches = data.batches("calibration", config["batch_sizes"])
    minimum = config["min_calibration"]
    samples = defaultdict(list)
    patterns = defaultdict(Counter)
    scope = {k: Counter() for k in ("buckets", "languages", "sources")}

    def record(head, x, y, w):
        valid = w > 0
        if valid.any():
            samples[head].append(tuple(t[valid].detach().cpu() for t in (x, y, w)))

    def capture(pick, stop, legal, targets):
        used = targets.sum(1) > 0
        record("pick", pick, (targets[:, :-1] > 0).float(), (legal & used[:, None]).float())
        record("stop", stop, targets[:, -1], used.float())

    for refs in batches:
        rows, a, y, weights, goals, swap = prepare(refs, device)
        h, logits = net(a)
        active = a["person_ok"] & (a["state_mask"].long().sum(1) >= 2)
        for row in rows:
            scope["buckets"][str(len(row["input"]["valid"]))] += 1
            scope["languages"][row["language"]] += 1
            # Keep raw source identifiers local.
            scope["sources"]["authorized"] += 1
        for j, key in enumerate(HEADS):
            w = weights[..., j]
            if j == 3:
                w = w * active[:, None]
            record(key, logits[..., j], y[..., j], w)
        teacher(net, a, h, logits, goals, capture=capture)
        for b, other, correct, _ in contrast(logits[..., 3].tolist(), swap, active.tolist()):
            left, right = (rows[i]["input"]["pattern"] for i in (b, other))
            if left == right:
                patterns[str(left)].update(pairs=1, correct=int(correct))
    cal = neutral()
    counts, supported = {}, {}
    for key in cal["temperatures"]:
        t, stats, threshold = fit_head(samples[key])
        counts[key] = stats
        supported[key] = min(stats["high"], stats["low"]) >= minimum
        cal["temperatures"][key] = t
        if key == "m":
            cal["mention_threshold"] = threshold
    cal["patterns"] = sorted(
        int(k) for k, s in patterns.items() if s["pairs"] >= minimum and 2 * s["correct"] > s["pairs"]
    )
    # Hold all logits fixed. Choose a margin without personalization first.
    grid = {(margin, scale): Counter() for margin in (0.0, 0.025, 0.05, 0.1) for scale in (0.0, 0.5, 1.0)}
    for refs in batches:
        rows, a, _, _, goals, swap = prepare(refs, device)
        h, logits = net(a)
        p = logits[..., 3].tolist()
        active = [r["input"]["pattern"] in cal["patterns"] and r["input"]["person_ok"] for r in rows]
        for (margin, scale), metrics in grid.items():
            settings = dict(cal, empty_margin=margin, personal_scale=scale)
            selected, order, _ = decode(net, a, h, logits, settings)
            tally(metrics, selected.tolist(), goals)
            for _, _, correct, delivered in contrast(p, swap, active, order.tolist()):
                metrics.update(pairs=1, correct=int(correct), delivered=int(delivered))
    margin = max((m for m, s in grid if not s), key=lambda m: (rates(grid[m, 0.0])["set_exact"], -m))
    base = grid[margin, 0.0]
    eligible = [
        s for m, s in grid if m == margin and all(grid[m, s][k] >= base[k] for k in denominators(base))
    ]
    scale = max(eligible, key=lambda s: (grid[margin, s]["delivered"], grid[margin, s]["set_exact"], -s))
    best = grid[margin, scale]
    supported.update(
        mention_threshold=supported["m"],
        selection=min(denominators(best).values()) >= minimum,
        empty_margin=base["n_stop_on_empty"] >= minimum,
        personal_scope=bool(cal["patterns"]),
        paired_reversal=best["pairs"] >= minimum and 2 * best["correct"] > best["pairs"],
        paired_delivery=best["pairs"] >= minimum and 2 * best["delivered"] > best["pairs"],
        personal_scale=scale > 0,
    )
    declined = sorted(k for k, ok in supported.items() if not ok)
    cal.update(
        version=4,
        calibrated=not declined,
        observation_only=bool(declined),
        split="calibration",
        decision="mention > threshold, candidate > STOP",
        personal_scope="mutual-same-goal-v1",
        personal_status="disabled" if declined else "enabled",
        patterns=[] if declined else cal["patterns"],
        personal_scale=0.0 if declined else scale,
        empty_margin=margin,
        supported=supported,
        counts=counts,
        scope_evidence=patterns,
        scope=scope,
        reversal={
            "pairs": best["pairs"],
            "correct": best["correct"],
            "delivered_pairs": best["pairs"],
            "delivered_correct": best["delivered"],
            "minimum_pairs": minimum,
        },
        policy_check={"declined": declined, "groups": denominators(best), "released": rates(best)},
    )
    return handoff_profile(cal)


def handoff_profile(cal):
    """Preserve measured support while removing every unsupported decision setting."""
    if cal["observation_only"]:
        return dict(cal, **dict(neutral(), mention_threshold=1.0))
    return cal
