"""Offline user entry points. No data fetching or automatic execution."""

import argparse
import json
from pathlib import Path

from .protocol import Data


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    for name in ("audit", "train"):
        p = commands.add_parser(name)
        p.add_argument(
            "--authorized-local",
            action="store_true",
            required=True,
            help="I authorize these synthetic or licensed groups for this offline use",
        )
        p.add_argument("--data", type=Path, required=True)
        if name == "train":
            p.add_argument("--output", type=Path, required=True, help="new directory for this run")
            p.add_argument("--resume", type=Path, help="trusted local latest.pt or best stage checkpoint")
            p.add_argument("--seed", type=int, default=42)
            p.add_argument("--device", default="cuda:0")
            p.add_argument("--bf16", action="store_true", help="CUDA mixed precision in A and B only")
    args = parser.parse_args()
    if args.command == "audit":
        data = Data(args.data)
        report = {
            "groups": data.stats,
            "manifest_sha256": data.sha,
            "patterns": data.patterns,
            "known_labels": data.labels,
        }
    else:
        from .train import run

        report = run(args)
    print(json.dumps(report, sort_keys=True))


if __name__ == "__main__":
    main()
