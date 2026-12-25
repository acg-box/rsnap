#!/usr/bin/env python3
"""Exercise NSH annotation and scroll controls and compare the exported pixels."""
import argparse
from lib.desktop_session import protect_desktop
import importlib.util
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from time import monotonic, sleep
from contextlib import nullcontext

from lib.png_pixels import png_rgb_rows
from lib.window_list import visible_windows

spec = importlib.util.spec_from_file_location("edge_driver", Path(__file__).with_name("native-drag-edges-macos.py"))
edge = importlib.util.module_from_spec(spec)
spec.loader.exec_module(edge)
TOOLS = "Pointer Pen Arrow Text Spotlight Mosaic Center Scroll Cut Undo Redo OCR Copy Save".split()
# options.rs aligns the ten swatches with the right edge of the toolbar.
PALETTE_START = len(TOOLS) - 10
PLUS_COLUMN = PALETTE_START - 1
ORANGE_COLUMN = PALETTE_START + 3


def pixels(path):
    image = png_rgb_rows(path)
    if image is None:
        raise RuntimeError(f"Cannot read {path.name}")
    return image


def mouse(probe, mode, x, y):
    subprocess.run([probe, "mouse"], check=True, env={
        **os.environ, "PATH_MODE": mode, "PATH_POINTS": f"{x},{y}",
    })


def toolbar_buttons(x, width):
    scale = 30/34
    pitch = 28*scale
    center = x+width/2
    return {tool: center+(i-(len(TOOLS)-1)/2)*pitch for i,tool in enumerate(TOOLS)}


def rgba_equal(a, b):
    return a[:3] == b[:3] and a[3] == b[3]


def difference(a, b):
    if a[:3] != b[:3]:
        raise ValueError(f"Image geometry changed: {a[:3]} vs {b[:3]}")
    width, height, channels = a[:3]
    xs, ys = [], []
    for y, (old, new) in enumerate(zip(a[3], b[3])):
        if old == new:
            continue
        for x in range(width):
            offset = x*channels
            if old[offset:offset+3] != new[offset:offset+3]:
                xs.append(x)
                ys.append(y)
    if not xs:
        raise ValueError("Annotation did not change any exported pixels.")
    return len(xs), (min(xs), min(ys), max(xs), max(ys))


def check_pointer_ownership(probe, events, point, pointer_events, transition, description):
    def host_windows():
        return {row["kCGWindowNumber"] for row in visible_windows()
                if row.get("kCGWindowOwnerPID") == events.host.pid}

    allowed = host_windows()
    with subprocess.Popen([probe, "watch-hit", f"{point[0]},{point[1]}"], text=True,
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE) as watcher:
        first = watcher.stdout.readline()
        try:
            if not first or int(first) not in allowed:
                raise ValueError(f"Capture did not own the pointer before {description}: {first.strip()}")
            pointer_events.clear()
            transition()
            sleep(0.3)
        finally:
            changes, _ = watcher.communicate(input="", timeout=3)

    if watcher.returncode:
        raise RuntimeError(f"WindowServer hit probe failed: {watcher.returncode}")
    allowed |= host_windows()
    hits = [int(value) for value in changes.splitlines()]
    if any(hit not in allowed for hit in hits):
        raise ValueError(f"Capture lost the pointer during {description}: {[int(first), *hits]}")
    if pointer_events:
        raise ValueError(f"The fixture received pointer events during {description}: {pointer_events}")
    print(f"PASS capture retained the stationary pointer during {description}", flush=True)


