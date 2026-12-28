"""Builds the latency report."""
from . import stats
from .fmt import ms, table
from .reader import read_latencies


def build_report(values):
    return {
        "count": len(values),
        "mean": round(stats.mean(values), 2),
        "p50": round(stats.median(values), 2),
        "p95": round(stats.percentile(values, 95), 2),
        "p99": round(stats.percentile(values, 99), 2),
        "max": max(values),
    }


def report_file(path):
    return build_report(read_latencies(path))


def render(report):
    return table([(k, ms(v) if k != "count" else str(v)) for k, v in report.items()])
