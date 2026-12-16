"""Independent PyTorch implementation of the FP32 set model and v4 policy."""

import torch
import torch.nn.functional as F
from torch import nn

WIDTHS = (384, 128, 320, 192, 384, 16)
HEADS = ("r", "u", "m", "p")
FIELDS = (
    "q",
    "v",
    "f",
    "known",
    "valid",
    "rel",
    "visible",
    "state",
    "state_mask",
    "past",
    "person_ok",
    "cost",
    "budget",
    "cap",
    "tie",
    "entities",
    "exclude",
)
MASK = {"known", "valid", "visible", "state_mask", "person_ok", "entities", "exclude"}
INT = {"cost", "budget", "tie"}


def tensors(inputs, device="cpu"):
    return {
        key: torch.tensor(
            [a[key] for a in inputs],
            device=device,
            dtype=torch.bool if key in MASK else torch.long if key in INT else torch.float32,
        )
        for key in FIELDS
    }


def mlp(width, hidden, out):
    return nn.Sequential(nn.Linear(width, hidden), nn.SiLU(), nn.Linear(hidden, out))


class Norm(nn.LayerNorm):
    def forward(self, x):
        return F.layer_norm(x.float(), self.normalized_shape, self.weight.float(), self.bias.float(), 1e-5)


class Attention(nn.Module):
    def __init__(self, dropout):
        super().__init__()
        self.q, self.k, self.v, self.o = (nn.Linear(256, 256) for _ in range(4))
        self.drop = nn.Dropout(dropout)

    def forward(self, x, context, visible, bias=None):
        def project(layer, rows):
            return layer(rows).reshape(rows.shape[0], rows.shape[1], 8, 32).transpose(1, 2)

        q, k, v = project(self.q, x), project(self.k, context), project(self.v, context)
        scores = (q @ k.transpose(-2, -1)).float() / (32**0.5)
        if bias is not None:
            scores = scores + bias.float()
        any_keys = visible.any(-1, keepdim=True)
        invalid = torch.logical_not(visible[:, None])
        scores = scores.masked_fill(invalid, -torch.inf).masked_fill(
            torch.logical_not(any_keys[:, None]), 0.0
        )
        weights = scores.softmax(-1).masked_fill(invalid, 0.0)
        values = (weights @ v).transpose(1, 2).flatten(2)
        return self.drop(self.o(values)).float().masked_fill(torch.logical_not(any_keys), 0.0)


class Block(nn.Module):
    def __init__(self, dropout):
        super().__init__()
        self.norm1, self.norm2 = Norm(256), Norm(256)
        self.attention = Attention(dropout)
        self.ff = mlp(256, 768, 256)
        self.drop = nn.Dropout(dropout)

    def forward(self, h, visible, bias, invalid):
        u = self.norm1(h)
        y = (h + self.attention(u, u, visible, bias)).masked_fill(invalid, 0.0)
        return (y + self.drop(self.ff(self.norm2(y)))).masked_fill(invalid, 0.0)


class Cross(nn.Module):
    def __init__(self, dropout):
        super().__init__()
        self.query_norm, self.context_norm = Norm(256), Norm(256)
        self.attention = Attention(dropout)

    def forward(self, x, context, valid, keys):
        att = self.attention(
            self.query_norm(x),
            self.context_norm(context),
            torch.logical_and(valid[:, :, None], keys[:, None, :]),
        )
        return (x + att).masked_fill(torch.logical_not(valid[:, :, None]), 0.0)


