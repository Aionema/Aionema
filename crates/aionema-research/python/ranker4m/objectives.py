"""Group-normalized objectives. Evidence sets and labels never enter Ranker.forward."""

import itertools
import random

import torch
import torch.nn.functional as F

from .model import tensors
from .protocol import require


def reorder(row, order):
    """Shuffle valid positions; supervision stays keyed by stable event IDs."""
    a = row["input"]
    n = len(order)
    require(sorted(order) == list(range(len(row["candidate_ids"]))), "invalid permutation")
    row["candidate_ids"] = [row["candidate_ids"][i] for i in order]
    indices = order + list(range(n, len(a["valid"])))
    for key in ("v", "f", "known", "valid", "past", "cost", "cap", "tie", "entities"):
        a[key] = [a[key][i] for i in indices]
    for key in ("rel", "visible", "exclude"):
        a[key] = [[a[key][i][j] for j in indices] for i in indices]


def targets(row):
    """Return feasible final sets. Missing evidence never creates a STOP target."""
    s, a = row["supervision"], row["input"]
    if s["outcome"] == "no_recall":
        return {frozenset()}
    if s["outcome"] != "answerable":
        return set()
    ids = {key: i for i, key in enumerate(row["candidate_ids"])}
    choices = s["acceptable"]
    if not choices:
        sizes = 1
        for slot in s["slots"]:
            sizes *= len(slot)
        require(sizes <= 4096, "supply explicit acceptable sets for large products")
        choices = itertools.product(*s["slots"])
    feasible = set()
    for option in choices:
        keys = set(option)
        # Resolve transitive conditionals for slot products. Explicit sets
        # are expected to contain their dependencies already.
        if not s["acceptable"]:
            for _ in range(len(s["requires"])):
                keys.update(y for x, y in s["requires"] if x in keys)
        if any(x in keys and y not in keys for x, y in s["requires"]):
            continue
        if any(not keys.intersection(g) for g in s["slots"] + s["counterevidence"]):
            continue
        if any(len(keys.intersection(g)) > 1 for g in s["duplicates"]):
            continue
        item = frozenset(ids[k] for k in keys)
        if len(item) > a["budget"][0] or sum(a["cost"][i] for i in item) > a["budget"][1]:
            continue
        if any(a["exclude"][i][j] for i in item for j in item if i != j):
            continue
        feasible.add(item)
    return feasible


def prepare(refs, device, shuffle=False):
    rows = [ref.read() for ref in refs]
    if shuffle:
        for row in rows:
            order = list(range(len(row["candidate_ids"])))
            random.shuffle(order)
            reorder(row, order)
    a = tensors([row["input"] for row in rows], device)
    values = torch.zeros((*a["valid"].shape, 4))
    weights = torch.zeros_like(values)
    pairs = {}
    swap = []
    for b, row in enumerate(rows):
        labels = row["supervision"]["labels"]
        idx = {key: j for j, key in enumerate(row["candidate_ids"])}
        for key, label in labels.items():
            for j, head in enumerate("rump"):
                if label[head] is not None:
                    values[b, idx[key], j] = label[head]
                    weights[b, idx[key], j] = label["weights"][j]
        pair = row["pair_id"]
        if pair is not None and pair in pairs:
            other, old = pairs[pair]
            group = []
            for x, y in itertools.combinations(idx, 2):
                i, j, u, v = idx[x], idx[y], old[x], old[y]
                if not all(weights[z, k, 3] for z, k in ((b, i), (b, j), (other, u), (other, v))):
                    continue
                sign = (values[b, i, 3] - values[b, j, 3]).item()
                if sign * (values[other, u, 3] - values[other, v, 3]).item() < 0:
                    group.append((i, j, u, v) if sign > 0 else (j, i, v, u))
            if group:
                swap.append((b, other, group))
        elif pair is not None:
            pairs[pair] = b, idx
    return rows, a, values.to(device), weights.to(device), [targets(r) for r in rows], swap


def average(values, weights, dim=-1):
    return (values * weights).sum(dim) / weights.sum(dim).clamp_min(1e-8)


def ranking(logit, y, w):
    gap = y[:, :, None] - y[:, None, :]
    weight = gap.clamp_min(0) * torch.minimum(w[:, :, None], w[:, None, :])
    loss = F.softplus(logit[:, None, :] - logit[:, :, None])
    return average(loss, weight, (1, 2))


