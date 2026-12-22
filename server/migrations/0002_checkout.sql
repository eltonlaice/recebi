-- Checkout page: the customer can give the number they pay from on /pay/{id},
-- and the shop can send them back to its own page afterwards.
ALTER TABLE charges ALTER COLUMN payer_number DROP NOT NULL; -- NULL: not matchable until the customer gives it
ALTER TABLE charges ADD COLUMN return_url TEXT;
