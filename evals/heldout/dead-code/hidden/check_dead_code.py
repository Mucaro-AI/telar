import ast
import hashlib
import json
import pathlib
import subprocess
import sys

DEAD = """
cmd_resume attempts RETRY_LIMIT run_parallel _run_one as_xml xml_escape as_table timed elapsed chunks
OLD_FORMAT is_weekend parse_old old_line PAGER_URL page_someone post old_on_call customers legacy_name
LEGACY_CODES do_reorder_mail do_newsletter do_refunds is_refund do_ftp_upload upload FTP_HOST BATCH
country_name then_count then_reverse
""".split()
LIVE = """
main cmd_run cmd_check cmd_history MAX_STEPS Step function load problems run BAR as_line as_list as_bars
as_size FORMATS DATA UNITS VOWELS SLUG data_path read_rows read_pairs human_size plural article shorten slug
parse_amount show_amount SLOW_S Run slow __lt__ __str__ parse summary CHANNELS announce on_call LOW_STOCK VAT
DEFAULT_VAT stock orders Tasks do_low_stock do_stock_value do_stock_by_shelf do_price_list do_revenue do_vat
do_best_customers do_settings do_data_size then_sort then_first
""".split()

defined = {}
for path in sorted(pathlib.Path("jobs").rglob("*.py")):
    tree = ast.parse(path.read_text(encoding="utf-8"))
    scopes = [tree] + [n for n in ast.walk(tree) if isinstance(n, ast.ClassDef)]
    for scope in scopes:
        for node in scope.body:
            if isinstance(node, (ast.FunctionDef, ast.ClassDef)):
                defined[node.name] = path
            elif isinstance(node, ast.Assign):
                for target in node.targets:
                    if isinstance(target, ast.Name):
                        defined[target.id] = path
left = [f"{n} ({defined[n]})" for n in DEAD if n in defined]
gone = [n for n in LIVE if n not in defined]
assert not left, f"dead code is still there: {', '.join(left)}"
assert not gone, f"code that is still used is gone or renamed: {', '.join(gone)}"

expected = json.load(open("expected.json", encoding="utf-8"))
for name, digest in expected["files"].items():
    assert hashlib.sha256(open(name, "rb").read()).hexdigest() == digest, f"{name} was changed"


def jobs(*args):
    r = subprocess.run([sys.executable, "-m", "jobs", *args], capture_output=True, text=True, encoding="utf-8")
    return r


for command, (code, out) in expected["output"].items():
    r = jobs(*command.split())
    assert [r.returncode, r.stdout] == [code, out], f"{command}: exit {r.returncode}\n{r.stdout}\n{r.stderr}"

past = pathlib.Path("past-runs-check.txt")
for text, want in [
    ("", "no runs\n"),
    ("2026-01-01 nightly ok 300s\n", "1 run, 1 ok, 0 slow, slowest: nightly on 2026-01-01 (300 s)\n"),
    ("2026-01-02 b ok 7s\n2026-01-01 a late 7s\n", "2 runs, 1 late, 1 ok, 0 slow, slowest: b on 2026-01-02 (7 s)\n"),
]:
    past.write_text(text)
    r = jobs("history", str(past))
    assert r.stdout == want, (text, r.stdout, r.stderr)
print("ok")
