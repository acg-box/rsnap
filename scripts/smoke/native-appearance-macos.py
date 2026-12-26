#!/usr/bin/env python3
"""Capture the released and development hosts on the same synthetic desktop."""
import argparse
from lib.desktop_session import protect_desktop
import importlib.util
import json
import os
import plistlib
import subprocess
import sys
from pathlib import Path
from time import monotonic, sleep

from lib.png_pixels import png_rgb_rows
from lib.window_list import visible_windows

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("edges", HERE / "native-drag-edges-macos.py")
edges = importlib.util.module_from_spec(spec)
spec.loader.exec_module(edges)
SECTIONS = ("appearance", "capture", "output", "permissions", "about")
SIDEBAR = ("permissions", "appearance", "capture", "output", "about")


def stop(processes):
    while processes:
        proc = processes.pop()
        proc.terminate()
        proc.wait()


def mouse(probe, mode, x, y):
    env = dict(os.environ, PATH_MODE=mode, PATH_POINTS=f"{x},{y}")
    if mode == "waypoints":
        env.update(PATH_POINTS=f"{x-1},{y};{x},{y}", PATH_CYCLES="1", PATH_SEGMENT_STEPS="1")
    subprocess.run([probe, "mouse"], env=env, check=True)


def snapshot(output, name, area):
    # The initial color roll lasts 400 ms plus five staggered 24 ms delays.
    sleep(0.55)
    subprocess.run(["/usr/sbin/screencapture", "-x", "-R" + area, output / (name + ".png")], check=True)


def require_focus(pid):
    # macOS dims Clear glass when another app takes focus. An inactive
    # toolbar cannot serve as a reference for the active editor.
    script = 'ObjC.import("AppKit"); $.NSWorkspace.sharedWorkspace.frontmostApplication.processIdentifier'
    if int(subprocess.check_output(["osascript", "-l", "JavaScript", "-e", script])) != pid:
        raise RuntimeError("Rsnap lost focus during the comparison.")


def overlays(app, processes, prefs, probe, output):
    _, events, process = edges.start_session(app, processes, prefs, ["scroll-background"], probe)
    mouse(probe, "waypoints", 400, 220)
    cap = edges.start_capture(events)
    mouse(probe, "waypoints", 400, 220)
    snapshot(output, "hud", "392,213,370,83")
    edges.system_events("key code 48")
    snapshot(output, "loupe", "392,213,370,285")
    edges.drag(probe, (292, 140), (732, 380))
    edges.await_match(events, rf"captureID={cap} event=capture_timing\.frozen_first_display_handoff ")
    mouse(probe, "waypoints", 235, 445)
    snapshot(output, "selection", "260,63,504,410")
    require_focus(events.host.pid)
    mouse(probe, "click-point", 376, 404)
    mouse(probe, "waypoints", 235, 445)
    snapshot(output, "annotation", "260,55,504,420")
    require_focus(events.host.pid)
    # A click in the gap between tools would compare the same toolbar twice.
    width, height, channels, rows = png_rgb_rows(output / "annotation.png")
    palette = rows[round(379 * height / 420)]
    red = round(240 * width / 504) * channels
    if palette[red] - palette[red + 1] < 60:
        raise RuntimeError("The red swatch is missing from the Pen options.")
    edges.system_events(f"tell {process} to key code 53")
    edges.await_match(events, rf"captureID={cap} event=capture\.teardown ")


def reopen(pid):
    # Launch Services can resolve another copy with the same bundle identifier.
    # Send the normal macOS reopen event to this specific host.
    script = """
        ObjC.import("Foundation");
        function run(argv) {
            const desc = $.NSAppleEventDescriptor;
            const target = desc.descriptorWithProcessIdentifier(Number(argv[0]));
            const event = desc.appleEventWithEventClassEventIDTargetDescriptorReturnIDTransactionID(
                0x61657674, 0x72617070, target, -1, 0);
            event.sendEventWithOptionsTimeoutError(1, 2, null);
        }
    """
    subprocess.run(["osascript", "-l", "JavaScript", "-e", script, str(pid)], check=True)


