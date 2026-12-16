"""Export a single dynamic ONNX graph with an early-stopping decoder loop."""

import io
from typing import List

import torch
from torch import Tensor, nn

from .fixtures import cases
from .model import FIELDS, decision, probabilities, tensors

OUTPUTS = (
    "order",
    "selected",
    "logits",
    "probabilities",
    "step_scores",
    "step_stop",
    "step_delta",
    "step_legal",
    "step_decision_mask",
)


class Encoder(nn.Module):
    def __init__(self, net, cal):
        super().__init__()
        self.net = net
        self.cal = cal

    def forward(self, *args):
        a = dict(zip(FIELDS, args, strict=False))
        h, logits = self.net(a)
        return h, logits, probabilities(logits, a["valid"], self.cal)


class Step(Encoder):
    def forward(self, h, probs, selected, running, *args):
        a = dict(zip(FIELDS, args, strict=False))
        selected = selected.bool()
        running = running.bool()
        step = decision(self.net, a, h, probs, selected, self.cal)
        idx = torch.where(running, step["choice"], -1)
        selected = torch.logical_or(
            selected, torch.arange(h.shape[1], device=h.device)[None] == idx[:, None]
        )
        mask = torch.logical_and(step["decision_mask"], running[:, None])
        return (
            idx,
            selected,
            torch.logical_and(running, idx >= 0),
            step["scores"].masked_fill(torch.logical_not(mask), 0.0),
            step["stop"].masked_fill(torch.logical_not(running), 0.0),
            step["delta"].masked_fill(torch.logical_not(mask), 0.0),
            torch.logical_and(step["legal"], running[:, None]),
            mask,
        )


class Loop(nn.Module):
    def __init__(self, encoder, step):
        super().__init__()
        self.encoder = encoder
        self.step = step

    def forward(
        self,
        q: Tensor,
        v: Tensor,
        f: Tensor,
        known: Tensor,
        valid: Tensor,
        rel: Tensor,
        visible: Tensor,
        state: Tensor,
        state_mask: Tensor,
        past: Tensor,
        person_ok: Tensor,
        cost: Tensor,
        budget: Tensor,
        cap: Tensor,
        tie: Tensor,
        entities: Tensor,
        exclude: Tensor,
    ):
        h, logits, probs = self.encoder(
            q,
            v,
            f,
            known,
            valid,
            rel,
            visible,
            state,
            state_mask,
            past,
            person_ok,
            cost,
            budget,
            cap,
            tie,
            entities,
            exclude,
        )
        selected = torch.zeros_like(valid)
        running = valid.any(1)
        order = torch.full((q.size(0), 16), -1, dtype=torch.long)
        scores = torch.jit.annotate(List[Tensor], [])
        stop = torch.jit.annotate(List[Tensor], [])
        delta = torch.jit.annotate(List[Tensor], [])
        legal = torch.jit.annotate(List[Tensor], [])
        mask = torch.jit.annotate(List[Tensor], [])
        for i in range(16):
            idx, selected, running, s, t, d, permitted, m = self.step(
                h,
                probs,
                selected,
                running,
                q,
                v,
                f,
                known,
                valid,
                rel,
                visible,
                state,
                state_mask,
                past,
                person_ok,
                cost,
                budget,
                cap,
                tie,
                entities,
                exclude,
            )
            scores.append(s)
            stop.append(t)
            delta.append(d)
            legal.append(permitted)
            mask.append(m)
            order = torch.where(torch.arange(16)[None, :] == i, idx[:, None], order)
            if not bool(running.any()):
                break
        return (
            order.reshape(-1, 16),
            selected,
            logits,
            probs,
            torch.stack(scores),
            torch.stack(stop),
            torch.stack(delta),
            torch.stack(legal),
            torch.stack(mask),
        )


@torch.inference_mode()
def export(net, cal):
    fixture = cases()
    args = tuple(tensors([fixture["original"], fixture["paired"]]).values())
    encoder = torch.jit.trace(Encoder(net, cal).eval(), args, check_trace=False)
    h, _, prob = encoder(*args)
    step = torch.jit.trace(
        Step(net, cal).eval(),
        (h, prob, torch.zeros_like(args[4]), args[4].any(1), *args),
        check_trace=False,
    )
    loop = torch.jit.script(Loop(encoder, step).eval())
    axes = {}
    for key in FIELDS:
        axes[key] = {0: "B"}
        if key not in {"q", "state", "state_mask", "person_ok", "budget"}:
            axes[key][1] = "K"
        if key in {"rel", "visible", "exclude"}:
            axes[key][2] = "K"
    for key in OUTPUTS:
        if key.startswith("step_"):
            axes[key] = {0: "S", 1: "B"} if key == "step_stop" else {0: "S", 1: "B", 2: "K"}
        else:
            axes[key] = {0: "B"} if key == "order" else {0: "B", 1: "K"}
    buf = io.BytesIO()
    torch.onnx.export(
        loop,
        args,
        buf,
        dynamo=False,
        external_data=False,
        opset_version=18,
        input_names=list(FIELDS),
        output_names=list(OUTPUTS),
        dynamic_axes=axes,
    )
    return buf.getvalue()
