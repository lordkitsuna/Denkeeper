-- Indexes for foreign keys that had none on the referencing side, and for
-- reading a series' ordering entries (D34, docs/db-performance.md).
--
-- Without them, deleting a series or tag scans the referencing table, and
-- `series_identities` scanned alternate_titles once per series (890 ms
-- on the synthetic library). Composite keys that lead with a unique
-- column (ordering_entries, episode_file_coverage) are already covered.

CREATE INDEX alternate_titles_series ON alternate_titles (series_id);
CREATE INDEX ordering_entries_series ON ordering_entries (series_id);
CREATE INDEX series_tags_tag ON series_tags (tag_id);
CREATE INDEX download_client_tags_tag ON download_client_tags (tag_id);
CREATE INDEX indexer_tags_tag ON indexer_tags (tag_id);
CREATE INDEX indexers_download_client ON indexers (download_client_id);
CREATE INDEX sessions_user ON sessions (user_id);