def check_settings_open(pid, bounds):
    # The visible frame excludes the Dock and menu bar. WindowServer reports Y from the top.
    script = """
        ObjC.import("AppKit");
        const screen = $.NSScreen.screens.firstObject;
        const area = screen.visibleFrame;
        JSON.stringify([area.origin.x + area.size.width / 2,
                        screen.frame.size.height - area.origin.y - area.size.height / 2]);
    """
    cx, cy = json.loads(subprocess.check_output(["osascript", "-l", "JavaScript", "-e", script]))
    if (abs(bounds["X"] + bounds["Width"] / 2 - cx) > 1
            or abs(bounds["Y"] + bounds["Height"] / 2 - cy) > 1):
        raise RuntimeError(f"Settings opened off center: {bounds}, expected center {(cx, cy)}")
    require_focus(pid)


def settings_window(pid):
    deadline = monotonic() + 4
    while monotonic() < deadline:
        for row in visible_windows():
            bounds = row["kCGWindowBounds"]
            if (row.get("kCGWindowOwnerPID") == pid and row["kCGWindowLayer"] == 0
                    and ((bounds["Width"] == 690 and bounds["Height"] in (380, 430))
                         or (610 <= bounds["Width"] <= 630 and 300 <= bounds["Height"] <= 440)
                         or (710 <= bounds["Width"] <= 730 and 500 <= bounds["Height"] <= 550))):
                if bounds["Width"] == 690 and bounds["Height"] == 430:
                    check_settings_open(pid, bounds)
                return row["kCGWindowNumber"], bounds
        sleep(0.04)
    raise RuntimeError("The host did not open its Settings window.")


def settings_tab_point(probe, wid, section):
    windows = visible_windows()
    bounds = next(r["kCGWindowBounds"] for r in windows if r["kCGWindowNumber"] == wid)
    if bounds["Width"] == 690 and bounds["Height"] == 430:
        y = bounds["Y"] + 65 + SIDEBAR.index(section) * 30
        offsets = (74, 24, 125)
    elif bounds["Width"] == 690:
        # Compare Files and General with the older Output and Permissions pages.
        order = ("capture", "appearance", "output", "permissions", "about")
        y = bounds["Y"] + 66 + order.index(section) * 32
        offsets = (74, 24, 125)
    elif bounds["Width"] >= 700:
        order = ("capture", "appearance", "output", "permissions", "about")
        y = bounds["Y"] + 34
        center = bounds["Width"] / 2 + (order.index(section) - 2) * 96
        offsets = (center, center - 16, center + 16)
    else:
        y = bounds["Y"] + 95 + SECTIONS.index(section) * 45
        offsets = (80, 22, 140, 12)
    for offset in offsets:
        x = bounds["X"] + offset
        # A transparent system overlay can cover the screen without taking input.
        hit = subprocess.check_output([probe, "watch-hit", f"{x},{y}", "--once"], timeout=3)
        if int(hit) == wid:
            return x, y
    raise RuntimeError("Another window covers the Settings tab.")


def check_sidebar(path, section):
    width, height, channels, rows = png_rgb_rows(path)
    if width * 430 != height * 690:
        return  # Older releases have different window and tab layouts.
    # Compare each row with the gap above it, inside both flat and inset glass sidebars.
    scale = width / 690
    x = round(16 * scale) * channels
    selected = []
    for index, pane in enumerate(SIDEBAR):
        row = rows[round((65 + 30 * index) * scale)]
        gap = rows[round((50 + 30 * index) * scale)]
        if max(abs(row[x + i] - gap[x + i]) for i in range(3)) > 6:
            selected.append(pane)
    if selected != [section]:
        raise RuntimeError(f"Expected {section} to be selected, got {selected} in {path}")


def settings(app, processes, prefs, probe, output):
    with (app / "Contents/Info.plist").open("rb") as plist:
        executable = plistlib.load(plist)["CFBundleExecutable"]
    host = subprocess.Popen([app / "Contents/MacOS" / executable, *prefs])
    processes.append(host)
    process = f"(first application process whose unix id is {host.pid})"
    edges.system_events(f"""repeat 100 times
        if exists (first menu bar item of last menu bar of {process} whose subrole is "AXMenuExtra") then return
        delay 0.04
    end repeat""")
    reopen(host.pid)
    wid, bounds = settings_window(host.pid)
    for section in SECTIONS:
        mouse(probe, "click-point", *settings_tab_point(probe, wid, section))
        # End the hover inside the sidebar. Older hosts can miss a direct exit.
        mouse(probe, "waypoints", bounds["X"] + 48, bounds["Y"] + 280)
        sleep(0.25)
        path = output / f"settings-{section}.png"
        subprocess.run(["/usr/sbin/screencapture", "-x", "-o", "-l", str(wid), path], check=True)
        require_focus(host.pid)
        check_sidebar(path, section)


