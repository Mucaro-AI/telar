CREATE TABLE customers (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,          -- not unique: we have two called "Jansen"
    country TEXT NOT NULL
);

CREATE TABLE products (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    cents INTEGER NOT NULL       -- today's price; an order keeps its own
);

CREATE TABLE orders (
    id INTEGER PRIMARY KEY,
    customer_id INTEGER NOT NULL REFERENCES customers (id),
    placed TEXT NOT NULL,        -- 2026-03-09
    status TEXT NOT NULL CHECK (status IN ('new', 'sent', 'done', 'cancelled')),
    shipping_cents INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE order_items (
    order_id INTEGER NOT NULL REFERENCES orders (id),
    product_id INTEGER NOT NULL REFERENCES products (id),
    quantity INTEGER NOT NULL,
    unit_cents INTEGER NOT NULL
);

-- Money that came in and money that went back. An order can have several of both.
CREATE TABLE transactions (
    id INTEGER PRIMARY KEY,
    order_id INTEGER NOT NULL REFERENCES orders (id),
    day TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('payment', 'refund')),
    cents INTEGER NOT NULL       -- always positive
);
