# Undoing things

Before the first change in each turn, Telar takes a snapshot of the project folder. A turn is one step of the model: an answer and the calls in it. Commands count as changes, because they can write files. The snapshots are kept apart from your project, in Telar's data folder, so your own git history never sees them. They work without git in the project, but `git` must be installed.

| You want to | Use |
| --- | --- |
| Take back some of the agent's edits | Revert, in the app |
| Go back to an earlier message, files or conversation or both | Rewind, in the app |
| Put the files back from the terminal | `telar undo` |
| Drop a whole worktree session | Trash on the Board, or `telar worktree trash` |

## Revert: single edits

Under an answer that changed files, open Review. Mark the changes you don't want and choose Revert marked. Wait until the agent has finished.

Revert is careful: if the text it would take back is no longer there, or a file changed after the agent wrote it, it refuses and says so. Revert later edits first, then earlier ones. For a file the agent wrote whole, Revert goes back to how the file was at the start of that turn, so an earlier edit to the same file in the same turn goes too.

## Rewind: back to a message

Point at one of your messages and choose Rewind to here. You see which files would change, and pick what goes back:

- **Files and conversation**: both are as they were when you sent the message.
- **Only the conversation**: the files stay. Your message returns to the text field, and what you send next continues in a new session. The old one stays in the list, complete.
- **Only the files**.

Files go back to how they were *in the whole project*, so this also undoes what you, a command or another session changed since then. The list shows every such file; read it. Rewind refuses while an agent works in the folder. Right afterwards you can undo it from the message that appears; if files changed in between, Telar asks before it overwrites them.

## `telar undo`

```sh
telar undo                 # this folder's last session: files as before its first change
telar undo --list          # its snapshots
telar undo --turn 3        # as before turn 3
telar undo 1a2bd7e0        # another session, by the start of its id (see: telar sessions)
```

It restores the whole project folder without showing a preview first, including changes you made yourself since. It prints one line for each file: `M` changed back, `A` was new and is now removed, `D` was deleted and is back.

Without an id it takes the newest session of the folder you are in, and says so if there is none. With an id it restores the folder that session ran in.

An undo can be undone, because the state before it is saved as turn 0:

```sh
telar undo --turn 0
```

That goes back to the state before the *latest* undo of that session.

## What snapshots leave out

- Files git ignores: whatever your `.gitignore` names, such as `node_modules`, build output, and often `.env`. If the agent deletes or changes one, Telar can't bring it back.
- Files Telar can't read, and git repositories inside the project, such as submodules.
- Everything outside the project folder. A command that changes your home folder, a database or a server can't be undone here.
- Git itself: a commit, a branch or a push the agent made stays. Undo changes files only.

Rewind lists what it couldn't cover. If a snapshot fails, the session goes on and says once that changes can't be undone.

Snapshots are in the `checkpoints` folder of [Telar's data folder](reference.md#where-things-are). They stay as long as a session in the list or the trash refers to them. A minute after it starts, and only while no session is open, the app drops the others once they are a day old, and lets git pack the rest. Deleting a session in the app only moves it to `trash`, so its snapshots stay until you empty that folder. To free the space of a project at once, delete the folder of a project while no session is running there. You then can't undo older sessions.
