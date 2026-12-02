"""Test desktop handoff without synthesizing input or opening any windows."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from time import monotonic, sleep

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "lib"))
from desktop_session import COMMAND, KEY_DOWN, TAB, run_owned, wants_control


class DesktopSessionTests(unittest.TestCase):
    def test_input(self):
        def wants(kind, modifiers=0, key=0, source=0):
            return wants_control(kind, None, lambda _: modifiers, lambda _, f: {9: key, 45: source}[f])

        self.assertTrue(wants(KEY_DOWN, key=53, source=1))
        self.assertTrue(wants(KEY_DOWN, COMMAND, TAB))
        self.assertFalse(wants(KEY_DOWN, key=TAB))
        self.assertFalse(wants(KEY_DOWN, COMMAND, 1))  # The test saves with Command-S.
        for kind in (1, 5, 22):
            self.assertTrue(wants(kind, source=1))
            self.assertFalse(wants(kind, source=0))
        self.assertTrue(wants(0xFFFFFFFE))  # Observer timeout.

    def test_cancel_stops_the_complete_group(self):
        idle = subprocess.Popen(["sleep", "15"], start_new_session=True)
        try:
            with tempfile.TemporaryDirectory() as tmp:
                marker = Path(tmp) / "child"
                command = [sys.executable, "-c", "import os,sys,time,subprocess;"
                           "p=subprocess.Popen(['sleep','15']);"
                           "open(sys.argv[1],'w').write(str(p.pid));time.sleep(15)", str(marker)]
                deadline = monotonic() + 3

                def cancel():
                    if monotonic() > deadline:
                        self.fail("Test worker did not start")
                    sleep(0.005)
                    return marker.exists() and bool(marker.read_text())

                self.assertEqual(run_owned(command, cancel), 130)
                with self.assertRaises(ProcessLookupError):
                    os.kill(int(marker.read_text()), 0)
                self.assertIsNone(idle.poll())
        finally:
            idle.terminate()
            idle.wait()


if __name__ == "__main__":
    unittest.main()
