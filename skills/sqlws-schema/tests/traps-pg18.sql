CREATE TABLE refunds (
  refund_id integer PRIMARY KEY,
  order_id bigint,
  reason text,
  CONSTRAINT refunds_order_fk FOREIGN KEY (order_id) REFERENCES orders (order_id) NOT ENFORCED
);
INSERT INTO refunds (refund_id, order_id, reason) VALUES (1, 12345, NULL);
ALTER TABLE refunds ADD CONSTRAINT refunds_reason_not_null NOT NULL reason NOT VALID;
