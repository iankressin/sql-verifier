-- @law not_null(amount_cents)
SELECT o.amount_cents
FROM billing.invoices i
LEFT JOIN public.orders o ON o.order_id = i.order_id;
