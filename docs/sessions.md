# Sessions, worktrees and the Board

A session is one conversation in one project folder. Telar saves every session, so you can come back to it, search it and continue it.

## In the app

The sidebar lists your sessions from all projects. Start another one, or open a different one, and the first keeps running in the background; a mark shows when it needs you or has finished. While the agent works you can type a message: it reads it at its next step. Stop ends the run at once; what the agent had written so far stays in the conversation.

Right-click a session to rename, pin, archive or delete it. Deleting moves it to a `trash` folder in Telar's data folder, which only you empty. To delete or archive several, choose Select above the list, or Ctrl-click a session, then tick the ones you want; Shift-click takes everything in between. Undo brings them all back. Ctrl+K opens the command palette, which also searches the text of all sessions. Ctrl+/ lists the shortcuts.

To go through a long session without scrolling, press Ctrl+Shift+H, or pick Timeline in the command palette. A bar over the text field has a mark for each step: your messages, commands and other tools, edits, what you were asked, and errors. Drag along it or use the arrow keys, and the conversation goes there; Page Up and Page Down go to your next and previous message, and Escape closes it. It says what the step was, when, how long it took, and the tokens and cost so far. Telar doesn't save the time of every step, so a session opened from the list shows only the times it can tell, such as "after 14:02", and not how long steps took. At one of your messages you can also rewind from there.

When a conversation fills about three quarters of the model's context, Telar shortens old tool results, and then summarizes the older part. To do that yourself, send `/compact`, with a word on what to keep if you like: `/compact keep the test failures`.

## On the command line

```sh
telar run -m ollama/llama3.1 "Explain how this project is laid out"
telar run --resume last "Now add a README"
telar run --resume 1a2bd7e0 "Go on"
telar sessions
```

`telar sessions` lists the latest 20. Resuming makes a new session that begins with the old conversation. The mode doesn't carry over; it is whatever `--mode` says. `last` means the newest session of the folder you are in.

For scripts:

```sh
(echo "Review this diff:"; git diff) | telar run --mode plan --json > events.jsonl
telar run --verify "make test" --max-cost 1 "Fix the failing test"
telar run --output-schema '{"type":"object","properties":{"ok":{"type":"boolean"}},"required":["ok"]}' \
  --last-message result.json "Does this project have tests?"
```

- Without a task argument, the task is read from standard input. With one, each line on standard input is a further message to the agent while it works.
- `--json` prints one event per line.
- `--verify` runs a command when the agent says it is done, and sends it back to work if the command fails, at most three times. The command runs without asking you.
- `--goal "all tests pass"` lets a model judge whether the task is done.
- Nobody is there to answer, so anything that would ask is denied. Allow what the task needs, for example `--allow 'bash(make *)'`.

| Exit code | Meaning |
| --- | --- |
| 0 | Done |
| 1 | An error |
| 2 | Wrong use of the command |
| 3 | Stopped: too many turns (`--max-turns`, 50 by default), the spend limit, or the agent kept repeating the same call |
| 4 | Finished, but the `--verify` command still fails |
| 130, 143, 129 | Stopped by Ctrl+C, or by a signal to end (TERM, HUP). The commands it started end too, and `--resume` goes on from there. |

## Worktrees

Two sessions in the same folder see and overwrite each other's edits. A git worktree gives a session its own copy of the project on its own branch. In the app, turn on "New sessions in a git worktree" in the mode menu. On the command line:

```sh
telar run --worktree "Try a simpler parser"
telar worktree list
telar worktree diff 1a2bd7e8      # what it changed
telar worktree apply 1a2bd7e8     # bring it into your folder, then delete the worktree
telar worktree trash 1a2bd7e8     # throw it away
```

What to know:

- The project must be a git repository with at least one commit.
- The copy starts at your last commit. Changes you haven't committed are not in it, and neither are ignored files such as `node_modules` or `.env`, so the project may need its setup first. A session started in a subfolder runs in the same one of the copy, so that folder has to be committed.
- Applying leaves the changes in your folder uncommitted, for you to look at. If they don't fit because your folder changed since, nothing is applied, and you can merge the branch `telar/<id>` yourself.
- `apply` and `trash` delete the worktree and its branch. `apply --keep` leaves both. Neither works while the session is open. Your git hooks don't run in these steps.
- Resuming a session that ran in a worktree goes on in that worktree.
- If the copy has hooks, MCP servers or settings other than the ones you trusted, they are off there.

## The Board and the arena

The Board shows the sessions that are open now and all worktrees left from earlier, with their state and how much they changed. Apply and Trash are there too.

An arena gives the same task to 2 to 4 models, each in its own worktree, so you can compare results. On the Board, choose Compare models, fill in the task, pick the models, and choose Start comparing. When they are done, look at each one, then choose Pick this one: that applies it and deletes the others. On the command line:

```sh
telar arena "Add a --version flag" -m ollama/llama3.1 -m openrouter/anthropic/claude-sonnet-4.5 --max-cost 1
```

Ctrl+C stops all the runs, shows what each had done, and ends with exit code 130.

Every model costs what a normal session costs, and `--max-cost` is for each, not for all together. On the command line nobody can answer, so commands are denied unless the sandbox is on or the mode or a rule allows them.

## Look at the changes and commit

In the app, Changes (Ctrl+Shift+G) lists everything that differs from the last commit, whoever changed it. Tick the files, write a message, and commit. It commits only what is ticked. Files that look like they hold passwords or keys start unticked.

You can also push the branch, never by force, and open a pull request: that uses the `gh` command if you have it and opens the form in your browser, where you send it yourself. Committing and pushing run the repository's own git hooks, so the folder has to be [trusted](permissions.md#trust) first.

## What it cost

`telar usage`, or Usage in the app, adds up tokens and cost by day, model and project:

```sh
telar usage --days 7
```

It counts a session on the day it started, and knows only the prices providers give. Deleted sessions still count.
