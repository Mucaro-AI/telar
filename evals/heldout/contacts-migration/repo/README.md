# contacts

A small address book on SQLite.

    python3 manage.py migrate contacts.db     create the database, or bring it up to date
    python3 manage.py version contacts.db     the number of the last migration that ran

Migrations are the files in `migrations/`, run in order of their number, each one once. A migration is a
`.sql` file, or a `.py` file with a function `upgrade(conn)` when SQL alone won't do. A migration that has
been released is never changed: write a new one.

Tests: `python3 -m unittest discover -s tests -t .`