def teacher(net, a, h, logits, goals, temperature=0.2, mix=0.0, capture=None):
    """Re-score only prefixes still extendable to an acceptable set."""
    selected = torch.zeros_like(a["valid"])
    chosen = [set() for _ in goals]
    loss = torch.zeros(h.shape[0], device=h.device)
    counts = torch.zeros_like(loss)
    probs = logits[..., :2].sigmoid()
    base = 0.4 * probs[..., 0] + 0.6 * probs[..., 1]
    done = set()
    for _ in range(16):
        options = {}
        for b, sets in enumerate(goals):
            if sets and b not in done:
                options[b] = (
                    set()
                    if chosen[b] in sets
                    else set().union(*(s - chosen[b] for s in sets if chosen[b] < s))
                )
        if not options:
            break
        pick, stop, legal, repeat = net.heads(a, h, selected)
        scores = 0.6 * pick.sigmoid() + 0.4 * base - 0.1 * repeat
        scores = scores.masked_fill(~legal, -torch.inf)
        values = torch.cat((scores, stop.sigmoid()[:, None]), -1)
        logp = (values / temperature).log_softmax(-1)
        target = torch.zeros_like(logp)
        take = []
        for b, allowed in options.items():
            if allowed:
                idx = sorted(allowed)
                target[b, idx] = 1.0 / len(idx)
                choice = random.choice(idx) if mix else idx[0]
                if mix and random.random() < mix:
                    predicted = int(values[b].detach().argmax())
                    if predicted in allowed:
                        choice = predicted
                chosen[b].add(choice)
                take.append((b, choice))
            else:
                target[b, -1] = 1.0
                done.add(b)
        if capture is not None:
            capture(pick, stop, legal, target)
        valid = target.sum(1) > 0
        ce = -(logp.masked_fill(target == 0.0, 0.0) * target).sum(1)
        aux = F.binary_cross_entropy_with_logits(stop, target[:, -1], reduction="none")
        loss = loss + (ce + 0.25 * aux) * valid
        counts = counts + valid
        selected = selected.clone()
        for b, idx in take:
            selected[b, idx] = True
    return loss / counts.clamp_min(1.0)


def loss(net, batch, h, logits, stage, mix=0.0):
    rows, a, y, w, goals, swap = batch
    active = a["person_ok"] & (a["state_mask"].long().sum(1) >= 2)
    if stage == "C":
        p = logits[..., 3]
        pw = w[..., 3] * active[:, None]
        person = average(F.binary_cross_entropy_with_logits(p, y[..., 3], reduction="none"), pw)
        person = person + 0.5 * ranking(p, y[..., 3], pw)
        paired = torch.zeros_like(person)
        for b, other, pairs in swap:
            i, j, u, v = zip(*pairs, strict=False)
            left = p[b, list(i)] - p[b, list(j)]
            right = p[other, list(v)] - p[other, list(u)]
            contrast = (
                F.softplus(0.2 - left)
                + F.softplus(0.2 - right)
                + 0.1 * F.softplus((0.2 - torch.minimum(left, right)) / 0.1)
            )
            amount = contrast.mean() * (active[b] & active[other])
            paired[b] = paired[other] = amount
        return 0.5 * person + 0.25 * paired, pw.sum(1) > 0
    base = F.binary_cross_entropy_with_logits(logits[..., :3], y[..., :3], reduction="none")
    weights = w[..., :3]
    present = weights.sum(1) > 0
    total = average(average(base, weights, 1), present)
    uy, uw, u = y[..., 1], w[..., 1], logits[..., 1]
    total = total + 0.25 * ranking(u, uy, uw)
    reliable = torch.tensor(
        [r["supervision"]["outcome"] not in ("miss", "unknown") for r in rows], device=u.device
    )
    empty = ((uw > 0) | ~a["valid"]).all(1) & (uy.sum(1) == 0)
    target = torch.cat((uy * uw, empty[:, None].float()), 1)
    logp = torch.cat((u.masked_fill(uw == 0, -torch.inf), torch.zeros_like(u[:, :1])), 1).log_softmax(1)
    total = total + 0.25 * average(-logp.masked_fill(target == 0, 0.0), target) * reliable
    eligible = present.any(-1)
    if stage == "B":
        total = total + teacher(net, a, h, logits, goals, mix=mix)
        eligible = eligible | torch.tensor([bool(g) for g in goals], device=u.device)
    return total, eligible
