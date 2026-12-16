"""User-invoked single-device A/B/C optimization, D calibration and export."""

import math
import os
import platform
import random
import time
from collections import Counter
from pathlib import Path

import torch

from .calibrate import calibrate, contrast, neutral, rates, tally
from .model import Ranker, decode
from .objectives import loss, prepare
from .protocol import Data, digest, encode, regular, require

DEFAULTS = {
    "epochs": [3, 4, 8],
    "batch_sizes": [64, 64, 64, 16],
    "effective_groups": 128,
    "seed": 42,
    "backbone_lr": 0.0002,
    "finetune_lr": 0.00005,
    "new_lr": 0.00015,
    "dropout": 0.02,
    "min_lr_ratio": 0.1,
    "warmup": 0.05,
    "weight_decay": 0.002,
    "clip": 1.0,
    "patience": 3,
    "min_calibration": 50,
    "prefix_mix": 0.1,
    "pick_temperature": 0.2,
    "loss_weights": [1.0, 0.25, 0.25, 1.0, 0.5, 0.25],
}
PERSONAL = ("project.", "past.", "read_person.", "read_set.", "personal.")
SELECTOR = ("pick.", "stop.")
SELECTION = {
    "A": "min development loss, then max positive top1",
    "B": "max multi-slot exact, set exact, coverage, STOP accuracy, min loss",
    "C": "max paired reversals, preference order, weaker margin, min loss",
}


def groups(net, config, stage):
    net.train(stage != "C")  # disable paired dropout; gradients remain enabled
    result = {}
    for key, p in net.named_parameters():
        personal = key.startswith(PERSONAL)
        selector = key.startswith(SELECTOR)
        p.requires_grad_(personal if stage == "C" else not personal and (stage == "B" or not selector))
        if not p.requires_grad:
            continue
        rate = (
            config["new_lr"]
            if personal or selector
            else config["backbone_lr"]
            if stage == "A"
            else config["finetune_lr"]
        )
        decay = config["weight_decay"] if p.ndim > 1 else 0.0
        result.setdefault((rate, decay), []).append(p)
    return [{"params": params, "lr": lr, "weight_decay": decay} for (lr, decay), params in result.items()]


def updates(data, config, stage, epoch):
    batches = data.batches("train", config["batch_sizes"], config["seed"] + epoch + 100 * ord(stage), stage)
    result, current, size = [], [], 0
    for refs in batches:
        current.append(refs)
        size += len(refs)
        if size >= config["effective_groups"]:
            result.append(current)
            current, size = [], 0
    if current:
        result.append(current)
    return result


@torch.inference_mode()
def evaluate(net, data, config, stage):
    net.eval()
    counts = Counter()
    for refs in data.batches("dev", config["batch_sizes"], stage=stage):
        batch = prepare(refs, config["device"])
        rows, a, y, w, goals, pairs = batch
        h, logits = net(a)
        losses, valid = loss(net, batch, h, logits, stage)
        counts["groups"] += int(valid.sum())
        counts["loss"] += losses[valid].sum().item()
        if stage == "A":
            for i, row in enumerate(rows):
                if row["supervision"]["outcome"] == "answerable" and y[i, :, 1].max() > 0:
                    idx = logits[i, :, 1].masked_fill(w[i, :, 1] == 0, -torch.inf).argmax()
                    counts["top"] += int(y[i, idx, 1] == y[i, :, 1].max())
                    counts["queries"] += 1
        elif stage == "B":
            selected, _, _ = decode(net, a, h, logits, neutral())
            tally(counts, selected.tolist(), goals)
            for pick, options in zip(selected.tolist(), goals, strict=False):
                if options and frozenset() not in options:
                    counts["coverage"] += max(sum(pick[i] for i in opt) / len(opt) for opt in options)
        else:
            p = logits[..., 3]
            active = a["person_ok"] & (a["state_mask"].long().sum(1) >= 2)
            observed = (w[..., 3] > 0) & active[:, None]
            unequal = (y[:, :, None, 3] > y[:, None, :, 3]) & observed[:, :, None] & observed[:, None, :]
            counts["orders"] += int(unequal.sum())
            counts["right"] += int((unequal & (p[:, :, None] > p[:, None, :])).sum())
            for b, other, ok, _ in contrast(p.tolist(), pairs, active.tolist()):
                counts["correct"] += int(ok)
                counts["pairs"] += 1
                indices = next(z for i, j, z in pairs if (i, j) == (b, other))
                counts["margin"] += min(
                    min(float(p[b, i] - p[b, j]), float(p[other, v] - p[other, u]))
                    for i, j, u, v in indices
                )
    require(counts["groups"] and math.isfinite(counts["loss"]), "missing or nonfinite development loss")
    objective = -counts["loss"] / counts["groups"]
    if stage == "A":
        score = (objective, counts["top"] / max(1, counts["queries"]))
    elif stage == "B":
        r = rates(counts)
        score = (
            r["multi_exact"],
            r["set_exact"],
            counts["coverage"] / max(1, counts["n_positive_exact"]),
            r["stop_on_empty"],
            objective,
        )
    else:
        score = (counts["correct"], counts["right"] / max(1, counts["orders"]), counts["margin"], objective)
    return score, counts


