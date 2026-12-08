#!/usr/bin/env python3
"""Exercise GPUI annotation and scroll controls and compare the exported pixels."""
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

spec = importlib.util.spec_from_file_location("edge_driver", Path(__file__).with_name("native-drag-edges-macos.py"))
edge = importlib.util.module_from_spec(spec)
spec.loader.exec_module(edge)
TOOLS = "Pointer Pen Arrow Text Mosaic Spotlight Undo Redo Center Scroll OCR Copy Save".split()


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


def exercise(app, probe, tmp, processes, prefs, scroll_only):
    offsets, pointer_events = [], []

    def record_fixture(line):
        if line.startswith("offsetY="):
            offsets.append(float(line[8:]))
        elif line.startswith("pointer="):
            pointer_events.append(line[8:].strip())

    (w, h, scale), events, process = edge.start_session(app, processes, prefs, ["scroll-background"], probe, record_fixture)
    scale = int(scale)
    x, y, width, height = min(252, max(0, int(w)-528)) + 40, 140, 440, 240
    button_y = y + height + 10 * (30 / 34) + 15
    seq = 0

    def key(command):
        edge.system_events(f"tell {process}\nset frontmost to true\n{command}\nend tell")

    def freeze(rows=height):
        edge.system_events("key code 7 using {control down, option down, shift down}")
        cap = edge.await_match(events, r"captureID=(\d+) event=capture_timing\.start_capture ")[1]
        edge.drag(probe, (x,y), (x+width,y+rows))
        edge.await_match(events, rf"captureID={cap} event=capture_timing\.frozen_first_display_handoff .*frozenSelectionEditable=true")
        return cap

    def save(cap, force_focus=True):
        nonlocal seq
        command = "key code 1 using command down"
        if force_focus:
            key(command)
        else:
            edge.system_events(command)
        edge.await_match(events, rf"captureID={cap} event=capture\.teardown ")
        seq += 1
        return pixels(tmp / f"edit-{seq:04}.png")

    reference = save(freeze(min(int(h)-y-60, height+480)))
    if reference[0] != width*scale or reference[1] <= (height+100)*scale:
        raise ValueError("Reference capture cannot cover the scrolling document.")
    base = (reference[0], height*scale, reference[2], reference[3][:height*scale])
    cap = freeze()
    tools = toolbar_buttons(x, width)

    def choose(tool):
        mouse(probe, "click-point", tools[tool], button_y)

    for name in [] if scroll_only else ["Pen", "Undo", "Redo", "Arrow", "Text", "Mosaic", "Spotlight"]:
        if name != "Pen":
            cap = freeze()
        choose("Pen" if name in ["Undo","Redo"] else name)
        if name == "Text":
            mouse(probe, "click-point", x+92, y+98)
            key('keystroke "Rust"\nkey code 36')
        else:
            edge.drag(probe,(x+76,y+60),(x+275,y+161))
        if name in ["Undo","Redo"]:
            key("key code 6 using command down")
        if name == "Redo":
            key("key code 6 using {command down, shift down}")
        image = save(cap)
        if name == "Undo":
            if not rgba_equal(base,image):
                raise ValueError("Undo did not restore the complete source image.")
        elif name == "Redo":
            if not rgba_equal(pen,image):
                raise ValueError("Redo did not reproduce the saved pen stroke.")
        else:
            count, bounds = difference(base,image)
            l,t,r,b = [v/scale for v in bounds]
            if name == "Spotlight":
                if (l,t,r,b) != (0,0,width-1/scale,height-1/scale):
                    raise ValueError(f"Spotlight did not dim the exterior: {bounds}")
                middle=(110*scale)*image[2]
                if image[3][90*scale][middle:middle+3] != base[3][90*scale][middle:middle+3]:
                    raise ValueError("Spotlight dimmed the selected interior.")
            elif name=="Text":
                if not (55<l<115 and 65<t<120 and r<300 and b<160 and count>20):
                    raise ValueError(f"Text misplaced: {bounds}")
            elif not (55<l<110 and 40<t<87 and 244<r<302 and 135<b<184):
                raise ValueError(f"{name} misplaced: {bounds}")
            if name=="Pen":
                pen=image
        print(f"PASS {name}",flush=True)

    if not scroll_only:
        cap = freeze()
    center_x, center_y = x + width // 2, y + height // 2
    mouse(probe, "waypoints", center_x, center_y)
    pointer_events.clear()
    edge.system_events("key code 1")
    edge.await_match(events, rf"captureID={cap} event=capture\.scroll_capture_started ")
    mouse(probe, "waypoints", center_x - 40, center_y)
    mouse(probe, "click-point", center_x, center_y)
    initial_offset = offsets[-1] if offsets else 0
    last_offset = initial_offset
    def wheel(point, delta):
        subprocess.run([probe, "wheel"], check=True, env={
            **os.environ, "SCROLL_POINT": f"{point[0]},{point[1]}", "SCROLL_COUNT": "6",
            "SCROLL_DELTA_Y": str(delta), "SCROLL_INTERVAL_MS": "34",
        })
        sleep(0.2)
        if pointer_events:
            raise ValueError(f"The fixture received pointer events during scroll capture: {pointer_events}")

    for name, point in (
        ("inside the selection", (center_x, center_y)),
        ("over the toolbar", (center_x, button_y)),
        ("outside the selection", (12, center_y)),
    ):
        wheel(point, 10)
        if not offsets or offsets[-1] <= last_offset:
            raise ValueError(f"Wheel input {name} did not scroll the fixture: {offsets}")
        last_offset = offsets[-1]

    wheel((12, center_y), -10)
    if offsets[-1] >= last_offset:
        raise ValueError(f"Upward wheel input outside the selection did not rewind the fixture: {offsets}")

    stitched = save(cap, force_focus=False)
    expected_height = base[1] + round((last_offset - initial_offset) * scale)
    if stitched[:2] != (base[0], expected_height):
        raise ValueError(f"Expected {base[0]}x{expected_height} from the fixture, got {stitched[:2]}")
    if stitched[3]!=reference[3][:stitched[1]]:
        bad=next(i for i,(a,b) in enumerate(zip(stitched[3],reference[3])) if a!=b)
        raise ValueError(f"Scroll seam or wrong row at pixel y={bad}, height={stitched[1]}")
    print(f"PASS scroll {base[0]}x{base[1]} -> {stitched[0]}x{stitched[1]}, every pixel matches the independent reference",flush=True)


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("app",type=Path)
    parser.add_argument("--probe",type=Path)
    parser.add_argument("--artifacts",type=Path,help="Empty directory for synthetic exports and debug images")
    parser.add_argument("--scroll-only",action="store_true")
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
        prefs=dict(outputDirectory=tmp,captureHotkey="Control-Option-Shift-X",outputNaming="sequence",
                   outputFilenamePrefix="edit",hudGlassEnabled="YES",hudGlassMode="liquid_glass",toolbarPlacement="bottom",captureFrameEffectEnabled="NO")
        with edge.smoke_host(args.app.resolve(), prefs) as (app, overrides):
            try:
                exercise(app,probe.resolve(),tmp,procs,overrides,args.scroll_only)
            finally:
                for proc in reversed(procs):
                    proc.terminate()
                    proc.wait()


if __name__=="__main__":
    main()
