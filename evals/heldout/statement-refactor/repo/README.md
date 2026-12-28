# statement

Prints the monthly statement of a phone account.

    python3 statement.py samples/ana.json

An account file has a `customer` (`name`, `since` as a year, optionally `business: true`), a `plan`
(`name`, `fee`, `minutes`, `texts`, `data_gb` included), the month's `usage`, and optionally
`credits` and a `previous_balance`. `data_gb: null` in a plan means unlimited.
