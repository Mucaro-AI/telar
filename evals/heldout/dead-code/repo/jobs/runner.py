"""Loads a schedule and runs its steps."""

import importlib
import json

from jobs import tasks
from jobs.report import FORMATS

MAX_STEPS = 50
RETRY_LIMIT = 3


class Step:
    def __init__(self, raw):
        self.raw = raw
        self.name = raw["task"]
        self.args = raw.get("args", {})
        self.format = raw.get("format", "line")
        self.after = raw.get("after")

    def function(self):
        """A task is a method of tasks.Tasks (`price-list` is `do_price_list`), or
        `module:function` for those that live elsewhere in the package."""
        if ":" in self.name:
            module, _, function = self.name.partition(":")
            return getattr(importlib.import_module(f"jobs.{module}"), function)
        return getattr(tasks.Tasks(), "do_" + self.name.replace("-", "_"))

    def attempts(self):
        return min(self.raw.get("retries", 0) + 1, RETRY_LIMIT)



def load(path):
    with open(path, encoding="utf-8") as f:
        return [Step(raw) for raw in json.load(f)["steps"]]


def problems(steps):
    found = []
    if len(steps) > MAX_STEPS:
        found.append(f"more than {MAX_STEPS} steps")
    for i, step in enumerate(steps, 1):
        try:
            step.function()
        except (AttributeError, ImportError):
            found.append(f"step {i}: no such task: {step.name}")
        if step.format not in FORMATS:
            found.append(f"step {i}: no such format: {step.format}")
    return found


def run(steps):
    """Yields (what to print, whether the step went well) for every step."""
    for step in steps:
        try:
            result = step.function()(**step.args)
        except (OSError, ValueError) as e:
            yield f"{step.name}: failed: {e}", False
            continue
        if step.after:
            result = getattr(tasks, f"then_{step.after}")(result)
        yield f"{step.name}: {FORMATS[step.format](result)}", True


def run_parallel(steps, workers=4):
    from concurrent.futures import ThreadPoolExecutor

    with ThreadPoolExecutor(workers) as pool:
        return list(pool.map(_run_one, steps))


def _run_one(step):
    return next(run([step]))
