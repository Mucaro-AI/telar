# billing

Prints the monthly invoices and the payment reminders.

    python3 -m billing invoice cobalt          one or more customers
    python3 -m billing invoice --all           everybody, in the order of data/customers.json
    python3 -m billing remind                  reminders for everybody who is late

Settings come in three layers, each overriding the one before it: the defaults
in `billing/settings.py`, the customer's plan in `data/plans.json`, and the customer's own
`settings` in `data/customers.json`. A layer only names what it changes. Lines of text
(`footer`) are added to those of the layer before.

Tests: `python3 -m unittest discover -s tests -t .`
