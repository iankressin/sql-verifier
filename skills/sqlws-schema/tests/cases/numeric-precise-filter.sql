-- @law unique(fee)
SELECT fee FROM fills WHERE fee > 0 AND fee < 0.01;
