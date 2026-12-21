"""Check the manual GitHub release selection without contacting crates.io."""

import unittest

from publish_selection import selection


class PublishSelectionTests(unittest.TestCase):
    tag = "refs/tags/acton-reactive-v11.0.0"
    packages = tuple(
        {"name": name, "version": "11.0.0"}
        for name in ("acton-reactive", "acton-core", "acton_test")
    )

    def test_select_all_or_only_outstanding_crates(self):
        self.assertEqual(selection(self.packages, self.tag, "workspace"), "--workspace")
        self.assertEqual(
            selection(self.packages, self.tag, "acton-core acton_test"),
            "--package=acton-core --package=acton_test",
        )

    def test_only_the_exact_framework_tag_can_publish(self):
        for ref in (
            "refs/heads/main",
            "refs/heads/acton-reactive-v11.0.0",
            "refs/tags/acton-reactive-v10.0.0",
            "refs/tags/acton-core-v11.0.0",
        ):
            with self.subTest(ref=ref), self.assertRaises(SystemExit):
                selection(self.packages, ref, "workspace")

    def test_reject_mixed_versions(self):
        mismatched = [*self.packages, {"name": "acton-macro", "version": "10.0.0"}]
        with self.assertRaises(SystemExit):
            selection(mismatched, self.tag, "workspace")

    def test_reject_unexpected_input_instead_of_publishing_everything(self):
        for requested in (
            "",
            " ",
            "acton-*",
            "acton-core acton-core",
            "acton-unknown",
            "acton-core --registry=another",
            "acton-core\noutput=--workspace",
            "'$(echo bad)'",
        ):
            with self.subTest(requested=requested), self.assertRaises(SystemExit):
                selection(self.packages, self.tag, requested)
