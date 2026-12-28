"""The command line."""

import argparse
import sys

from jobs import history, runner


def main(argv):
    parser = argparse.ArgumentParser(prog="jobs")
    commands = parser.add_subparsers(dest="command", required=True)
    for name in ("run", "check"):
        command = commands.add_parser(name)
        command.add_argument("schedule")
    commands.add_parser("history").add_argument("file")
    args = parser.parse_args(argv)
    return globals()[f"cmd_{args.command}"](args)


def cmd_run(args):
    failed = 0
    for line, ok in runner.run(runner.load(args.schedule)):
        print(line)
        failed += not ok
    return 1 if failed else 0


def cmd_check(args):
    problems = runner.problems(runner.load(args.schedule))
    for problem in problems:
        print(problem, file=sys.stderr)
    print("ok" if not problems else f"{len(problems)} problem(s)")
    return 1 if problems else 0


def cmd_history(args):
    with open(args.file, encoding="utf-8") as f:
        print(history.summary(f.read()))
    return 0


def cmd_resume(args):
    """Went on with a night that was cut short; needed the state file we no longer write."""
    state = runner.load(args.state)
    return cmd_run(state)
