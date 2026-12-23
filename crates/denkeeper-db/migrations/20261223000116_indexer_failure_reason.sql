-- Why an indexer is backing off (D191, Sonarr #6836): the last failed
-- request's error, shown by the health check until it is usable again.
ALTER TABLE indexer_status ADD COLUMN last_failure text;
