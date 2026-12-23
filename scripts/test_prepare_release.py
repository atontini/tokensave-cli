"""Exercise changelog promotion in a disposable checkout."""

import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


class PrepareReleaseTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        self.script = root / "scripts" / "prepare-release.py"
        self.script.parent.mkdir()
        self.script.write_bytes(Path(__file__).with_name(self.script.name).read_bytes())
        self.changelog = root / "CHANGELOG.md"

    def run_script(self):
        return subprocess.run(
            [sys.executable, str(self.script), "8.0.0"],
            check=True,
            capture_output=True,
            text=True,
        ).stdout

    def promote(self, entries, existing):
        self.changelog.write_text(
            "# Changelog\n\n## [Unreleased]\n\n" + entries + "\n\n" + existing,
            encoding="utf-8",
        )
        summary = self.run_script()
        result = self.changelog.read_text(encoding="utf-8")
        self.run_script()
        self.assertEqual(self.changelog.read_text(encoding="utf-8"), result)
        self.assertEqual(result.count("[8.0.0]:"), 1)
        before, after = result.split("## [8.0.0] - ")
        self.assertEqual(before.rstrip(), "# Changelog\n\n## [Unreleased]")
        return summary, after

    def test_unsectioned_entries_reach_an_existing_release(self):
        entries = "- Keep settings.\n  Across platforms.\n* Retain aliases."
        summary, body = self.promote(
            entries, "## [8.0.0] - 2026-12-18\n\nRelease notes.\n"
        )
        self.assertIn("merged 2 Unreleased entries", summary)
        self.assertIn("2026-12-18\n\nRelease notes.\n\n" + entries, body)

    def test_leading_notes_and_subsections_both_survive(self):
        entries = "Migration notes.\n\n- Keep settings.\n\n### Fixed\n\n- Keep paths."
        existing = "## [8.0.0] - 2026-12-18\n\n### Fixed\n\n- First fix.\n\n## [7.0.0]\n\nOlder.\n"
        summary, body = self.promote(entries, existing)
        self.assertIn("merged 2 Unreleased entries", summary)
        self.assertIn(
            "2026-12-18\n\nMigration notes.\n\n- Keep settings.\n\n### Fixed", body
        )
        self.assertEqual(body.count("### Fixed"), 1)
        self.assertIn("- First fix.\n\n- Keep paths.\n\n## [7.0.0]\n\nOlder.", body)

    def test_prose_before_first_heading_survives(self):
        _, body = self.promote(
            "Upgrade first.\n\n### Added\n\n- New tool.", "## [8.0.0] - 2026-12-18\n"
        )
        self.assertIn("Upgrade first.\n\n### Added\n\n- New tool.", body)

    def test_rename_preserves_unsectioned_notes(self):
        _, body = self.promote("- Keep settings.", "")
        self.assertIn("- Keep settings.", body)

    def test_no_entries_leaves_template_untouched(self):
        template = "# Changelog\n\n## [Unreleased]\n\n### Fixed\n\n## [8.0.0]\n"
        self.changelog.write_text(template, encoding="utf-8")
        self.run_script()
        self.assertEqual(self.changelog.read_text(encoding="utf-8"), template)

    def test_prose_only_note_is_promoted(self):
        _, body = self.promote("Upgrade the index first.", "## [8.0.0] - 2026-12-18\n")
        self.assertIn("Upgrade the index first.", body)

    def test_entry_stays_above_a_multiword_heading(self):
        existing = "## [8.0.0] - 2026-12-18\n\n### Migration notes\n\n- Reindex.\n"
        _, body = self.promote("- Keep settings.", existing)
        self.assertLess(
            body.index("- Keep settings."), body.index("### Migration notes")
        )

    def test_link_references_are_not_content(self):
        template = (
            "# Changelog\n\n## [8.0.0]\n\n- Done.\n\n## [Unreleased]\n\n"
            "[7.0.0]: https://example.com\n"
        )
        self.changelog.write_text(template, encoding="utf-8")
        self.run_script()
        self.assertEqual(self.changelog.read_text(encoding="utf-8"), template)

    def test_code_block_with_a_heading_like_line_stays_whole(self):
        code = "```bash\n### Check the index\ntokensave status\n```"
        existing = "## [8.0.0] - 2026-12-18\n\n### Fixed\n\n- Old.\n\n### Added\n\n- New.\n"
        _, body = self.promote(f"### Fixed\n\n- Run:\n\n{code}", existing)
        self.assertIn(code, body)
        self.assertLess(body.index(code), body.index("### Added"))

    def test_indented_fence_marker_does_not_hide_the_release(self):
        existing = "## [8.0.0] - 2026-12-18\n\n### Fixed\n\n- Old.\n"
        _, body = self.promote("### Fixed\n\n- Example:\n\n      ```bash", existing)
        self.assertEqual(self.changelog.read_text(encoding="utf-8").count("## [8.0.0]"), 1)
        self.assertIn("- Example:", body)

    def test_code_block_on_a_list_marker_line_does_not_hide_the_release(self):
        existing = "## [8.0.0] - 2026-12-18\n\nNotes.\n"
        for end in ("\n   ```", ""):
            entries = "1. Stop it.\n2. ```sh\n   # restart" + end
            _, body = self.promote(entries, existing)
            self.assertIn(entries, body)
            self.assertIn("Notes.", body)

    def test_deeper_closing_fence_does_not_hide_the_release(self):
        existing = "## [8.0.0] - 2026-12-18\n\n### Fixed\n\n- Old.\n"
        entry = "### Fixed\n\n- Run:\n\n  ```bash\n  tokensave status\n    ```"
        self.promote(entry, existing)
        self.assertEqual(self.changelog.read_text(encoding="utf-8").count("## [8.0.0]"), 1)

    def test_heading_in_a_comment_does_not_split_it(self):
        comment = "<!--\n### Migration notes\n-->"
        existing = "## [8.0.0] - 2026-12-18\n\n### Added\n\n- Old.\n\n### Migration notes\n\n- Reindex.\n"
        _, body = self.promote(f"### Added\n\n- New.\n\n{comment}", existing)
        self.assertIn(comment, body)
        self.assertLess(body.index("-->"), body.index("- Reindex."))

    def test_comment_is_not_content(self):
        for body in ("<!-- Add notes here -->", "<!--\nAdd notes\n- here\n-->\n\n### Fixed"):
            text = f"# Changelog\n\n## [Unreleased]\n\n{body}\n\n## [7.0.0]\n\nOld.\n"
            self.changelog.write_text(text, encoding="utf-8")
            self.assertIn("nothing to do", self.run_script())
            self.assertEqual(self.changelog.read_text(encoding="utf-8"), text)

    def test_two_line_link_reference_is_not_content(self):
        text = "# Changelog\n\n## [Unreleased]\n\n[upgrade]:\n  https://example.com\n"
        self.changelog.write_text(text, encoding="utf-8")
        self.run_script()
        self.assertEqual(self.changelog.read_text(encoding="utf-8"), text)

    def test_indented_comment_marker_does_not_hide_the_release(self):
        existing = "## [8.0.0] - 2026-12-18\n\n### Fixed\n\n- Old.\n"
        entry = "### Fixed\n\n    <!-- example\n\n- Keep settings."
        self.promote(entry, existing)
        self.assertEqual(self.changelog.read_text(encoding="utf-8").count("## [8.0.0]"), 1)

    def test_entry_after_a_shortcut_link_is_content(self):
        existing = "## [8.0.0] - 2026-12-18\n\n### Fixed\n\n- Old.\n"
        _, body = self.promote("### Fixed\n\n[Upgrade]:\n- Keep settings.", existing)
        self.assertIn("- Keep settings.", body)
