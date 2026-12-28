"""Sums up past runs: lines like `2026-03-01 nightly ok 184s`."""

from collections import Counter

from jobs.util import plural

SLOW_S = 300
OLD_FORMAT = "nightly;ok;184"


class Run:
    def __init__(self, line):
        self.day, self.schedule, self.outcome, seconds = line.split()
        self.seconds = int(seconds.rstrip("s"))

    @property
    def slow(self):
        return self.seconds > SLOW_S

    def is_weekend(self):
        import datetime

        return datetime.date.fromisoformat(self.day).weekday() >= 5

    def __lt__(self, other):
        return (self.seconds, self.day) < (other.seconds, other.day)

    def __str__(self):
        return f"{self.schedule} on {self.day} ({self.seconds} s)"


def parse(text):
    return [Run(line) for line in text.splitlines() if line.strip()]


def parse_old(text):
    return [old_line(line) for line in text.splitlines()]


def old_line(line):
    schedule, outcome, seconds = line.split(";")
    return Run(f"1970-01-01 {schedule} {outcome} {seconds}s")


def summary(text):
    runs = parse(text)
    if not runs:
        return "no runs"
    outcomes = Counter(run.outcome for run in runs)
    parts = [plural(len(runs), "run")]
    parts += [f"{n} {outcome}" for outcome, n in sorted(outcomes.items())]
    parts.append(f"{sum(run.slow for run in runs)} slow")
    parts.append(f"slowest: {max(runs)}")
    return ", ".join(parts)
