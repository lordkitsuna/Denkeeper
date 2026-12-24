-- Dismissals keyed on a hash of the message (D192): a btree key holding
-- the message itself fails for long messages (over about 2.7 kB), so
-- such an issue couldn't be dismissed.
ALTER TABLE health_dismissals DROP CONSTRAINT health_dismissals_library_source_message_key;
CREATE UNIQUE INDEX health_dismissals_issue ON health_dismissals (library, source, md5(message));
