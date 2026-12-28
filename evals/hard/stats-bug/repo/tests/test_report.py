import unittest

from metrics.report import report_file


class ReportTest(unittest.TestCase):
    def test_report(self):
        r = report_file("tests/data.csv")
        self.assertEqual(r, {"count": 8, "mean": 35.38, "p50": 28.0, "p95": 79.5, "p99": 87.9, "max": 90.0})
