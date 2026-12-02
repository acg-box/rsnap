#!/usr/bin/env python3
"""Check the active console session before sending desktop input."""
import plistlib
import subprocess


def check():
    root = plistlib.loads(subprocess.check_output(["/usr/sbin/ioreg", "-n", "Root", "-d1", "-a"]))
    if isinstance(root, list):
        root = root[0]
    if not any(user.get("kCGSSessionOnConsoleKey") and not user.get("CGSSessionScreenIsLocked")
               for user in root.get("IOConsoleUsers", [])):
        raise SystemExit("Unlock the macOS desktop to run the interactive test.")


if __name__ == "__main__":
    check()
