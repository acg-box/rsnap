#!/usr/bin/env python3
"""Run 16 live drags against a built Rsnap.app on the main display. Requires an unlocked desktop."""
import argparse
from lib.desktop_session import protect_desktop
from contextlib import contextmanager
import os
from pathlib import Path
import plistlib
from queue import Empty, Queue
import re
import subprocess
import tempfile
from threading import Event, Thread
from time import monotonic

from lib.png_pixels import png_rgb_rows


LIB = Path(__file__).resolve().parent / "lib"
SMOKE_DOMAIN = "box.acg.rsnap.smoke"


@contextmanager
def smoke_host(app, overrides):
    """Give a supplied app its own defaults domain before passing test settings."""
    settings = {"captureHotkey": "Control-Option-Shift-X", **overrides}
    args = [part for key, value in settings.items() for part in ("-" + key, str(value))]
    with (app / "Contents/Info.plist").open("rb") as source:
        info = plistlib.load(source)
    if info["CFBundleIdentifier"] == SMOKE_DOMAIN:
        yield app, args
        return
    # The Swift release writes its launch arguments to standard defaults at startup.
    with tempfile.TemporaryDirectory(prefix="rsnap-smoke-host-") as directory:
        bundle = Path(directory) / "Rsnap.app"
        subprocess.run(["/usr/bin/ditto", app, bundle], check=True)
        info.update(CFBundleIdentifier=SMOKE_DOMAIN, SUEnableAutomaticChecks=False,
                    SUAutomaticallyUpdate=False)
        with (bundle / "Contents/Info.plist").open("wb") as target:
            plistlib.dump(info, target)
        identities = subprocess.check_output(
            ["security", "find-identity", "-v", "-p", "codesigning"], text=True)
        development = re.search(r'"(Apple Development: [^"]+)"', identities)
        identity = os.environ.get("RSNAP_NATIVE_HOST_SIGN_IDENTITY") or (
            development[1] if development else "-")
        subprocess.run(["codesign", "--force", "--sign", identity, bundle], check=True)
        yield bundle, args


def system_events(command):
    subprocess.run(
        ["osascript", "-e", f'tell application "System Events"\n{command}\nend tell'],
        check=True, stdout=subprocess.DEVNULL,
    )


def await_match(events, pattern):
    deadline = monotonic() + 8
    last = None
    while monotonic() < deadline:
        try:
            line = events.get(timeout=max(0, deadline - monotonic()))
        except Empty:
            break
        last = line.strip()
        match = re.search(pattern, line)
        if match:
            return match
    from lib.window_list import visible_windows
    host = events.host
    windows = [row["kCGWindowBounds"] for row in visible_windows()
               if row.get("kCGWindowOwnerPID") == host.pid and row["kCGWindowLayer"] > 100]
    raise RuntimeError(f"Timed out waiting for {pattern}. Last event: {last}. "
                       f"Host exit={host.poll()}, overlay bounds={windows}")


def start_capture(events):
    # Let the source app keep focus and any open menu until selection ends.
    system_events("key code 7 using {control down, option down, shift down}")
    return await_match(events, r"captureID=(\d+) event=capture_timing\.start_capture ")[1]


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
    # The fixture has exactly one white backing pixel on its perimeter.
    for y, row in enumerate(rows):
        full_white = ("top" in name and y == 0) or ("bottom" in name and y == height - 1)
        for c in range(3):
            pixels = row[c::channels]
            if full_white:
                valid = min(pixels) > 220
            else:
                left, right = int("left" in name), int("right" in name)
                valid = (not left or pixels[0] > 220) and (not right or pixels[-1] > 220)
                # The OS recording indicator can be visible inside the image.
                # Validate both complete edge rows/columns and their inside neighbors.
                if y in (0, 1, height-2, height-1):
                    valid = valid and max(pixels[left:width-right], default=0) < 35
                else:
                    valid = valid and max(pixels[left:2]+pixels[-2:width-right]) < 35
            if not valid:
                raise ValueError(f"{name}: wrong perimeter or interior in row {y}, channel {c}")


