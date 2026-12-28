# Held-out tasks

These tasks decide whether a change to the agent's instructions really makes it better.

**Never use them for tuning.** Don't look at how a run on them went to find ideas, don't adjust a prompt, a tool or
a task until they pass, and don't quote them in instructions. Tune on `evals/mucaro` and `evals/hard`; run these once, at
the end, for a yes or no. A task that has been used for tuning belongs in `evals/hard`, with a new one here in its place.

| Task | Kind of work |
| ---- | ------------ |
| `backup-prune` | rewrite a bash script to a precise description (file names, options, exit status) |
| `contacts-migration` | a database migration with untidy data, and the code that uses the table (Python, SQLite) |
| `dead-code` | remove code that nothing reaches from a package that also calls things by name (Python) |
| `invoice-batch` | find the cause of a bug from a report of its symptom (Python) |
| `markdown-export` | add a feature the way the project already does its others (Node) |
| `merge-copies` | merge two copies of a file that have grown apart (Node) |
| `rust-max-count` | a new setting through command line, environment, settings file and output (Rust, std only) |
| `slow-reconcile` | make a slow program fast without changing its output (Python) |
| `sql-report` | write one SQL query for a report (SQLite) |
| `statement-refactor` | split a long function into calculation and output, printing the same as before (Python) |
| `timeout-question` | answer a question about the code and its settings, changing nothing (Python, JSON) |
| `trip-costs` | three turns; the second one changes a decision of the first (Node) |
| `write-tests` | write the missing tests for a class; they are run against broken versions of it (Python) |

Every grader looks at what the result does. They need python3, node, bash and cargo, no network, and take a few seconds.
The checks that delete files or write databases do so in temp folders.
