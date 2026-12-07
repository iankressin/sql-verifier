-- @law not_null(matched_order_id)
SELECT i.invoice_id, o.order_id AS matched_order_id
FROM billing.invoices i
LEFT JOIN public.orders o ON i.order_id = o.order_id
WHERE i.order_id IS NOT NULL
