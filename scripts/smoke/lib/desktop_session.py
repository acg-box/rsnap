"""Run a desktop test in an owned process group. Command-Tab releases the desktop."""
import ctypes as C
from contextlib import contextmanager
import os
from pathlib import Path
import signal
import subprocess
import sys
from time import monotonic, sleep


def protect_desktop():
    if not os.environ.get("RSNAP_DESKTOP_SUPERVISOR"):
        os.execv(sys.executable, [sys.executable, __file__, sys.executable, *sys.argv])
    # Run Python cleanup for test resources after the supervisor stops the group.
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(130))


def stop_group(group, sig):
    try:
        os.killpg(group, sig)
        return True
    except ProcessLookupError:
        return False
    except PermissionError:
        if sig == 0:
            # Darwin can retain a process group briefly while reaping its last member.
            return True
        raise


def run_owned(command, poll):
    interrupted = False

    def cancel(*_):
        nonlocal interrupted
        interrupted = True

    for sig in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        signal.signal(sig, cancel)
    child = subprocess.Popen(command, start_new_session=True,
                             env=dict(os.environ, RSNAP_DESKTOP_SUPERVISOR=str(os.getpid())))
    try:
        while not interrupted and child.poll() is None:
            interrupted = poll() or interrupted
        if interrupted:
            print("Desktop test interrupted. Releasing the desktop.", file=sys.stderr)
            return 130
        return child.returncode
    finally:
        if stop_group(child.pid, signal.SIGTERM):
            deadline = monotonic() + 1
            while monotonic() < deadline:
                child.poll()
                if not stop_group(child.pid, 0):
                    break
                sleep(0.01)
            else:
                stop_group(child.pid, signal.SIGKILL)
        child.wait()


KEY_DOWN = 10
COMMAND = 1 << 20
TAB = 48
POINTER_EVENTS = (1, 3, 5, 6, 7, 22, 25, 27)


def wants_control(kind, event, flags, field):
    if kind == KEY_DOWN or kind in POINTER_EVENTS:
        # Device input uses the HID state. Test input uses the session source.
        if field(event, 45) == 1:
            return True
        return kind == KEY_DOWN and bool(flags(event) & COMMAND) and field(event, 9) == TAB
    # WindowServer disabled the observer. Stop the test while it is unavailable.
    return True


@contextmanager
def desktop_switch():
    from window_list import cf, cg, function, ptr, release
    callback_type = C.CFUNCTYPE(ptr, ptr, C.c_uint32, ptr, ptr)
    flags = function(cg, "CGEventGetFlags", C.c_uint64, ptr)
    field = function(cg, "CGEventGetIntegerValueField", C.c_int64, ptr, C.c_uint32)
    cancelled = False

    @callback_type
    def observe(_proxy, kind, event, _context):
        nonlocal cancelled
        cancelled |= wants_control(kind, event, flags, field)
        return event

    create = function(cg, "CGEventTapCreate", ptr, C.c_uint32, C.c_uint32, C.c_uint32,
                      C.c_uint64, callback_type, ptr)
    mask = sum(1 << kind for kind in (*POINTER_EVENTS, KEY_DOWN))
    # Check without prompting or starting any test windows.
    if not function(cg, "CGPreflightListenEventAccess", C.c_bool)():
        raise SystemExit("Desktop test skipped. The app-switch observer is unavailable.")
    tap = create(1, 0, 1, mask, observe, None)  # Session, head insert, listen only.
    if not tap:
        raise SystemExit("Desktop test skipped. Could not observe app switching.")
    source = function(cf, "CFMachPortCreateRunLoopSource", ptr, ptr, ptr, C.c_long)(None, tap, 0)
    loop = function(cf, "CFRunLoopGetCurrent", ptr)()
    mode = ptr.in_dll(cf, "kCFRunLoopDefaultMode")
    function(cf, "CFRunLoopAddSource", None, ptr, ptr, ptr)(loop, source, mode)
    run = function(cf, "CFRunLoopRunInMode", C.c_int, ptr, C.c_double, C.c_bool)

    def poll():
        run(mode, 0.016, True)
        return cancelled

    try:
        yield poll
    finally:
        function(cf, "CFMachPortInvalidate", None, ptr)(tap)
        release(source)
        release(tap)


if __name__ == "__main__":
    if len(sys.argv) < 2:
        sys.exit(f"Usage: {Path(__file__).name} COMMAND [ARG ...]")
    with desktop_switch() as poll:
        sys.exit(run_owned(sys.argv[1:], poll))
