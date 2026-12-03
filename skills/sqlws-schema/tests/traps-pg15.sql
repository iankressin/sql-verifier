ALTER TABLE customers ADD CONSTRAINT customers_tax_id_key UNIQUE NULLS NOT DISTINCT (tax_id);
