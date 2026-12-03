-- @law not_null(sku)
SELECT ol.sku FROM shipments s LEFT JOIN order_lines ol ON ol.order_id = s.order_id;
