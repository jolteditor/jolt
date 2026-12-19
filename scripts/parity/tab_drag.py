"""Check a floating tab against a saved Community DragImageDialog GPU capture."""

import argparse
from pathlib import Path
import time

from report import difference, read
from run import Port


def check(port, args):
    def cursor(expected):
        actual = port("cursor")
        if actual != expected:
            raise RuntimeError(f"expected {expected}, got {actual}")

    def windows(count):
        deadline = time.monotonic() + 3
        while not port("windows").startswith(f"{count} windows,"):
            if time.monotonic() >= deadline:
                raise RuntimeError(f"expected {count} window(s)")
            time.sleep(0.05)

    tab = "%d %d" % tuple(args.tab)
    text = "%d %d" % tuple(args.text)
    reference = read(args.reference)
    windows(1)
    port("use 0")
    port(f"move {text}")
    cursor("IBeam")
    port(f"move {tab}")
    port(f"down {tab}")
    try:
        port(f"move {text}")
        windows(2)
        cursor("Arrow")
        port("use 1")
        label = read(port.capture("drag"))
        stats, strip = difference(reference, label, args.threshold)
        strip.save(args.output / "drag-comparison.png")
        print(stats)
        if stats["over"]:
            raise RuntimeError("label differs from the Community capture")
    finally:
        port("use 0")
        port("key escape")
        port(f"up {text}")
    windows(1)
    port(f"move {text}")
    cursor("IBeam")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--jolt", required=True, help="disposable Jolt socket")
    parser.add_argument("--reference", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--tab", required=True, type=int, nargs=2)
    parser.add_argument("--text", required=True, type=int, nargs=2)
    parser.add_argument("--threshold", type=int, default=10, choices=range(256), metavar="0-255")
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    port = Port(args.jolt, "jolt", args.output)
    try:
        check(port, args)
    finally:
        port.close()
