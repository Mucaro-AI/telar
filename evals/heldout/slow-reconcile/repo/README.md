# recon

Matches a month of payments with the open invoices.

    python3 -m recon sample/invoices.csv sample/payments.csv

Payments are handled in the order of their file. A payment settles the first invoice, in the order of
the invoice file, that

- is still open,
- belongs to the same customer (upper and lower case and spaces around the name don't matter),
- has an amount that differs from the payment by at most 2 cents (banks round), and
- was issued on the day of the payment or before it.

The report lists the matches in the order of the payments, then the payments without an invoice, then per
customer what is still open, and how often a customer paid in total. Customers are listed in the order in
which they first appear in the invoice file.