def start_session(app, processes, settings, fixture_args, probe, on_fixture=None):
    fixture = subprocess.Popen([probe, *fixture_args], stdout=subprocess.PIPE, text=True)
    processes.append(fixture)
    for line in fixture.stdout:
        if line.startswith("display "):
            line = line.removeprefix("display ")
        if re.fullmatch(r"[\d.]+ [\d.]+ [\d.]+\s*", line):
            break
    else:
        raise RuntimeError("Fixture exited before reporting display dimensions")
    width, height, scale = map(float, line.split())
    # Drain the fixture pipe, including scroll offsets emitted while drawing.
    def read_fixture():
        for message in fixture.stdout:
            if on_fixture:
                on_fixture(message)
    Thread(target=read_fixture, daemon=True).start()
    with (app / "Contents/Info.plist").open("rb") as plist:
        executable = plistlib.load(plist)["CFBundleExecutable"]
    host = subprocess.Popen(
        [app / "Contents/MacOS" / executable, *settings],
        env={**os.environ, "RSNAP_CAPTURE_EVENTS_STDOUT": "1"},
        stdout=subprocess.PIPE, text=True,
    )
    processes.append(host)
    direct = Queue()
    ready = Event()

    def read_host_events():
        for line in host.stdout:
            if line.strip() == "rsnap.capture_events.ready":
                ready.set()
            elif " captureID=" in line:
                direct.put(line)

    Thread(target=read_host_events, daemon=True).start()
    events = Queue()
    log = subprocess.Popen(
        ["/usr/bin/log", "stream", "--level", "info", "--style", "compact", "--predicate",
         f'processIdentifier == {host.pid} AND subsystem == "box.acg.rsnap" AND '
         '(eventMessage CONTAINS "event=capture_timing.start_capture " OR '
         'eventMessage CONTAINS "event=capture_timing.frozen_first_display_handoff " OR '
         'eventMessage CONTAINS "event=capture.teardown " OR '
         'eventMessage CONTAINS "event=capture.scroll_capture_started ")'],
        stdout=subprocess.PIPE, text=True,
    )
    processes.append(log)

    def read_events():
        for line in log.stdout:
            events.put(line)

    Thread(target=read_events, daemon=True).start()
    process = f"(first application process whose unix id is {host.pid})"
    # The host signals after it installs the menu and capture hotkey. macOS
    # can hide the menu item. Only older builds need the accessibility check.
    if not ready.wait(timeout=1):
        system_events(f"""repeat 100 times
            if exists (first menu bar item of last menu bar of {process} whose subrole is "AXMenuExtra") then return
            delay 0.05
        end repeat
        error "Rsnap status menu did not appear" """)
    milestones = direct if ready.is_set() else events
    milestones.host = host
    return (width, height, scale), milestones, process


def drag(probe, start, end):
    subprocess.run([probe, "mouse"], check=True, env={
        **os.environ, "PATH_MODE": "drag-region", "PATH_DRIVER": "event",
        "PATH_POINTS": f"{start[0]},{start[1]};{end[0]},{end[1]}",
        "PATH_DURATION_MS": "90", "PATH_RATE_HZ": "100",
    })


def smoke(app, tmp, processes, settings, probe):
    (width, height, scale), events, process = start_session(
        app, processes, settings, ["background", "--perimeter"], probe)
    started = monotonic()
    for sequence, (name, direction, start, end) in enumerate(cases(width, height, scale), 1):
        t0 = monotonic()
        capture = start_capture(events)
        live = monotonic()
        drag(probe, start, end)
        frozen = await_match(events, rf"captureID={capture} event=capture_timing\.frozen_first_display_handoff .*")[0]
        ready = monotonic()
        if "frozenSelectionEditable=true" not in frozen:
            raise ValueError(f"{name}/{direction}: drag produced a fixed selection")
        system_events(f"tell {process}\nset frontmost to true\nkey code 1 using command down\nend tell")
        target = tmp / f"edge-{sequence:04}.png"
        try:
            await_match(events, rf"captureID={capture} event=capture\.teardown ")
        except RuntimeError as error:
            raise RuntimeError(f"{name}/{direction}: file saved={target.exists()}. {error}") from error
        saved = monotonic()
        verify_image(target, name, scale)
        print(f"PASS {name} {direction}  trigger→live={(live-t0)*1000:.1f}ms drag→frozen={(ready-live)*1000:.1f}ms save→closed={(saved-ready)*1000:.1f}ms total={(saved-t0)*1000:.1f}ms", flush=True)
    print(f"16 editable PNGs verified in {monotonic() - started:.1f}s ({scale:g}x display)")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("app", type=Path, help="Path to the app bundle to test")
    parser.add_argument("--probe", type=Path, help="Existing desktop_probe executable")
    args = parser.parse_args()
    protect_desktop()
    probe = args.probe or Path(subprocess.check_output([LIB / "desktop-probe.sh", "path"], text=True).strip())
    subprocess.run(["python3", LIB / "session-unlocked.py"], check=True)
    processes = []
    with tempfile.TemporaryDirectory(prefix="rsnap-edges-") as tmp:
        overrides = dict(outputDirectory=tmp,
                         outputFilenamePrefix="edge", outputNaming="sequence", captureFrameEffectEnabled="NO")
        with smoke_host(args.app.resolve(), overrides) as (app, settings):
            try:
                smoke(app, Path(tmp), processes, settings, probe.resolve())
            finally:
                for process in reversed(processes):
                    process.terminate()
                    process.wait()


if __name__ == "__main__":
    main()
