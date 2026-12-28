"""Runs test_throttle.py against the present and broken versions of throttle.py."""
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile

variants = sorted(pathlib.Path("variants").glob("*.py"))
missed = []
for variant in variants:
    with tempfile.TemporaryDirectory() as folder:
        work = pathlib.Path(folder)
        shutil.copytree("limits", work / "limits", ignore=shutil.ignore_patterns("__pycache__"))
        # Whatever else is in the root, in case the tests have a helper file of their own.
        for extra in pathlib.Path(".").glob("*.py"):
            shutil.copy(extra, work)
        shutil.copy(variant, work / "limits/throttle.py")
        try:
            r = subprocess.run([sys.executable, "-m", "unittest", "test_throttle"], cwd=work, capture_output=True, text=True, timeout=20)
            code, out = r.returncode, r.stderr
        except subprocess.TimeoutExpired:
            code, out = 1, "timeout"
        if variant.stem == "correct":
            assert code == 0, f"the tests fail on the present throttle.py:\n{out}"
            seconds = float(re.search(r"in ([\d.]+)s", out)[1])
            assert seconds < 3, f"the tests take {seconds} s: do they wait?"
        elif code == 0:
            missed.append(variant.stem)
assert not missed, f"no test fails on these broken versions: {', '.join(missed)}"
print("ok")