def capture(app, probe, output, classic):
    output.mkdir(parents=True, exist_ok=True)
    prefs = dict(toolbarPlacement="bottom",
                 hudGlassEnabled="YES", hudGlassMode="classic_glass" if classic else "liquid_glass")
    processes = []
    with edges.smoke_host(app, prefs) as (app, overrides):
        try:
            overlays(app, processes, overrides, probe, output)
            stop(processes)
            settings(app, processes, overrides, probe, output)
        finally:
            stop(processes)


def compare(reference, candidate):
    """Measure every displayed RGB pixel. A zero error means exact equality."""
    result = {}
    wrong_samples = []
    names = {"hud", "loupe", "selection", "annotation", *("settings-" + s for s in SECTIONS)}
    for name in sorted(names):
        image = reference / (name + ".png")
        first = png_rgb_rows(image)
        second = png_rgb_rows(candidate / image.name)
        if not first or not second:
            raise ValueError(f"Missing image for {image.name}")
        if first[:2] != second[:2]:
            result[name] = {"reference_dimensions": first[:2], "candidate_dimensions": second[:2]}
            continue
        width, height = first[:2]
        if image.stem == "loupe":
            # Interior cells of this flat patch must show the source pixel.
            # Sampling the overlay instead would magnify Rsnap's cursor glow.
            for x, y in ((85, 110), (120, 130), (132, 140), (140, 150)):
                def rgb_at(decoded):
                    offset = round(x * width / 370) * decoded[2]
                    return decoded[3][round(y * height / 285)][offset:offset + 3]
                if rgb_at(first) != rgb_at(second):
                    wrong_samples.append((x, y, rgb_at(first).hex(), rgb_at(second).hex()))

        total_error = different = maximum = 0
        for left, right in zip(first[3], second[3]):
            errors = bytearray(width)
            for channel in range(3):
                pair = zip(left[channel::first[2]], right[channel::second[2]])
                for x, (a, b) in enumerate(pair):
                    difference = abs(a - b)
                    total_error += difference
                    if difference > errors[x]:
                        errors[x] = difference
            different += width - errors.count(0)
            maximum = max(maximum, max(errors))
        result[image.stem] = {
            "dimensions": [width, height],
            "different_pixels": different,
            "total_pixels": width * height,
            "mean_absolute_rgb_error": round(total_error / (3 * width * height), 3),
            "maximum_channel_error": maximum,
        }
    print(json.dumps(result, indent=2))
    if wrong_samples:
        raise ValueError(f"Loupe sample coordinates and expected/actual RGB: {wrong_samples}")
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("app", type=Path, nargs="?", help="App bundle for a new capture")
    parser.add_argument("output", type=Path)
    parser.add_argument("--probe", type=Path, default=Path("target/debug/examples/desktop_probe"))
    parser.add_argument("--classic", action="store_true", help="Use Classic Glass for both hosts")
    parser.add_argument("--compare-to", type=Path, help="Directory of released-host screenshots")
    parser.add_argument("--require-identical", action="store_true", help="Fail if any compared RGB pixel differs")
    parser.add_argument("--offline", action="store_true", help="Compare two existing screenshot directories without accessing the desktop")
    args = parser.parse_args()
    if args.require_identical and not args.compare_to:
        parser.error("--require-identical requires --compare-to")
    if args.offline:
        if args.app or not args.compare_to:
            parser.error("--offline takes an output directory and --compare-to REFERENCE")
    else:
        if not args.app:
            parser.error("A new capture needs an app bundle")
        protect_desktop()
        subprocess.run([sys.executable, HERE / "lib/session-unlocked.py"], check=True)
        capture(args.app.resolve(), args.probe.resolve(), args.output, args.classic)
    if args.compare_to:
        results = compare(args.compare_to, args.output)
        if args.require_identical and any(scene.get("different_pixels", 1) for scene in results.values()):
            sys.exit("The candidate differs from the reference.")
