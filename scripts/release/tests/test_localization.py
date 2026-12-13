"""Check the macOS string catalog without Xcode."""
import json
from pathlib import Path
import re
import unittest


APP = Path(__file__).resolve().parents[3] / "apps/rsnap"
LANGUAGES = {"en", "zh-Hans", "zh-Hant", "ja", "ko", "es", "fr", "de"}


class LocalizationTests(unittest.TestCase):
    def test_catalog(self):
        catalog = json.loads((APP / "assets/Localizable.xcstrings").read_text(encoding="utf-8"))
        self.assertEqual(catalog["sourceLanguage"], "en")
        # Xcode cannot extract the t! calls from Rust sources.
        keys = {
            json.loads(literal)
            for path in (APP / "src").rglob("*.rs")
            for literal in re.findall(r'\bt!\(\s*("(?:[^"\\]|\\.)*")', path.read_text(encoding="utf-8"))
        }
        self.assertEqual(keys, set(catalog["strings"]))
        for key, entry in catalog["strings"].items():
            translations = entry["localizations"]
            self.assertEqual(set(translations), LANGUAGES, key)
            self.assertEqual(translations["en"]["stringUnit"]["value"], key)
            for language, translation in translations.items():
                with self.subTest(key=key, language=language):
                    unit = translation["stringUnit"]
                    self.assertEqual(unit["state"], "translated")
                    self.assertTrue(unit["value"].strip())
                    self.assertCountEqual(
                        re.findall(r"{\w+}", key), re.findall(r"{\w+}", unit["value"])
                    )
