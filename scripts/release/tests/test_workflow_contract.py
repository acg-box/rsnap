#!/usr/bin/env python3
"""Static regression checks for the supported CI and tag-release shape."""

from __future__ import annotations

import subprocess
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[3]


class WorkflowContractTests(unittest.TestCase):
	def test_only_release_and_site_deployment_run_in_actions(self) -> None:
		directory = ROOT / ".github/workflows"
		self.assertEqual({p.name for p in directory.glob("*.y*ml")}, {"pages.yml", "release.yml"})
		release = (directory / "release.yml").read_text(encoding="utf-8")
		self.assertIn("  push:\n    tags:", release)
		self.assertNotRegex(release, r"(?m)^\s*(branches|schedule|workflow_dispatch):")
		pages = (directory / "pages.yml").read_text(encoding="utf-8")
		self.assertIn("    branches:\n      - main\n    paths:", pages)
		self.assertIn('"site/**"', pages)

	def test_workflows_do_not_run_on_pull_requests(self) -> None:
		for path in (ROOT / ".github/workflows").glob("*.y*ml"):
			with self.subTest(workflow=path.name):
				self.assertNotRegex(path.read_text(encoding="utf-8"), r"(?m)^\s*(pull_request(?:_target)?|merge_group):")

	def test_pages_preview_is_manual_and_does_not_deploy(self) -> None:
		workflow = (ROOT / ".github/workflows/pages.yml").read_text(encoding="utf-8")
		self.assertIn("workflow_dispatch:\n    inputs:\n      preview:", workflow)
		self.assertIn("if: inputs.preview", workflow)
		self.assertIn("if: ${{ !inputs.preview }}", workflow.split("  deploy:", 1)[1])

	def test_release_permissions_and_jobs_are_minimal(self) -> None:
		workflow = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
		self.assertIn("permissions:\n  contents: read", workflow)
		self.assertEqual(workflow.count("contents: write"), 1)
		self.assertEqual(workflow.count("runs-on: xcode-27"), 1)
		self.assertNotIn("workflow_dispatch", workflow)
		self.assertNotIn("Release Preparation", workflow)
		self.assertNotIn("Release Dry Run", workflow)
		source = workflow.split("  source:", 1)[1].split("  build-macos:", 1)[0]
		self.assertIn("cargo make check-deps", source)
		self.assertIn("needs: source", workflow)
		self.assertIn("needs: [source, build-macos]", workflow)
		self.assertIn("environment:\n      name: release", workflow)
		for secret in (
			"ACG_MACOS_DEVELOPER_ID_APPLICATION_P12_BASE64",
			"ACG_MACOS_DEVELOPER_ID_APPLICATION_P12_PASSWORD",
			"ACG_MACOS_NOTARY_API_KEY_ID",
			"ACG_MACOS_NOTARY_API_ISSUER_ID",
			"ACG_MACOS_NOTARY_API_PRIVATE_KEY_P8",
		):
			self.assertIn(f"secrets.{secret}", workflow)
		self.assertIn(
			"SPARKLE_PRIVATE_ED_KEY: ${{ secrets.RSNAP_SPARKLE_PRIVATE_ED_KEY }}",
			workflow,
		)
		self.assertNotIn("secrets.SPARKLE_PRIVATE_ED_KEY", workflow)
		self.assertNotIn("APPLE_DEVELOPER_ID_APPLICATION", workflow)
		self.assertNotIn("APPLE_NOTARY_", workflow)
		self.assertLess(workflow.index("scripts/build_and_run.sh stage"), workflow.index("secrets."))
		self.assertIn("retention-days: 7", workflow)
		self.assertIn("cargo make test-macos-release", workflow)
		self.assertIn("scripts/release/package-macos.sh", workflow)
		self.assertEqual(
			workflow.count("node scripts/release/validate-release-source.ts"),
			3,
		)
		self.assertIn("node scripts/release/publish-github-release.ts", workflow)
		self.assertNotIn("publish-github-release.py", workflow)
		self.assertIn("concurrency:\n  group: release\n  cancel-in-progress: false", workflow)

	def test_release_references_use_the_canonical_repository(self) -> None:
		pattern = r"""(github\.com[/:](repos/)?|CANONICAL_REPOSITORY *= *['"])[[:alnum:]-]+/rsnap([^[:alnum:]_-]|$)"""
		references = subprocess.check_output(
			["git", "-C", str(ROOT), "grep", "-nEo", pattern],
			text=True,
		)
		for reference in references.splitlines():
			self.assertRegex(reference, r"(?<![a-zA-Z0-9-])acg-box/rsnap")


if __name__ == "__main__":
	unittest.main()
