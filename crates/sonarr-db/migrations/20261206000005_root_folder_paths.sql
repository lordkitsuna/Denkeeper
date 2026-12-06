-- Series find their root folder by path when read, as upstream's
-- GetBestRootFolderPath does (D17): a stored id would be a second truth, and
-- deleting a root folder must never touch series.
ALTER TABLE series DROP COLUMN root_folder_id;
