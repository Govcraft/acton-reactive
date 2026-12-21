"""Exercise the comparison policy with small, synthetic Criterion results."""

import csv
import io
import json
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path

import compare


class ExecutableTests(unittest.TestCase):
    def test_duplicate_or_replaced_binaries_are_detected(self):
        with tempfile.TemporaryDirectory() as folder:
            binaries = {v: Path(folder) / v for v in compare.VERSIONS}
            for binary in binaries.values():
                binary.write_bytes(b"same")
            with self.assertRaisesRegex(RuntimeError, "Identical benchmark"):
                compare.fingerprints(binaries)
            binaries["v11"].write_bytes(b"native")
            hashes = compare.fingerprints(binaries)
            binaries["v11"].write_bytes(b"rebuilt")
            self.assertNotEqual(compare.fingerprints(binaries), hashes)


class SummaryTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.home = Path(folder.name)
        self.write("run.json", {"rounds": 3, "workers": [0]})
        for index in range(1, 4):
            for name in compare.WORKLOADS:
                for version, time in (("v10", 100), ("v11", 90)):
                    path = f"round-{index}/current/{name}/{version}"
                    self.write(
                        f"{path}/benchmark.json",
                        {"throughput": {"Elements": 2}, "full_id": f"current/{name}"},
                    )
                    self.write(
                        f"{path}/estimates.json", {"median": {"point_estimate": time}}
                    )

    def write(self, name, content):
        path = self.home / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(content))

    def summarize(self, target):
        with redirect_stdout(io.StringIO()):
            compare.summarize(self.home, target)
        with (self.home / "summary.csv").open() as file:
            return {row["benchmark"]: row for row in csv.DictReader(file)}

    def test_inclusive_limit_uses_time_per_operation(self):
        row = self.summarize(10)["current/send"]
        self.assertEqual(float(row["v10_ns"]), 50)
        self.assertEqual(float(row["v11_ns"]), 45)
        self.assertAlmostEqual(float(row["time_change_pct"]), -10)
        with self.assertRaisesRegex(SystemExit, "current/send"):
            self.summarize(10.01)

    def test_one_slower_pair_fails_even_with_a_good_median(self):
        self.write(
            "round-3/current/ask/v11/estimates.json",
            {"median": {"point_estimate": 101}},
        )
        with self.assertRaisesRegex(SystemExit, "current/ask$"):
            self.summarize(0)
        csv_path = self.home / "summary.csv"
        retained = csv_path.read_bytes()
        row = self.summarize(None)["current/ask"]
        self.assertEqual(csv_path.read_bytes(), retained)
        self.assertAlmostEqual(float(row["time_change_pct"]), -10)
        self.assertAlmostEqual(float(row["max_pair_pct"]), 1)

    def test_a_missing_version_invalidates_the_comparison(self):
        (self.home / "round-2/current/send/v11/estimates.json").unlink()
        with self.assertRaisesRegex(RuntimeError, "Incomplete benchmark pair"):
            self.summarize(0)

    def test_a_workload_cannot_silently_drop_out_of_every_round(self):
        for estimate in self.home.glob("round-*/current/send/v*/estimates.json"):
            estimate.unlink()
        with self.assertRaisesRegex(RuntimeError, "Missing benchmarks: current/send"):
            self.summarize(10)

    def test_changing_batch_size_invalidates_the_comparison(self):
        self.write(
            "round-3/current/send/v11/benchmark.json",
            {"throughput": {"Elements": 3}, "full_id": "current/send"},
        )
        with self.assertRaisesRegex(RuntimeError, "Inconsistent operations"):
            self.summarize(0)

    def test_an_invalid_measurement_cannot_pass_the_target(self):
        self.write(
            "round-1/current/send/v11/estimates.json", {"median": {"point_estimate": 0}}
        )
        with self.assertRaisesRegex(RuntimeError, "Invalid benchmark measurement"):
            self.summarize(10)
