import os
import tempfile
import unittest

from metrics import stats
from metrics.reader import read_latencies


class StatsTest(unittest.TestCase):
    def test_median(self):
        self.assertEqual(stats.median([3, 1, 2]), 2)
        self.assertEqual(stats.median([4, 1, 3, 2]), 2.5)
        self.assertEqual(stats.median([5]), 5)

    def test_percentile(self):
        xs = [15, 20, 35, 40, 50]
        self.assertAlmostEqual(stats.percentile(xs, 0), 15)
        self.assertAlmostEqual(stats.percentile(xs, 40), 29)
        self.assertAlmostEqual(stats.percentile(xs, 100), 50)
        self.assertAlmostEqual(stats.percentile([7], 90), 7)

    def test_reader_keeps_the_first_row(self):
        with tempfile.TemporaryDirectory() as d:
            p = os.path.join(d, "x.csv")
            with open(p, "w") as f:
                f.write("latency_ms,route\n5,/a\n6,/b\n")
            self.assertEqual(read_latencies(p), [5.0, 6.0])
