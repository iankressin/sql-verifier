-- @law not_null(name)
SELECT w.name FROM shipments s LEFT JOIN warehouses w ON w.warehouse_id = s.warehouse_id WHERE s.warehouse_id = 42;
