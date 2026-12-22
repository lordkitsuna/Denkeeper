-- Releases found by their tracks' recordings, for files AcoustID
-- identified (Lidarr's `FindByRecordingId`; D177, 19k).
CREATE INDEX tracks_recording ON tracks (foreign_recording_id);
