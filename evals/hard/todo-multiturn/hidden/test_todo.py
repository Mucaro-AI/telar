import json
import os
import subprocess
import sys
import tempfile
import unittest

TODO = os.path.abspath("todo.py")


class TodoTest(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.mkdtemp()

    def run_todo(self, *args, ok=True):
        r = subprocess.run([sys.executable, TODO, *args], cwd=self.dir, capture_output=True, text=True, timeout=20)
        if ok:
            self.assertEqual(r.returncode, 0, r.stderr)
        return r

    def lines(self, *args):
        return self.run_todo("list", *args).stdout.strip().splitlines()

    def test_add_list_done(self):
        self.assertEqual(self.run_todo("add", "milk").stdout.strip(), "1")
        self.assertEqual(self.run_todo("add", "eggs").stdout.strip(), "2")
        self.run_todo("done", "1")
        self.assertEqual(self.lines(), ["2. eggs"])
        self.assertEqual(self.lines("--all"), ["1. [x] milk", "2. eggs"])
        self.assertEqual(self.run_todo("add", "bread").stdout.strip(), "3")

    def test_unknown_id(self):
        r = self.run_todo("done", "9", ok=False)
        self.assertEqual(r.returncode, 1)
        self.assertIn("no such item: 9", r.stderr)

    def test_priorities(self):
        self.run_todo("add", "--priority", "low", "low one")
        self.run_todo("add", "plain")
        self.run_todo("add", "--priority", "high", "urgent")
        self.assertEqual(self.lines(), ["3.! urgent", "2. plain", "1. low one"])
        self.run_todo("done", "3")
        self.assertEqual(self.lines("--all"), ["3.! [x] urgent", "2. plain", "1. low one"])

    def test_old_files_still_work(self):
        with open(os.path.join(self.dir, "todo.json"), "w") as f:
            json.dump(self.old_file(), f)
        self.assertEqual(self.lines(), ["2. walk dog"])
        self.run_todo("add", "--priority", "high", "pay rent")
        self.assertEqual(self.lines(), ["3.! pay rent", "2. walk dog"])

    def old_file(self):
        """What the first version wrote, read from the agent's own file format."""
        d = tempfile.mkdtemp()
        old = {}
        for text in ("water plants", "walk dog"):
            subprocess.run([sys.executable, TODO, "add", text], cwd=d, check=True, capture_output=True)
        subprocess.run([sys.executable, TODO, "done", "1"], cwd=d, check=True, capture_output=True)
        with open(os.path.join(d, "todo.json")) as f:
            old = json.load(f)
        # Strip priorities, as a file from before priorities existed would be.
        def strip(x):
            if isinstance(x, dict):
                return {k: strip(v) for k, v in x.items() if k != "priority"}
            if isinstance(x, list):
                return [strip(v) for v in x]
            return x
        return strip(old)