def atomic(path, state):
    temp = path.with_suffix(".partial")
    with temp.open("xb") as file:
        torch.save(state, file)
        file.flush()
        os.fsync(file.fileno())
    os.replace(temp, path)


def controls(args, data):
    config = dict(DEFAULTS, device=str(torch.device(args.device)), bf16=args.bf16, seed=args.seed)
    code = {p.name: digest(regular(p).read_bytes()) for p in Path(__file__).parent.glob("*.py")}
    device = torch.device(args.device)
    require(device.type in ("cpu", "cuda"), "expected cpu or cuda")
    if args.bf16:
        require(device.type == "cuda" and torch.cuda.is_bf16_supported(), "BF16 requires supported CUDA")
    return {
        "config": config,
        "code_sha256": code,
        "python": platform.python_version(),
        "torch": str(torch.__version__),
        "cuda": torch.version.cuda,
        "device_name": torch.cuda.get_device_name(device) if device.type == "cuda" else "CPU",
        "selection": SELECTION,
        "data_manifest_sha256": data.sha,
        "feature_hashes": data.features["hashes"],
        "features_sha256": digest(data.feature_bytes),
        "optimizer": "AdamW",
        "betas": [0.9, 0.999],
        "loss_order": ["base", "pair", "list", "pick", "person", "swap"],
        "parameter_count": 4152158,
        "supervision": {
            "pair_margin": 0.2,
            "subset_limit": 4,
            "paired_dropout": False,
            "stop_bce_weight": 0.25,
        },
        "precision": {"AB_train": "bf16-mixed" if args.bf16 else "fp32", "C_and_evaluation": "fp32"},
    }


