import argparse
import hashlib
import json
from pathlib import Path
import tempfile
import unittest

from upgrade_smoke import (
    LATEST, RELEASE_LIST, Release, fixture_routes, legacy_release_target, release_version, version_key,
)


PLATFORM = "x86_64-linux"
STABLE = "v7.19.1"
RC5 = "v8.0.0-rc.5"
RC6 = "v8.0.0-rc.6"


class PrereleaseUpgradeTest(unittest.TestCase):
    def make_release(self, tag, filename):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        directory = Path(temp.name)
        contents = b"example archive"
        (directory / filename).write_bytes(contents)
        digest = hashlib.sha256(contents).hexdigest()
        (directory / "SHA256SUMS").write_text(f"{digest}  {filename}\n", encoding="utf-8")
        return Release(tag, PLATFORM, directory)

    def test_numeric_candidate_order_and_stable_precedence(self):
        tags = [STABLE, RC5, RC6, "v8.0.0-rc.10", "v8.0.0"]
        self.assertEqual(sorted(reversed(tags), key=version_key), tags)
        for tag in tags:
            self.assertEqual(release_version(tag), tag)
        with self.assertRaises(argparse.ArgumentTypeError):
            release_version("v8.0.0-rc.01")

    def test_candidate_metadata_and_no_opt_in_have_separate_channels(self):
        previous = self.make_release(RC5, "tokensave-beta-v8.0.0-rc.5-x86_64-linux.tar.gz")
        candidate = self.make_release(RC6, "tokensave-beta-v8.0.0-rc.6-x86_64-linux.tar.gz")
        routes = fixture_routes(previous, candidate, STABLE, "no-opt-in", True)
        self.assertEqual(set(routes), {LATEST, RELEASE_LIST})
        stable = json.loads(routes[LATEST][1])
        self.assertEqual(stable["tag_name"], STABLE)
        self.assertIs(stable["prerelease"], False)
        [listed] = json.loads(routes[RELEASE_LIST][1])
        self.assertEqual(listed["tag_name"], RC6)
        self.assertIs(listed["prerelease"], True)
        self.assertEqual(listed["assets"][0]["name"], candidate.archive.name)

    def test_missing_candidate_archive_does_not_offer_cargo_fallback(self):
        previous = self.make_release(STABLE, "tokensave-v7.19.1-x86_64-linux.tar.gz")
        candidate = self.make_release(RC6, "tokensave-beta-v8.0.0-rc.6-x86_64-linux.tar.gz")
        routes = fixture_routes(previous, candidate, STABLE, "no-archive-auto", True)
        listed = json.loads(routes[RELEASE_LIST][1])
        self.assertEqual(listed[0]["assets"][0]["name"], candidate.archive.name)
        selected = json.loads(routes[candidate.tag_route][1])
        self.assertEqual([asset["name"] for asset in selected["assets"]], ["SHA256SUMS"])
        self.assertEqual(
            set(routes),
            {LATEST, RELEASE_LIST, candidate.tag_route,
             previous.tag_route, previous.sums_route, previous.archive_route},
        )

    def test_missing_current_manifest_exposes_no_candidate_download_route(self):
        previous = self.make_release(RC5, "tokensave-beta-v8.0.0-rc.5-x86_64-linux.tar.gz")
        candidate = self.make_release(RC6, "tokensave-beta-v8.0.0-rc.6-x86_64-linux.tar.gz")
        routes = fixture_routes(previous, candidate, STABLE, "no-previous-manifest", True)
        self.assertEqual(set(routes), {LATEST, RELEASE_LIST, previous.tag_route})
        installed = json.loads(routes[previous.tag_route][1])
        self.assertEqual([asset["name"] for asset in installed["assets"]], [previous.archive.name])

    def test_legacy_git_hub_paths_match_only_the_releases_namespace(self):
        self.assertEqual(
            legacy_release_target("/repos/aovestdipaperino/tokensave/releases?per_page=10"),
            RELEASE_LIST[1],
        )
        self.assertEqual(
            legacy_release_target("/repos/tokensave-dev/tokensave/releases/latest"),
            LATEST[1],
        )
        self.assertIsNone(legacy_release_target("/repos/tokensave-dev/tokensave/releases-extra"))
