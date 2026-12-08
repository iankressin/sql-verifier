-- @law unique(id)
SELECT billing.orders.id, public.orders.order_id
FROM orders
JOIN public.orders ON billing.orders.id = public.orders.order_id;