class Ranker(nn.Module):
    def __init__(self, dropout=0.02):
        super().__init__()
        self.input = nn.Sequential(
            nn.Linear(1584, 512),
            Norm(512),
            nn.SiLU(),
            nn.Dropout(dropout),
            nn.Linear(512, 256),
            Norm(256),
            nn.SiLU(),
            nn.Dropout(dropout),
        )
        self.relation = mlp(32, 64, 24)
        self.blocks = nn.ModuleList(Block(dropout) for _ in range(3))
        self.final_norm = Norm(256)
        self.base = nn.Linear(256, 3)
        self.project = nn.ModuleList(nn.Linear(w, 256) for w in WIDTHS)
        self.past = nn.Linear(9, 256)
        self.read_set, self.read_person = Cross(dropout), Cross(dropout)
        self.personal = mlp(512, 128, 1)
        self.pick, self.stop = mlp(774, 256, 1), mlp(514, 128, 1)
        if len(self.state_dict()) != 114 or sum(p.numel() for p in self.parameters()) != 4152158:
            raise RuntimeError("invalid ranker layout")

    def forward(self, a, trace=None):
        v, valid = a["v"], a["valid"]
        q = a["q"][:, None].expand_as(v)
        x = torch.cat((q, v, q * v, (q - v).abs(), a["f"], a["known"].float()), -1)
        invalid = torch.logical_not(valid.unsqueeze(-1))
        h = self.input(x).float().masked_fill(invalid, 0.0)
        visible = torch.logical_and(torch.logical_and(a["visible"], valid[:, :, None]), valid[:, None, :])
        bias = (
            self.relation(a["rel"]).reshape(h.shape[0], h.shape[1], h.shape[1], 3, 8).permute(0, 3, 4, 1, 2)
        )
        if trace is not None:
            trace.update(x=x, h0=h, bias=bias)
        for i, block in enumerate(self.blocks):
            h = block(h, visible, bias[:, i], invalid)
            if trace is not None:
                trace[f"h{i + 1}"] = h
        h = self.final_norm(h).masked_fill(invalid, 0.0)
        base = self.base(h).float().masked_fill(invalid, 0.0)
        mask = a["state_mask"]
        active = torch.logical_and(torch.logical_and(a["person_ok"], mask.long().sum(1) >= 2), valid.any(1))
        mask = torch.logical_and(mask, active[:, None])
        state = a["state"].detach().split(WIDTHS, dim=-1)
        p0 = torch.stack([layer(t) for layer, t in zip(self.project, state, strict=False)], 1)
        p0 = p0.float().masked_fill(torch.logical_not(mask[:, :, None]), 0.0)
        old = a["past"].detach()
        u = (h.detach() + old[:, :, 8:] * self.past(old).float()).masked_fill(invalid, 0.0)
        p1 = self.read_set(p0, u, mask, valid)
        z = self.read_person(u, p1, valid, mask)
        p = self.personal(torch.cat((h.detach(), z), -1)).float()
        p = p.masked_fill(torch.logical_not((torch.logical_and(valid, active[:, None])).unsqueeze(-1)), 0.0)
        if trace is not None:
            trace.update(p0=p0, p1=p1, z=z)
        return h, torch.cat((base, p), -1)

    def heads(self, a, h, selected):
        valid, rel, cost = a["valid"], a["rel"], a["cost"]
        selected = torch.logical_and(selected, valid)
        count = selected.sum(1)
        max_count, total = a["budget"].unbind(-1)
        left = total - (cost * selected.long()).sum(1)
        fraction = torch.stack(
            (count.float() / max_count.clamp_min(1), left.float() / total.clamp_min(1)), -1
        )
        g = h.sum(1) / valid.sum(1, keepdim=True).clamp_min(1)
        c = (selected.float()[:, None] @ h).float().squeeze(1) / count[:, None].clamp_min(1)
        repeat = (rel[:, :, :, 15] * selected[:, None].float()).amax(-1)
        same = (torch.logical_and(rel[:, :, :, 1] > 0, selected[:, None])).any(-1)
        entities = a["entities"]
        covered = (torch.logical_and(selected[:, :, None], entities)).any(1)
        novel = (torch.logical_and(entities, torch.logical_not(covered[:, None]))).any(-1)
        extra = torch.stack(
            (cost.float() / total[:, None].clamp_min(1), repeat, same.float(), novel.float()), -1
        )
        pick = self.pick(
            torch.cat(
                (
                    h,
                    c[:, None].expand_as(h),
                    h * c[:, None],
                    fraction[:, None].expand(-1, h.shape[1], -1),
                    extra,
                ),
                -1,
            )
        )
        stop = self.stop(torch.cat((g, c, fraction), -1))
        blocked = torch.logical_and(a["exclude"], selected[:, None]).any(-1)
        available = torch.logical_not(torch.logical_or(blocked, selected))
        fits = torch.logical_and((count < max_count)[:, None], cost <= left[:, None])
        legal = torch.logical_and(valid, torch.logical_and(available, fits))
        return pick.squeeze(-1).float(), stop.squeeze(-1).float(), legal, repeat


def choose(scores, tie, stop):
    top = scores.amax(-1)
    key = torch.where(scores == top[:, None], tie, 1 << 30)
    # The validated key range is exactly representable in FP32.
    return torch.where(top > stop, key.float().argmin(-1), -1)