def run(args):
    from .package import export

    data = Data(args.data)
    info = controls(args, data)
    cfg = info["config"]
    device = torch.device(cfg["device"])
    cuda = device.type == "cuda"
    random.seed(cfg["seed"])
    torch.manual_seed(cfg["seed"])
    torch.set_float32_matmul_precision("highest")
    net = Ranker(cfg["dropout"]).to(device)
    resume = None
    if args.resume is not None:
        resume = torch.load(regular(Path(args.resume)), map_location="cpu", weights_only=True)
        require(
            resume["control"] == info and resume["stage"] in ("A", "B", "C"),
            "resume contract differs from this run",
        )
        net.load_state_dict(resume["model"], strict=True)
    root = Path(args.output)
    root.mkdir(exist_ok=False, parents=True, mode=0o700)
    (root / "run.json").write_bytes(encode(info))
    epochs = resume["selected_epochs"] if resume else {}
    for index, stage in enumerate("ABC"):
        if resume and stage < resume["stage"]:
            continue
        total = sum(len(updates(data, cfg, stage, e)) for e in range(cfg["epochs"][index]))
        if not total or not data.batches("dev", cfg["batch_sizes"], stage=stage):
            return observation(root, net, info, "insufficient labelled groups for " + stage)
        optimizer = torch.optim.AdamW(groups(net, cfg, stage), betas=(0.9, 0.999))
        warm = max(1, math.ceil(total * cfg["warmup"]))

        def schedule(step, warm=warm, total=total):
            if step < warm:
                return (step + 1) / warm
            fraction = min(1.0, (step + 1 - warm) / max(1, total - warm))
            return cfg["min_lr_ratio"] + (1 - cfg["min_lr_ratio"]) * (1 + math.cos(math.pi * fraction)) / 2

        scheduler = torch.optim.lr_scheduler.LambdaLR(optimizer, schedule)
        start = cursor = wait = 0
        best_state = score = None
        if resume:
            optimizer.load_state_dict(resume["optimizer"])
            scheduler.load_state_dict(resume["scheduler"])
            random.setstate(resume["rng"])
            torch.set_rng_state(resume["cpu_rng"])
            if cuda:
                torch.cuda.set_rng_state(resume["cuda_rng"], device)
            start, cursor = resume["epoch"], resume["cursor"]
            wait, best_state, score = resume["wait"], resume["best_state"], resume["best_score"]
            resume = None

        def snapshot(
            epoch, cursor, wait, best_state, score, stage=stage, optimizer=optimizer, scheduler=scheduler
        ):
            return {
                "model": net.state_dict(),
                "optimizer": optimizer.state_dict(),
                "scheduler": scheduler.state_dict(),
                "stage": stage,
                "control": info,
                "epoch": epoch,
                "cursor": cursor,
                "selected_epochs": epochs,
                "wait": wait,
                "best_state": best_state,
                "best_score": score,
                "rng": random.getstate(),
                "cpu_rng": torch.get_rng_state(),
                "cuda_rng": torch.cuda.get_rng_state(device) if cuda else None,
                "precision_scaler": None,
                "sampler_seed": cfg["seed"] + epoch + 100 * ord(stage),
            }

        for epoch in range(start, cfg["epochs"][index]):
            epoch_updates = updates(data, cfg, stage, epoch)
            net.train(stage != "C")
            if cuda:
                torch.cuda.reset_peak_memory_stats(device)
            seen = 0
            memory_samples = []
            load_seconds = 0.0
            for pos, work in enumerate(epoch_updates):
                if pos < cursor:
                    continue
                optimizer.zero_grad(set_to_none=True)
                denom = 0
                for refs in work:
                    then = time.monotonic()
                    batch = prepare(refs, device, shuffle=True)
                    load_seconds += time.monotonic() - then
                    with torch.autocast(
                        device_type=device.type, dtype=torch.bfloat16, enabled=cfg["bf16"] and stage != "C"
                    ):
                        h, logits = net(batch[1])
                    values, use = loss(
                        net, batch, h.float(), logits.float(), stage, cfg["prefix_mix"] if epoch else 0.0
                    )
                    require(torch.isfinite(values).all(), "nonfinite objective; resume in a clean FP32 run")
                    if use.any():
                        values[use].sum().backward()
                        denom += int(use.sum())
                if denom:
                    for p in net.parameters():
                        if p.grad is not None:
                            p.grad.div_(denom)
                    torch.nn.utils.clip_grad_norm_(net.parameters(), cfg["clip"], error_if_nonfinite=True)
                    optimizer.step()
                    scheduler.step()
                    seen += denom
                if cuda:
                    memory_samples.append(torch.cuda.memory_allocated(device))
                if (pos + 1) % 50 == 0 and pos + 1 < len(epoch_updates):
                    atomic(root / "latest.pt", snapshot(epoch, pos + 1, wait, best_state, score))
            require(cursor or seen, "no supervised training groups")
            cursor = 0
            current, stats = evaluate(net, data, cfg, stage)
            improved = score is None or current > score
            if improved:
                score, wait = current, 0
                epochs[stage] = epoch + 1
                best_state = {k: v.detach().cpu().clone() for k, v in net.state_dict().items()}
            else:
                wait += 1
            done = wait >= cfg["patience"] or epoch + 1 == cfg["epochs"][index]
            state = snapshot(cfg["epochs"][index] if done else epoch + 1, 0, wait, best_state, score)
            atomic(root / "latest.pt", state)
            if improved:
                atomic(root / f"best-{stage}.pt", state)
            report = {
                "stage": stage,
                "epoch": epoch + 1,
                "development": stats,
                "score": current,
                "groups": seen,
                "data_seconds": load_seconds,
                "mean_bytes": sum(memory_samples) / max(1, len(memory_samples)),
                "peak_bytes": torch.cuda.max_memory_allocated(device) if cuda else 0,
            }
            with (root / "metrics.jsonl").open("ab") as out:
                out.write(encode(report))
            if done:
                break
        net.load_state_dict(best_state)
    calibration = calibrate(net, data, cfg, device)
    info.update(selected_epochs=epochs, executed_stages="ABCD")
    (root / "calibration.json").write_bytes(encode(calibration))
    # All three training stages ran. A failed calibration now produces a
    # verifier-only handoff. Incomplete training still stays on this machine.
    return export(root, net.cpu().eval(), data, calibration, info)


def observation(root, net, info, reason):
    from .package import weights

    (root / "observation.safetensors").write_bytes(weights(net)[1])
    report = {
        "status": "observation_only",
        "reason": reason,
        "data_manifest_sha256": info["data_manifest_sha256"],
    }
    (root / "incomplete.json").write_bytes(encode(report))
    return report
