-- What sold best, cancelled orders left out.
SELECT p.name AS product, sum(i.quantity) AS pieces, sum(i.quantity * i.unit_cents) AS revenue
FROM products p
JOIN order_items i ON i.product_id = p.id
JOIN orders o ON o.id = i.order_id AND o.status <> 'cancelled'
GROUP BY p.id
ORDER BY revenue DESC, p.name;
