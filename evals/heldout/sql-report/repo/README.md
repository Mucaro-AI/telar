# reports

Each file in `reports/` is one query. `run.py` runs it on the example data (`schema.sql` and `seed.sql`)
or on a real database, and prints the result:

    python3 run.py best_products
    python3 run.py best_products --db shop.db
