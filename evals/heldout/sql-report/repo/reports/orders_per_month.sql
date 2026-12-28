-- How many orders per month and country, cancelled ones apart.
SELECT substr(o.placed, 1, 7) AS month, c.country,
       count(*) FILTER (WHERE o.status <> 'cancelled') AS orders,
       count(*) FILTER (WHERE o.status = 'cancelled') AS cancelled
FROM orders o
JOIN customers c ON c.id = o.customer_id
GROUP BY month, c.country
ORDER BY month, c.country;
