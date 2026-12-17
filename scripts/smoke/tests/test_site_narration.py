"""Check the English captions against the audio in each published video. Requires FFmpeg."""
from array import array
from pathlib import Path
import shutil
import subprocess
import sys
import unittest


MEDIA = Path(__file__).resolve().parents[3] / "site" / "media"
RATE = 8000
PCM = "s16le" if sys.byteorder == "little" else "s16be"


def sample_index(timestamp):
    seconds = 0
    for field in timestamp.split(":"):
        seconds = seconds * 60 + float(field)
    return round(seconds * RATE)


@unittest.skipUnless(shutil.which("ffmpeg"), "FFmpeg is required to decode site videos")
class SiteNarrationTests(unittest.TestCase):
    def test_audio_during_each_caption(self):
        for name in ("rsnap-demo", "rsnap-collapse", "scroll"):
            with self.subTest(video=name):
                decoded = subprocess.run([
                    "ffmpeg", "-v", "error", "-i", MEDIA / f"{name}.mp4", "-map", "0:a:0",
                    "-ac", "1", "-ar", str(RATE), "-f", PCM, "-",
                ], capture_output=True)
                self.assertEqual(decoded.returncode, 0, decoded.stderr.decode(errors="replace"))
                audio = array("h", decoded.stdout)
                captions = (MEDIA / f"{name}-en.vtt").read_text(encoding="utf-8")
                cues = [line for line in captions.splitlines() if "-->" in line]
                self.assertTrue(cues, "Missing caption cues")
                for cue in cues:
                    with self.subTest(cue=cue):
                        start, _, end = cue.split()[:3]
                        samples = audio[sample_index(start):sample_index(end)]
                        # Count 50 ms windows above -40 dBFS. Allow pauses but reject
                        # isolated clicks and brief spillover from adjacent sentences.
                        step = RATE // 20
                        active = 0
                        for i in range(0, len(samples), step):
                            window = samples[i:i + step]
                            if sum(x * x for x in window) > len(window) * 328 ** 2:
                                active += len(window)
                        self.assertGreater(active, len(samples) * 0.15, "Missing narration")


if __name__ == "__main__":
    unittest.main()
