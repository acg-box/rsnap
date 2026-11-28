#!/usr/bin/env python3
"""Run 16 live drags against a built Rsnap.app on the main display. Requires an unlocked desktop."""
import argparse
from contextlib import contextmanager
import os
from pathlib import Path
import plistlib
from queue import Empty, Queue
import re
import subprocess
import tempfile
from threading import Thread
from time import monotonic

from lib.png_pixels import png_rgb_rows


LIB = Path(__file__).resolve().parent / "lib"
PREF_DOMAIN = "ink.hack.rsnap"


def preferences():
    result = subprocess.run(["defaults", "export", PREF_DOMAIN, "-"], capture_output=True)
    return plistlib.loads(result.stdout) if result.returncode == 0 else {}


@contextmanager
def temporary_host_settings(overrides):
    previous = preferences()
    try:
        yield [part for key, value in overrides.items() for part in ("-" + key, str(value))]
    finally:
        current = preferences()
        for key in overrides:
            if key in previous:
                current[key] = previous[key]
            else:
                current.pop(key, None)
        subprocess.run(["defaults", "import", PREF_DOMAIN, "-"], input=plistlib.dumps(current), check=True)


def system_events(command):
    subprocess.run(
        ["osascript", "-e", f'tell application "System Events"\n{command}\nend tell'],
        check=True, stdout=subprocess.DEVNULL,
    )


def await_match(events, pattern):
    deadline = monotonic() + 8
    while monotonic() < deadline:
        try:
            line = events.get(timeout=max(0, deadline - monotonic()))
        except Empty:
            break
        match = re.search(pattern, line)
        if match:
            return match
    raise RuntimeError(f"Timed out waiting for {pattern}")


def cases(width, height, scale):
    for name in ("top", "bottom", "left", "right", "top-left", "top-right", "bottom-left", "bottom-right"):
        left, right = "left" in name, "right" in name
        top, bottom = "top" in name, "bottom" in name
        x = 0 if left else width if right else width // 2
        y = 0 if top else height if bottom else height // 2
        inside = (x - 160 if right else x + 160, y - 120 if bottom else y + 120)
        edge = (x - 1 / scale if right else x, y - 1 / scale if bottom else y)
        yield name, "out", inside, edge
        yield name, "in", edge, inside


def verify_image(path, name, scale):
    decoded = png_rgb_rows(path)
    if decoded is None:
        raise ValueError(f"{name}: cannot decode {path.name}")
    width, height, channels, rows = decoded
    if (width, height) != (round(160 * scale), round(120 * scale)):
        raise ValueError(f"{name}: unexpected PNG size {width} x {height}")
    for side, x, y, dx, dy in (
        ("top", width // 2, 0, 0, 1), ("bottom", width // 2, height - 1, 0, -1),
        ("left", 0, height // 2, 1, 0), ("right", width - 1, height // 2, -1, 0),
    ):
        # The test display has a single white backing pixel around a black interior.
        for sx, sy, white in ((x, y, side in name), (x + dx, y + dy, False)):
            rgb = rows[sy][sx * channels:sx * channels + 3]
            if not (min(rgb) > 220 if white else max(rgb) < 35):
                raise ValueError(f"{name}: wrong {side} border at {sx},{sy}: {list(rgb)}")


def smoke(app, tmp, processes, settings):
    mouse = tmp / "mouse"
    background = tmp / "background"
    for source, binary in (("live-hud-mouse-path.swift", mouse), ("visual-background-window.swift", background)):
        subprocess.run(["swiftc", LIB / source, "-o", binary], check=True)
    fixture = subprocess.Popen([background, "--perimeter"], stdout=subprocess.PIPE, text=True)
    processes.append(fixture)
    width, height, scale = map(float, fixture.stdout.readline().split())
    host = subprocess.Popen(
        [app / "Contents/MacOS/RsnapNativeHost", *settings],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    )
    processes.append(host)
    events = Queue()
    log = subprocess.Popen(
        ["/usr/bin/log", "stream", "--level", "info", "--style", "compact", "--predicate",
         f'processIdentifier == {host.pid} AND subsystem == "ink.hack.rsnap" AND '
         '(eventMessage CONTAINS "event=capture_timing.start_capture " OR '
         'eventMessage CONTAINS "event=capture_timing.frozen_first_display_handoff " OR '
         'eventMessage CONTAINS "event=capture.teardown ")'],
        stdout=subprocess.PIPE, text=True,
    )
    processes.append(log)

    def read_events():
        for line in log.stdout:
            events.put(line)

    Thread(target=read_events, daemon=True).start()
    process = f"(first application process whose unix id is {host.pid})"
    system_events(f"""repeat 100 times
        if exists menu bar item 1 of menu bar 1 of {process} then return
        delay 0.05
    end repeat
    error "Rsnap status menu did not appear" """)
    started = monotonic()
    for sequence, (name, direction, start, end) in enumerate(cases(width, height, scale), 1):
        system_events("key code 7 using {control down, option down, shift down}")
        capture = await_match(events, r"captureID=(\d+) event=capture_timing\.start_capture ")[1]
        subprocess.run([mouse], check=True, env={
            **os.environ, "PATH_MODE": "drag-region", "PATH_DRIVER": "event",
            "PATH_POINTS": f"{start[0]},{start[1]};{end[0]},{end[1]}",
            "PATH_DURATION_MS": "90", "PATH_RATE_HZ": "100",
        })
        frozen = await_match(events, rf"captureID={capture} event=capture_timing\.frozen_first_display_handoff .*")[0]
        if "frozenSelectionEditable=true" not in frozen:
            raise ValueError(f"{name}/{direction}: drag produced a fixed selection")
        system_events(f"tell {process}\nset frontmost to true\nkey code 1 using command down\nend tell")
        await_match(events, rf"captureID={capture} event=capture\.teardown ")
        verify_image(tmp / f"edge-{sequence:04}.png", name, scale)
        print(f"PASS {name} {direction}", flush=True)
    print(f"16 editable PNGs verified in {monotonic() - started:.1f}s ({scale:g}x display)")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("app", type=Path, help="Path to the app bundle to test")
    args = parser.parse_args()
    processes = []
    with tempfile.TemporaryDirectory(prefix="rsnap-edges-") as tmp:
        overrides = dict(outputDirectory=tmp, captureHotkey="Control-Option-Shift-X",
                         outputFilenamePrefix="edge", outputNaming="sequence")
        with temporary_host_settings(overrides) as settings:
            try:
                smoke(args.app.resolve(), Path(tmp), processes, settings)
            finally:
                for process in reversed(processes):
                    process.terminate()
                    process.wait()


if __name__ == "__main__":
    main()