def scoped(a, base, stop, legal, potential):
    scores = base.masked_fill(torch.logical_not(legal), -torch.inf)
    anchor = choose(scores, a["tie"], stop)
    idx = anchor.clamp_min(0)[:, None]
    eligible = torch.logical_and(torch.logical_and(legal, a["cap"] > 0.0), scores > stop[:, None])
    r = a["rel"]
    linked = (torch.logical_and(r[..., 4:10] > 0.0, r[..., 20:26] > 0.0)).any(-1)
    known_goal = torch.logical_and(r[..., 10] > 0.0, r[..., 26] > 0.0)
    independent = torch.logical_not(torch.logical_or(linked, a["exclude"]))
    mutual = torch.logical_and(torch.logical_and(known_goal, a["visible"]), independent)
    group = (
        (torch.logical_and(mutual, mutual.transpose(1, 2)))
        .gather(1, idx[:, :, None].expand(-1, 1, legal.shape[1]))
        .squeeze(1)
    )
    leader = torch.arange(legal.shape[1], device=base.device)[None] == idx
    peers = torch.logical_and(torch.logical_and(eligible, group), torch.logical_not(leader))
    allowed = torch.logical_and(
        torch.logical_and(anchor >= 0, eligible.gather(1, idx).squeeze(1)), peers.any(1)
    )
    group = torch.logical_and(torch.logical_or(peers, leader), allowed[:, None])
    adjusted = (scores + potential).masked_fill(torch.logical_not(group), -torch.inf)
    apply = torch.logical_and(adjusted.amax(1) > stop, (torch.logical_and(potential != 0.0, group)).any(1))
    decision = torch.logical_or(
        torch.logical_and(group, apply[:, None]),
        torch.logical_and(legal, torch.logical_not(apply[:, None])),
    )
    delta = potential.masked_fill(torch.logical_not(torch.logical_and(group, apply[:, None])), 0.0)
    return (base + delta).masked_fill(torch.logical_not(decision), 0.0), delta, decision


def probabilities(logits, valid, calibration):
    temp = logits.new_tensor([calibration["temperatures"][k] for k in HEADS])
    return (logits / temp).sigmoid().masked_fill(torch.logical_not(valid.unsqueeze(-1)), 0.0)


def decision(model, a, h, probs, selected, cal):
    pick, stop_logit, legal, repeat = model.heads(a, h, selected)
    stop = (stop_logit / cal["temperatures"]["stop"]).sigmoid()
    stop = stop + (torch.logical_not(selected.any(-1))).float() * cal["empty_margin"]
    score = (
        0.6 * (pick / cal["temperatures"]["pick"]).sigmoid()
        + 0.4 * (0.4 * probs[..., 0] + 0.6 * probs[..., 1])
        - 0.1 * repeat
    )
    mask = a["state_mask"].long()
    pattern = (mask * mask.new_tensor([1, 2, 4, 8, 16, 32])).sum(-1)
    enabled = torch.zeros_like(a["person_ok"])
    for value in cal["patterns"]:
        enabled = torch.logical_or(enabled, pattern == value)
    potential = a["cap"] * cal["personal_scale"] * (2 * probs[..., 3] - 1.0)
    potential = potential * (torch.logical_and(a["person_ok"], enabled))[:, None].float()
    scores, delta, decision_mask = scoped(a, score, stop, legal, potential)
    choice = choose(scores.masked_fill(torch.logical_not(decision_mask), -torch.inf), a["tie"], stop)
    return {
        "pick_logits": pick,
        "stop_logit": stop_logit,
        "legal": legal,
        "scores": scores,
        "delta": delta,
        "decision_mask": decision_mask,
        "stop": stop,
        "choice": choice,
    }


def decode(model, a, h, logits, cal):
    probs = probabilities(logits, a["valid"], cal)
    selected = torch.zeros_like(a["valid"])
    running = a["valid"].any(-1)
    order = []
    steps = []
    for _ in range(16):
        step = decision(model, a, h, probs, selected, cal)
        idx = torch.where(running, step["choice"], -1)
        order.append(idx)
        selected = torch.logical_or(
            selected, torch.arange(h.shape[1], device=h.device)[None] == idx[:, None]
        )
        steps.append(step)
        running = torch.logical_and(running, idx >= 0)
        if not running.any():
            break
    return selected, torch.stack(order, 1), steps
