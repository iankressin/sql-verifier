ALTER TABLE customers ADD CONSTRAINT customers_tax_id_key UNIQUE NULLS NOT DISTINCT (tax_id);
ALTER TABLE fills ADD COLUMN rounded_qty numeric(2, -3), ADD COLUMN tiny_rate numeric(3, 5);
