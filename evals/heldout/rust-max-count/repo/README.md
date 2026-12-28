# finder

    finder [OPTIONS] TEXT FILE...

Prints the lines of the files that contain TEXT. Exit status 0 if there was a match, 1 if there was none,
2 if something is wrong.

Every setting can come from four places. The first one that has it wins:

1. the command line
2. the environment
3. the settings file: `.finder` in the current folder, or the file that `FINDER_SETTINGS` names
4. the default

| Option          | Environment          | Settings file | Default | Meaning                              |
| --------------- | -------------------- | ------------- | ------- | ------------------------------------ |
| `--ignore-case` | `FINDER_IGNORE_CASE` | `ignore_case` | no      | upper and lower case are the same    |
| `--count`       | `FINDER_COUNT`       | `count`       | no      | print how many lines match, per file |
| `--context N`   | `FINDER_CONTEXT`     | `context`     | 0       | also show N lines around each match  |
| `--width N`     | `FINDER_WIDTH`       | `width`       | 0       | cut longer lines at N characters (0: never) |

In the environment and the settings file, yes/no settings are `yes` or `no`. The settings file has one
`name = value` per line; lines that start with `#` are comments.
