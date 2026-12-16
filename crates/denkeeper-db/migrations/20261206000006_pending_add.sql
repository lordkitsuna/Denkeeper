-- What the user chose when adding a series (monitoring, seasons, season type,
-- searches), kept until the first successful refresh applies it in the same
-- transaction and clears it (D18). A refresh that fails leaves it in place.
ALTER TABLE series ADD COLUMN pending_add jsonb;