def exercise(app, probe, tmp, processes, prefs, scroll_only, scroll_anywhere, artifacts):
    offsets, pointer_events = [], []

    def record_fixture(line):
        if line.startswith("offsetY="):
            offsets.append(float(line[8:]))
        elif line.startswith("pointer="):
            pointer_events.append(line[8:].strip())

    (w, h, scale), events, process = edge.start_session(app, processes, prefs, ["scroll-background"], probe, record_fixture)
    scale = int(scale)
    x, y, width, height = min(252, max(0, int(w)-528)) + 40, 140, 360, 240
    button_y = y + height + 10 * (30 / 34) + 15
    seq = 0

    def key(command):
        edge.system_events(f"tell {process}\nset frontmost to true\n{command}\nend tell")

    def freeze(rows=height, left=x, top=y, columns=width):
        cap = edge.start_capture(events)
        edge.drag(probe, (left, top), (left + columns, top + rows))
        edge.await_match(events, rf"captureID={cap} event=capture_timing\.frozen_first_display_handoff .*frozenSelectionEditable=true")
        return cap

    def save(cap, force_focus=True, button=None):
        nonlocal seq
        command = "key code 1 using command down"
        if button is not None:
            mouse(probe, "click-point", *button)
        elif force_focus:
            key(command)
        else:
            edge.system_events(command)
        edge.await_match(events, rf"captureID={cap} event=capture\.teardown ")
        seq += 1
        return pixels(tmp / f"edit-{seq:04}.png")

    if not scroll_only:
        # Center the black 42 x 18 point subject in the white area of the fixture.
        cap = freeze(rows=48, left=x + 24, top=72, columns=160)
        edge.system_events("key code 8")
        sleep(0.2)
        centered = save(cap, force_focus=False)
        cw, ch, channels, rows = centered
        if (cw, ch) != (160 * scale, 48 * scale):
            raise ValueError(f"Center changed the size to {cw} x {ch}")
        for j, row in enumerate(rows):
            for i in range(cw):
                inside = 59 * scale <= i < 101 * scale and 15 * scale <= j < 33 * scale
                if abs(row[i * channels] - (0 if inside else 255)) > 8:
                    raise ValueError(f"Unexpected pixel after centering at {i}, {j}")
        print("PASS C centered the selection on both axes", flush=True)

    reference = save(freeze(min(int(h)-y-60, height+480)))
    if reference[0] != width*scale or reference[1] <= (height+100)*scale:
        raise ValueError("Reference capture cannot cover the scrolling document.")
    base = (reference[0], height*scale, reference[2], reference[3][:height*scale])
    cap = freeze()
    tools = toolbar_buttons(x, width)
    center_x, center_y = x + width // 2, y + height // 2

    def choose(tool):
        mouse(probe, "click-point", tools[tool], button_y)

    def option(column):
        mouse(probe, "click-point", tools[TOOLS[column]], button_y + 30)

    def require_stroke(tool, bounds):
        left, top, right, bottom = [v / scale for v in bounds]
        if not (55 < left < 110 and 40 < top < 87 and 244 < right < 302 and 135 < bottom < 184):
            raise ValueError(f"{tool} misplaced: {bounds}")

    def has_orange(image, area):
        # Allow antialiasing and the spotlight stroke's 96% opacity.
        _, _, channels, rows = image
        left, top, right, bottom = [v * scale for v in area]
        matches = sum(all(abs(row[i+j] - v) <= 16 for j, v in enumerate((255, 149, 38)))
                      for row in rows[top:bottom] for i in range(left*channels, right*channels, channels))
        return matches >= 8

    def require_orange(image, tool, area):
        if not has_orange(image, area):
            raise ValueError(f"{tool} did not apply the orange swatch in {area}")

    for name in [] if scroll_only else ["Pen", "Undo", "Redo", "Arrow", "Text", "Mosaic", "Spotlight"]:
        if name != "Pen":
            cap = freeze()
        choose("Pen" if name in ["Undo","Redo"] else name)
        if name == "Text":
            mouse(probe, "click-point", x+92, y+98)
            key('keystroke "Rust"')
            option(PLUS_COLUMN)  # Increase the size while the text is still being edited.
            option(ORANGE_COLUMN)
            key("key code 36")
        elif name == "Mosaic":
            # Aim at the centers of the three equal-width style buttons.
            for column, top in ((2, 24), (7, 96), (11, 168)):
                option(column)
                edge.drag(probe, (x+64, y+top), (x+296, y+top+48))
        else:
            if name == "Spotlight":
                option(ORANGE_COLUMN)  # Color selection should enable the initially hidden border.
            edge.drag(probe,(x+76,y+60),(x+275,y+161))
        if artifacts and name not in ("Undo", "Redo"):
            sleep(0.25)
            subprocess.run(["/usr/sbin/screencapture", "-x", f"-R{x-20},{y+height},400,84",
                            tmp / f"{name.lower()}-toolbar.png"], check=True)
            if name == "Mosaic":
                subprocess.run(["/usr/sbin/screencapture", "-x", f"-R{x-20},{y-20},400,355",
                                tmp / "mosaic-overlay.png"], check=True)
        if name in ["Undo","Redo"]:
            key("key code 6 using command down")
        if name == "Redo":
            key("key code 6 using {command down, shift down}")
        image = save(cap)
        if name == "Mosaic":
            _, _, channels, rows = image
            def colors(top):
                return {row[i:i+3] for row in rows[top*scale:(top+48)*scale]
                        for i in range(64*scale*channels, 296*scale*channels, channels)}
            solid, blocks, blur = map(colors, (24, 96, 168))
            if solid != {bytes(3)} or not 1 < len(blocks) < len(blur):
                raise ValueError(f"Unexpected Solid, Pixelate, Blur color counts: {len(solid)}, {len(blocks)}, {len(blur)}")
            if rows[:24*scale] != base[3][:24*scale] or rows[216*scale:] != base[3][216*scale:]:
                raise ValueError("Mosaic affected pixels outside the masked area")
        elif name == "Undo":
            if not rgba_equal(base,image):
                raise ValueError("Undo did not restore the complete source image.")
        elif name == "Redo":
            if not rgba_equal(pen,image):
                raise ValueError("Redo did not reproduce the saved pen stroke.")
        else:
            count, bounds = difference(base,image)
            l,t,r,b = [v/scale for v in bounds]
            if name == "Spotlight":
                require_orange(image, name, (90, 59, 250, 63))
                if (l,t,r,b) != (0,0,width-1/scale,height-1/scale):
                    raise ValueError(f"Spotlight did not dim the exterior: {bounds}")
                middle=(110*scale)*image[2]
                if image[3][90*scale][middle:middle+3] != base[3][90*scale][middle:middle+3]:
                    raise ValueError("Spotlight dimmed the selected interior.")
            elif name=="Text":
                require_orange(image, name, (85, 80, 155, 130))
                if not (55<l<115 and 65<t<120 and r<300 and b<160 and count>20):
                    raise ValueError(f"Text misplaced: {bounds}")
            else:
                require_stroke(name, bounds)
            if name=="Pen":
                pen=image
        print(f"PASS {name}",flush=True)

    if not scroll_only:
        cap = freeze()
    # A single shortcut or toolbar click must keep the full overlay and start
    # stitching. Only the method of delivering wheel events depends on access.
    start_button = (tools["Scroll"], button_y)
    mouse(probe, "waypoints", *start_button)
    mode = None

    def start_scroll():
        nonlocal mode
        if scroll_only:
            edge.system_events("key code 1")
        else:
            choose("Scroll")
        mode = edge.await_match(events, rf"captureID={cap} event=capture\.scroll_capture_started .*\bmode=(\w+)\b")[1]

    check_pointer_ownership(
        probe, events, start_button, pointer_events, start_scroll, "scroll capture start",
    )
    if not any(row.get("kCGWindowOwnerPID") == events.host.pid
               and row["kCGWindowBounds"]["Width"] >= w
               and row["kCGWindowBounds"]["Height"] >= h for row in visible_windows()):
        raise ValueError("The scroll overlay no longer covers the display.")
    if scroll_anywhere and mode != "anywhere":
        raise ValueError("The smoke app needs event-posting access for --scroll-anywhere.")
    print(f"Checking scroll capture ({mode})", flush=True)
    save_button = (tools["Save"], button_y) if not scroll_only else None
    downward_points = [("inside the selection", (center_x, center_y))]
    if mode == "anywhere":
        mouse(probe, "click-point", center_x, center_y)
        downward_points.extend([
            ("over the toolbar", (center_x, button_y)),
            ("outside the source window", (12, center_y)),
        ])
    else:
        downward_points.append(("near the selection edge", (center_x, y + 10)))
    rewind = downward_points[-1][1]

    initial_offset = offsets[-1] if offsets else 0
    last_offset = initial_offset

    def wheel(point, delta, count=6):
        subprocess.run([probe, "wheel"], check=True, env={
            **os.environ, "SCROLL_POINT": f"{point[0]},{point[1]}", "SCROLL_COUNT": str(count),
            "SCROLL_DELTA_Y": str(delta), "SCROLL_INTERVAL_MS": "34",
        })
        sleep(0.2)
        if mode == "anywhere" and pointer_events:
            raise ValueError(f"The fixture received pointer events during scroll from anywhere: {pointer_events}")

    def scroll_with_tool(point, delta, count=6):
        before = offsets[-1]
        if mode == "manual":
            edge.system_events("key down option")
        try:
            wheel(point, delta, count)
        finally:
            if mode == "manual":
                edge.system_events("key up option")
        if offsets[-1] != before + delta * count:
            raise ValueError(f"The drawing tool blocked scroll input: {offsets}")

    if mode == "manual":
        wheel(start_button, 10)
        if (offsets[-1] if offsets else 0) != initial_offset:
            raise ValueError(f"Wheel input over the controls reached the source window: {offsets}")

    for name, point in downward_points:
        wheel(point, 10)
        if not offsets or offsets[-1] <= last_offset:
            raise ValueError(f"Wheel input {name} did not scroll the fixture: {offsets}")
        last_offset = offsets[-1]

    def toolbar_sample(name):
        path = tmp / f"glass-{name}.png"
        subprocess.run(["/usr/sbin/screencapture", "-x", f"-R{x+20},{round(button_y)-10},320,20",
                        path], check=True)
        return pixels(path)

    # Force a gap larger than the selection. The glass must follow the live page
    # even while the export is waiting for the next verified overlap.
    before = toolbar_sample("before")
    wheel(rewind, height + 72, count=1)
    if offsets[-1] - last_offset <= height:
        raise ValueError("Fixture did not skip an entire viewport.")
    skipped = toolbar_sample("gap")
    changed, _ = difference(before, skipped)
    if changed < before[0]*before[1]//4:
        raise ValueError("The toolbar glass did not follow the page across the gap.")
    wheel(rewind, -(height + 24), count=1)
    if not last_offset < offsets[-1] < last_offset + height:
        raise ValueError("Fixture did not scroll back into overlap.")
    print("PASS glass changed during the gap and the page returned to overlap", flush=True)

    # Restrict the visual artifact to the synthetic fixture, including
    # the glass toolbar and the preview alongside the selection.
    def overlay_sample(name):
        path = tmp / f"{name}.png"
        subprocess.run(["/usr/sbin/screencapture", "-x", f"-R{x-24},{y-50},504,380", path], check=True)
        return pixels(path)

    target_offset = offsets[-1]
    _, _, channels, target = overlay_sample("scroll-before-overshoot")
    wheel(rewind, 10)
    last_offset = offsets[-1]
    _, _, _, rows = overlay_sample("scroll-overlay")
    # The fixture is bright inside the preview and dimmed everywhere around it.
    # Check above the initial thumbnail, where only a growing preview reaches.
    sample = rows[130 * scale][410 * scale * channels:460 * scale * channels:channels]
    if sum(sample) < len(sample) * 120:
        raise ValueError("The side preview did not grow with the stitched capture.")
    wheel(rewind, -10)
    if offsets[-1] != target_offset or target_offset >= last_offset:
        raise ValueError(f"Upward wheel input did not rewind the fixture: {offsets}")
    rewound = offsets[-1]
    wheel(rewind, -10, count=3)
    wheel(rewind, 10, count=3)
    if offsets[-1] != rewound:
        raise ValueError(f"Could not restore part of the excluded tail: {offsets}")
    _, _, _, shortened = overlay_sample("scroll-rewind")
    # The same endpoint must have the same image and label in both directions.
    # Sample inside the 96-point preview, away from its shadow and rounded corners.
    for name, left, top, right, bottom in [
        ("side preview", 410, 90, 476, 250),
        ("size badge", 120, 18, 384, 46),
    ]:
        def patch(image):
            return [row[left * scale * channels:right * scale * channels]
                    for row in image[top * scale:bottom * scale]]

        if patch(target) == patch(rows):
            raise ValueError(f"The {name} did not change during the overshoot")
        if patch(target) != patch(shortened):
            raise ValueError(f"The {name} changed after returning to the same row")
    print("PASS rewind restores the side preview and size badge pixel for pixel", flush=True)

    stitched = save(cap, force_focus=False, button=save_button)
    expected_height = base[1] + round((rewound - initial_offset) * scale)
    if stitched[:2] != (base[0], expected_height):
        raise ValueError(f"Expected {base[0]}x{expected_height} from the fixture, got {stitched[:2]}")
    if stitched[3]!=reference[3][:stitched[1]]:
        bad=next(i for i,(a,b) in enumerate(zip(stitched[3],reference[3])) if a!=b)
        raise ValueError(f"Scroll seam or wrong row at pixel y={bad}, height={stitched[1]}")
    print(f"PASS scroll {base[0]}x{base[1]} -> {stitched[0]}x{stitched[1]}, every pixel matches the independent reference",flush=True)

    # Reuse the six wheel steps we rewound. Each capture stays inside the reference.
    for tool in ("Cut", "Trim", "Arrow", "Return"):
        cap = freeze()
        start_scroll()
        pointer_events.clear()
        top = round((offsets[-1] - initial_offset) * scale)
        wheel((center_x, center_y), 10, count=1 if tool in ("Cut", "Trim") else 2)
        bottom = round((offsets[-1] - initial_offset) * scale) + base[1]
        original = reference[3][top:bottom]
        view_top = bottom - top - base[1]
        if len(original) <= base[1]:
            raise ValueError(f"Fixture did not scroll before {tool}")

        if tool == "Return":
            edge.system_events("key code 36")
            wheel((center_x, center_y), 10, count=2)
            if save(cap, force_focus=False)[3] != original:
                raise ValueError("Return did not stop scrolling and preserve the stitched image")
        elif tool == "Trim":
            edge.system_events("key code 7")
            edge.drag(probe, (center_x, y+height-1), (center_x, y+height-48))
            if save(cap, force_focus=False)[3] != original[:-48*scale]:
                raise ValueError("Trimming from the bottom point left extra pixel rows")
        else:
            if tool == "Cut" and scroll_only:
                edge.system_events("key code 7")  # X stops scrolling and selects the scissors.
            else:
                choose(tool)
            edge.drag(probe, (x+76, y+60), (x+275, y+161))
            image = save(cap, force_focus=False)
            if tool == "Cut":
                # Both endpoints are removed. The two remaining strips meet directly.
                if image[3] != original[:view_top+60*scale] + original[view_top+161*scale+1:]:
                    raise ValueError("The first scissors drag did not remove exactly the selected rows")
            else:
                _, bounds = difference((base[0], len(original), base[2], original), image)
                left, upper, right, lower = bounds
                require_stroke("First arrow on the stitched image", (left, upper-view_top, right, lower-view_top))
        print(f"PASS scroll to {tool}", flush=True)

    # The first mark can precede Scroll. Keep it and its history on the page.
    cap = freeze()
    choose("Pen")
    option(ORANGE_COLUMN)
    edge.drag(probe, (x+80, y+80), (x+210, y+80))
    start_scroll()
    pointer_events.clear()
    scroll_with_tool((center_x, center_y), 10)

    # Two missed clicks leave the same stroke in the export. Check the
    # original stroke on screen after each operation, 60 points above its start.
    def check_pen(step, visible):
        path = tmp / f"pen-{step}.png"
        deadline = monotonic() + 1
        while True:
            subprocess.run(["/usr/sbin/screencapture", "-x", f"-R{x+90},{y+14},100,12", path],
                           check=True)
            if has_orange(pixels(path), (0, 0, 100, 12)) == visible:
                return
            if monotonic() >= deadline:
                raise ValueError(f"Wrong Pen visibility after {step}.")
            sleep(0.02)

    check_pen("scroll", True)
    choose("Undo")
    check_pen("undo", False)
    choose("Redo")
    check_pen("redo", True)
    image = save(cap, force_focus=False)
    if image[:2] != (width * scale, (height + 60) * scale):
        raise ValueError(f"The first pen stroke prevented scroll capture: {image[:2]}")
    require_orange(image, "Pen before scroll capture", (90, 74, 190, 86))
    print("PASS draw first, then start scroll capture with the same pen", flush=True)

    # Start with a new reference at the current offset. The same pixel rows
    # must survive drawing, scrolling down, rewinding, undo and redo.
    reference = save(freeze(height + 140))
    cap = freeze()
    start_scroll()
    pointer_events.clear()
    choose("Pen")
    option(ORANGE_COLUMN)
    start = (x+80, y+80)
    end = (x+210, y+80)
    if mode == "anywhere":
        # Hold the button still. Only the content below the pen moves.
        phase = tmp / "pen-phase"
        with subprocess.Popen([probe, "mouse"], env={
            **os.environ, "PATH_MODE": "drag-region",
            "PATH_POINTS": f"{start[0]},{start[1]};{end[0]},{end[1]}",
            "PATH_DURATION_MS": "100", "PATH_HOLD_BEFORE_RELEASE_MS": "1000",
            "MASK_PROBE_PHASE_PATH": str(phase),
        }) as drag:
            while drag.poll() is None and (not phase.exists() or phase.read_text() != "holding"):
                sleep(0.01)
            if drag.poll() is not None:
                raise ValueError("Pen drag finished before scrolling")
            scroll_with_tool(end, 10)
        if drag.returncode:
            raise ValueError("Pen drag failed")
    else:
        edge.drag(probe, start, end)
        scroll_with_tool(end, 10)

    choose("Mosaic")
    option(2)
    edge.drag(probe, (x+62, y+151), (x+230, y+210))
    scroll_with_tool((center_x, center_y), 10)
    if artifacts:
        overlay_sample("scroll-mosaic")
    mask_path = tmp / "live-mask.png"
    subprocess.run(["/usr/sbin/screencapture", "-x", f"-R{x+80},{y+102},124,36", mask_path], check=True)
    _, _, channels, rows = pixels(mask_path)
    if any(max(row[c::channels]) > 8 for row in rows for c in range(3)):
        raise ValueError("The live mask did not stay over the same rows while scrolling")
    scroll_with_tool((center_x, center_y), -10, count=12)
    choose("Undo")
    choose("Redo")
    if "clicked" in pointer_events:
        raise ValueError("A drawing click reached the source page")
    image = save(cap, force_focus=False)
    channels = image[2]
    if image[:2] != (width * scale, 270 * scale):
        raise ValueError(f"Rewind did not stop at the last annotation: {image[:2]}")
    require_orange(image, "Pen", (90, 74, 190, 86))
    if mode == "anywhere":
        require_orange(image, "Pen held while scrolling", (206, 106, 214, 132))
    for j, (old, new) in enumerate(zip(reference[3], image[3])):
        if 70*scale <= j < 150*scale:
            continue
        if j >= 211*scale:
            left, right = 62*scale*channels, 230*scale*channels
            if any(any(new[left+c:right:channels]) for c in range(3)):
                raise ValueError(f"Solid mask missing at row {j}")
            old, new = old[:left]+old[right:], new[:left]+new[right:]
        if old != new:
            raise ValueError(f"Drawing or stitching changed unrelated pixels at row {j}")
    print("PASS live pen, mosaic, undo/redo and rewind to the last annotated row", flush=True)

    reference = save(freeze(height + 120))
    cap = freeze()
    start_scroll()
    pointer_events.clear()
    choose("Text")
    mouse(probe, "click-point", x+92, y+42)
    key('keystroke "Rust"')
    option(ORANGE_COLUMN)
    scroll_with_tool((center_x, center_y), 10)
    key("key code 36")
    choose("Spotlight")
    option(ORANGE_COLUMN)
    edge.drag(probe, (x+46, y+60), (x+310, y+194))
    scroll_with_tool((center_x, center_y), 10)
    edge.system_events("key code 36")
    # Entering review must preserve the viewport and the annotation history.
    choose("Undo")
    choose("Redo")
    image = save(cap, force_focus=False)
    if image[:2] != reference[:2]:
        raise ValueError(f"Text or spotlight stopped capture early: {image[:2]}")
    require_orange(image, "Text while scrolling", (86, 38, 168, 78))
    require_orange(image, "Spotlight while scrolling", (90, 119, 260, 124))
    middle = 125 * scale * image[2]
    for row in range(130 * scale, 240 * scale):
        if image[3][row][middle:middle+3] != reference[3][row][middle:middle+3]:
            raise ValueError(f"Spotlight moved from the annotated rows at {row}")
    if image[3][-1] == reference[3][-1]:
        raise ValueError("Spotlight did not cover rows added after the edit")
    print("PASS live text and spotlight, then undo/redo in review", flush=True)


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("app",type=Path)
    parser.add_argument("--probe",type=Path)
    parser.add_argument("--artifacts",type=Path,help="Empty directory for synthetic exports and debug images")
    parser.add_argument("--scroll-only",action="store_true")
    parser.add_argument("--scroll-anywhere", action="store_true",
                        help="Require wheel forwarding with existing macOS event-posting access")
    args=parser.parse_args()
    protect_desktop()
    subprocess.run([sys.executable,edge.LIB/"session-unlocked.py"],check=True)
    probe=args.probe or Path(subprocess.check_output([edge.LIB/"desktop-probe.sh","path"],text=True).strip())
    procs=[]
    if args.artifacts:
        args.artifacts.mkdir(parents=True, exist_ok=True)
        if any(args.artifacts.iterdir()): raise ValueError("The artifacts directory must be empty.")
    with (nullcontext(args.artifacts.resolve()) if args.artifacts else tempfile.TemporaryDirectory(prefix="rsnap-edit-scroll-")) as directory:
        tmp=Path(directory)
        prefs=dict(outputDirectory=tmp,outputNaming="sequence",showCutMarker="NO",
                   outputFilenamePrefix="edit",hudGlassEnabled="YES",hudGlassMode="liquid_glass",toolbarPlacement="bottom",captureFrameEffectEnabled="NO")
        with edge.smoke_host(args.app.resolve(), prefs) as (app, overrides):
            try:
                exercise(app,probe.resolve(),tmp,procs,overrides,args.scroll_only,args.scroll_anywhere,args.artifacts)
            finally:
                for proc in reversed(procs):
                    proc.terminate()
                    proc.wait()


if __name__=="__main__":
    main()
