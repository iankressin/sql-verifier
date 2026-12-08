-- @law preserves_sum(fills.price -> price)
SELECT f.price FROM fills f JOIN price_levels l ON l.price = f.price;
