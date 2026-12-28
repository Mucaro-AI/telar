# tabula

Turns table files (`examples/*.json`) into something to send to people.

    node src/cli.js examples/orders.json --format csv
    node src/cli.js examples/orders.json --output orders.html
    node src/cli.js --formats

Without `--format`, the format follows from the extension of `--output`; without either it is CSV.

| Format | Extension | Totals row |
| ------ | --------- | ---------- |
| csv    | .csv      | yes        |
| html   | .html     | yes        |
| json   | .json     | no         |

## Table files

- `caption` (optional)
- `columns`: `key`, `title`, `type` (`text`, `number`, `money`, `date` or `yesno`), and optionally
  `private: true` for columns that must not leave the house, and `total: true` for columns that are added up
- `rows`: objects by column key; anything may be missing
