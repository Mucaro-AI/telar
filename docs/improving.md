# Improving Telar

Telar can look for better instructions for its agent. It runs test tasks, writes a change from what went wrong, runs them again, and keeps the change only if the numbers are better. You read a change before it is used, and you can take it out again.

A search calls the model many times: with 6 test tasks and the usual settings, 36 attempts, each of them a whole session. Set the limit with that in mind.

## Test tasks

A test task is a message, a project folder and a command that succeeds when the work is done. You need at least four. Good ones took the agent some effort, and their check fails before the work and passes after it.

- **In the app:** Improve, Test tasks. Pick a session, and give the command that shows the result is right, such as `npm test`.
- **On the command line:** `telar evolve task <session> --check "npm test"`, with `last` for the newest session of the folder.

Both keep your first message and a copy of the project as it was before the agent changed anything, in `~/.local/share/telar/evolve/tasks`. Files that git ignores aren't in the copy, so a check that needs installed packages has to install them. If the test that shows the result was written during the session, add it to the task yourself: make a folder `hidden/` next to `repo/`. Its files are added after the agent is done, and it never sees them.

Half of the tasks are held out. The search never works with them; they only decide at the end. Don't edit, add or delete tasks while a search runs: it stops, since results from before and after wouldn't fit together.

## A search

In the app, press New search under Improve. On the command line:

```bash
telar evolve run --model openrouter/mistralai/devstral-2512 --budget 2
```

1. The search tasks run with what you use now.
2. A model reads the failed and the expensive attempts and writes a change. It can write instructions, skills and subagents. It can't write hooks, scripts or settings, or choose a model.
3. The search tasks run with the change. It is kept if no fewer are solved, and more are solved or an attempt costs at least 5% less.
4. After all rounds, the best change and what you use now both run the held-out tasks. It counts as better only if it solves some of them and no fewer than before, and if chance alone would rarely show such a difference: in fewer than 1 of 40 cases the first time, and half as many each further time the same held-out tasks decide. That way all decisions together are wrong in fewer than 1 of 20 cases.

"No clear difference" is a common result, above all with few tasks: small changes need many attempts to show. More tasks help more than more rounds. A search with too few attempts to show anything doesn't start.

After a stop, the limit, or a provider's quota, the same command, or Go on in the app, continues; only the attempts that were running are lost, and what they cost isn't counted. It can't go on once its test tasks, the improvement in use, or Telar itself has changed: then start a new one. When a search is finished, the same command with `--more`, or New search in the app, tries further changes, and its limit comes on top of what was spent before. In the app a search goes on when you close the window.

Attempts work on copies, in the [sandbox](permissions.md#the-sandbox), without your own skills, hooks and memory, so that these aren't measured along. The project's own hooks and MCP servers don't run either. Your checks run in the sandbox too, since they run what the agent wrote, but with the network on. Your home folder is hidden from both, apart from the Rust toolchain: tools that are installed there, such as Node through nvm, aren't found. Without a working sandbox a search doesn't start, since the agent could then read the answers.

## Using it

- **In the app:** Read the change, then Use it.
- **On the command line:** `telar evolve show`, then `telar evolve apply`.

It then applies to new sessions in every project, after your own instructions. It never replaces a skill or subagent of yours with the same name. It lives in `~/.config/telar/evolved`. Take out, or `telar evolve undo`, goes back to what was in use before. The next search starts from what is in use.

`telar evolve apply` refuses a change that wasn't shown to be better, or that was measured against something other than what is in use now. `--force` applies it anyway.
