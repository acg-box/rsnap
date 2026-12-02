#!/usr/bin/env python3
"""Check Clear and Regular Liquid Glass in one background window at a time."""
import argparse
import json
from pathlib import Path
import subprocess
import sys


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, nargs="?", help="Directory for images and frame measurements")
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[2]
    metadata = subprocess.check_output(
        ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"], cwd=root)
    target = Path(json.loads(metadata)["target_directory"])
    output = args.output or target / "telemetry/glass-window"
    subprocess.run(["cargo", "build", "--locked", "-p", "rsnap"], cwd=root, check=True)
    passed = True
    for style in ("clear", "regular"):
        directory = (output / style).resolve()
        directory.mkdir(parents=True, exist_ok=True)
        command = [target / "debug/rsnap", "--verify-glass-window", directory,
                   "-hudGlassEnabled", "YES", "-hudGlassMode", "liquid_glass", "-liquidGlassStyle", style]
        with (directory / "run.log").open("w") as log:
            try:
                run = subprocess.run(command, cwd=root, stdout=log, stderr=subprocess.STDOUT, timeout=45)
                passed &= run.returncode == 0
            except subprocess.TimeoutExpired:
                print("Window capture timed out", file=log)
                passed = False
        print(style, (directory / "run.log").read_text().strip(), flush=True)
    return 0 if passed else 1


if __name__ == "__main__":
    sys.exit(main())
