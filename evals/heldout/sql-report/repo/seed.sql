INSERT INTO customers VALUES (1, 'Alder', 'NL'), (2, 'Birch', 'DE'), (3, 'Jansen', 'NL'), (4, 'Jansen', 'BE'), (5, 'Dune', 'FR');
INSERT INTO products VALUES (1, 'chair', 8900), (2, 'lamp', 3550), (3, 'bench', 23000);
INSERT INTO orders VALUES
    (1, 1, '2026-01-05', 'done', 500),
    (2, 1, '2026-02-11', 'sent', 0),
    (3, 2, '2026-02-12', 'cancelled', 700),
    (4, 3, '2026-02-20', 'done', 500),
    (5, 4, '2026-03-01', 'new', 1200);
INSERT INTO order_items VALUES
    (1, 1, 4, 8500), (1, 2, 1, 3550),
    (2, 3, 1, 23000),
    (3, 1, 1, 8900),
    (4, 2, 2, 3550),
    (5, 1, 2, 8900), (5, 3, 1, 21000);
INSERT INTO transactions VALUES
    (1, 1, '2026-01-06', 'payment', 20000),
    (2, 1, '2026-01-20', 'payment', 18050),
    (3, 3, '2026-02-12', 'payment', 9600),
    (4, 3, '2026-02-15', 'refund', 8900),
    (5, 4, '2026-02-21', 'payment', 7600);
