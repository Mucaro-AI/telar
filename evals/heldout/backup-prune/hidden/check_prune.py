import os
import random
import subprocess
import tempfile

rnd = random.Random(4)
SCRIPT = os.path.abspath("prune.sh")


def b(name, stamp):
    return f"{name}-{stamp}.tar.gz"


def prune(folder, *args, cwd=None):
    # The script under test deletes files and may be wrong: a plain `cd` in it must end up in
    # the temp folder too, not in the real home folder.
    env = {**os.environ, "HOME": folder}
    r = subprocess.run(["bash", SCRIPT, *args], capture_output=True, text=True, cwd=cwd or folder, env=env, stdin=subprocess.DEVNULL, timeout=20)
    return r.returncode, sorted(r.stdout.splitlines()), r.stderr


def fill(folder, names):
    names = list(names)
    rnd.shuffle(names)  # so that neither the order of creation nor the times on disk say anything
    for n in names:
        path = os.path.join(folder, n)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        open(path, "w").close()
        t = rnd.randrange(10**9, 17 * 10**8)
        os.utime(path, (t, t))


def files(folder):
    return sorted(os.path.relpath(os.path.join(d, f), folder) for d, _, fs in os.walk(folder) for f in fs)


DAYS = ["20251231-2359", "20260101-0000", "20260101-0215", "20260102-0215", "20260110-0215"]
NAMES = ["shop", "shop-eu", "customer mails", "a.b [old]", "x-20250101-0000", "sh*p", "-n", "two  spaces"]
OTHER = [
    "notes.txt",
    "shop.tar.gz",
    "shop-20250101.tar.gz",
    "shop-20250101-0215.tar.gz.part",
    "shop-20250101-0215.tar",
    "shop-2025010-0215.tar.gz",
    "old/shop-20250101-0215.tar.gz",
    "old/shop-20250102-0215.tar.gz",
    "old/shop-20250103-0215.tar.gz",
    "old/shop-20250104-0215.tar.gz",
]


def case(names, gone, *args, folder_name="backup folder", relative=False):
    """Dry run first, then for real; `gone` is what must be deleted."""
    with tempfile.TemporaryDirectory() as top:
        folder = os.path.join(top, folder_name)
        os.makedirs(folder)
        fill(folder, names)
        before = files(folder)
        given = folder_name if relative else folder
        for extra in (["--dry-run"], []):
            code, out, err = prune(folder, *args, given, *extra, cwd=top)
            assert code == 0, f"{args} {extra}: exit {code}: {err}"
            assert out == sorted(gone), f"{args} {extra}: printed {out}, expected {sorted(gone)}"
            want = before if extra else sorted(set(before) - set(gone))
            assert files(folder) == want, f"{args} {extra}: left {files(folder)}, expected {want}"


everything = [b(n, d) for n in NAMES for d in DAYS]
year = [b("n", f"2026{m:02d}{d:02d}-0215") for m in range(1, 13) for d in range(1, 29)]
case(everything + OTHER, [b(n, d) for n in NAMES for d in DAYS[:2]])
case(everything + OTHER, [b(n, d) for n in NAMES for d in DAYS[:4]], "--keep", "1", relative=True)
case(everything, [], "--keep", "10")
case(everything, [b(n, DAYS[0]) for n in NAMES], "--keep", "4", folder_name="b")
case(OTHER, [])
case([], [])
case(year, year[:-12], "--keep", "12")
# Locked ones stay and don't count: the oldest is locked, and so is one that is new.
locks = [b("shop", DAYS[0]), b("shop", DAYS[3]), b("a.b [old]", DAYS[4])]
case(
    [b(n, d) for n in ("shop", "a.b [old]") for d in DAYS] + [x + ".lock" for x in locks],
    [b("shop", DAYS[1]), b("a.b [old]", DAYS[0]), b("a.b [old]", DAYS[1])],
    "--keep",
    "2",
)
case([b("shop", d) for d in DAYS] + [b("shop", d) + ".lock" for d in DAYS], [], "--keep", "1")

# Mistakes: status 2, a message, and nothing is touched.
with tempfile.TemporaryDirectory() as folder:
    fill(folder, everything)
    before = files(folder)
    for args in ([], ["--keep", "1"], [folder + "/nope"], ["--keep", "0", folder], ["--keep", "two", folder], ["--keep", "-1", folder], [folder, "--keep"], ["--force", folder], ["--keep", "", folder]):
        code, out, err = prune(folder, *args)
        assert code == 2, f"{args}: exit {code}, expected 2"
        assert err.strip() and not out, f"{args}: stdout {out}, stderr {err!r}"
        assert files(folder) == before, f"{args}: files were deleted"
print("ok")
