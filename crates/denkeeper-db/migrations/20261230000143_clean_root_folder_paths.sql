-- D231: root folders imported from Sonarr, Radarr or Lidarr kept the
-- program's trailing slash ('/mnt/tv/'), while the API stores a folder
-- clean ('/mnt/tv') and compares clean paths, so adding to such a root
-- folder failed with "does not exist". Strip it, unless the clean path
-- is already a root folder (then the two are left for the user), and
-- only once per clean path.
UPDATE root_folders r
SET path = rtrim(r.path, '/')
WHERE r.path LIKE '%_/'
  AND rtrim(r.path, '/') <> ''
  AND NOT EXISTS (SELECT 1 FROM root_folders o WHERE o.path = rtrim(r.path, '/'))
  AND r.id = (
      SELECT min(t.id) FROM root_folders t WHERE rtrim(t.path, '/') = rtrim(r.path, '/')
  );
