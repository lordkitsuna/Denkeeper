//! Lidarr's `AudioTag.Write`, `Diff` and `AudioTagService.RemoveAllTags`
//! (D177): a track file's tags written with `lofty` where Lidarr uses
//! TagLib. Each format's own tag is edited in place, so fields Lidarr
//! doesn't write stay, then the fields Lidarr writes per format beside
//! TagLib's common ones. Writing blocks: call it from `spawn_blocking`.
//! Ported from Lidarr (GPLv3, Copyright Team Lidarr).

use std::borrow::Cow;
use std::path::Path;

use chrono::{Datelike, NaiveDate};
use lofty::aac::AacFile;
use lofty::ape::{ApeFile, ApeItem, ApeTag};
use lofty::config::{ParseOptions, WriteOptions};
use lofty::error::{FileEncodingError, FileParseError};
use lofty::file::{AudioFile, FileType, TaggedFileExt};
use lofty::flac::FlacFile;
use lofty::id3::v2::Id3v2Tag;
use lofty::iff::aiff::AiffFile;
use lofty::iff::wav::WavFile;
use lofty::mp4::{Atom, AtomData, AtomIdent, Ilst, Mp4File};
use lofty::mpeg::MpegFile;
use lofty::musepack::MpcFile;
use lofty::ogg::tag::VorbisComments;
use lofty::ogg::{OggPictureStorage, OpusFile, SpeexFile, VorbisFile};
use lofty::picture::{Picture, PictureType};
use lofty::prelude::ItemKey;
use lofty::tag::{ItemValue, MergeTag, SplitTag, Tag, TagItem};
use lofty::wavpack::WavPackFile;

use super::audio_tag::AudioTag;

/// Why a file's tags weren't written.
#[derive(Debug, thiserror::Error)]
pub enum TagWriteError {
    #[error("the file can't be read: {0}")]
    Read(#[from] FileParseError),
    #[error("{0:?} files can't be tagged")]
    Unsupported(FileType),
    #[error("the cover can't be read: {0}")]
    Cover(String),
    #[error("the tags can't be written: {0}")]
    Write(#[from] FileEncodingError),
}

/// One field Lidarr's `Diff` finds changed: (field, old value, new value).
pub type TagChange = (&'static str, Option<String>, Option<String>);

fn day(date: Option<NaiveDate>) -> Option<String> {
    date.map(|date| date.format("%Y-%m-%d").to_string())
}

fn joined(values: &[String]) -> Option<String> {
    (!values.is_empty()).then(|| values.join(" / "))
}

/// The MusicBrainz id fields a write sets: release, artist, album
/// artist, release group, release track and recording.
fn musicbrainz_ids(tag: &AudioTag) -> [&Option<String>; 6] {
    [
        &tag.musicbrainz_release_id,
        &tag.musicbrainz_artist_id,
        &tag.musicbrainz_release_artist_id,
        &tag.musicbrainz_release_group_id,
        &tag.musicbrainz_track_id,
        &tag.musicbrainz_recording_id,
    ]
}

/// Lidarr's `AudioTag.Diff`: the fields `new` changes, in Lidarr's
/// order; nothing when either side couldn't be read. Not Lidarr's: the
/// MusicBrainz ids `new` leaves out but the file has (a local album's,
/// D198) are a change too, `MusicBrainz Ids`, so the file is written
/// without them.
#[must_use]
pub fn tag_diff(old: &AudioTag, new: &AudioTag) -> Vec<TagChange> {
    let mut changes = Vec::new();
    if !old.is_valid || !new.is_valid {
        return changes;
    }
    let mut text = |field, old: &Option<String>, new: &Option<String>| {
        if old != new {
            changes.push((field, old.clone(), new.clone()));
        }
    };
    text("Title", &old.title, &new.title);
    if old.performers != new.performers {
        changes.push(("Artist", joined(&old.performers), joined(&new.performers)));
    }
    if old.album != new.album {
        changes.push(("Album", old.album.clone(), new.album.clone()));
    }
    if old.album_artists != new.album_artists {
        changes.push((
            "Album Artist",
            joined(&old.album_artists),
            joined(&new.album_artists),
        ));
    }
    let mut number = |field, old: u32, new: u32| {
        if old != new {
            changes.push((field, Some(old.to_string()), Some(new.to_string())));
        }
    };
    number("Track", old.track, new.track);
    number("Track Count", old.track_count, new.track_count);
    number("Disc", old.disc, new.disc);
    number("Disc Count", old.disc_count, new.disc_count);
    if old.media != new.media {
        changes.push(("Media Format", old.media.clone(), new.media.clone()));
    }
    if old.date != new.date {
        changes.push(("Date", day(old.date), day(new.date)));
    }
    if old.original_release_date != new.original_release_date {
        // ID3v2.3 keeps only the year of the original release.
        match old.original_release_date {
            Some(date) if date.month() == 1 && date.day() == 1 => {
                let new_year = new.original_release_date.map(|date| date.year());
                if Some(date.year()) != new_year {
                    changes.push((
                        "Original Year",
                        Some(date.year().to_string()),
                        new_year.map(|year| year.to_string()),
                    ));
                }
            }
            _ => changes.push((
                "Original Release Date",
                day(old.original_release_date),
                day(new.original_release_date),
            )),
        }
    }
    if old.publisher != new.publisher {
        changes.push(("Label", old.publisher.clone(), new.publisher.clone()));
    }
    if old.genres != new.genres {
        changes.push((
            "Genres",
            Some(old.genres.join(" / ")),
            Some(new.genres.join(" / ")),
        ));
    }
    if old.image_size != new.image_size {
        changes.push((
            "Image Size",
            Some(old.image_size.to_string()),
            Some(new.image_size.to_string()),
        ));
    }
    let dropped: Vec<&str> = musicbrainz_ids(old)
        .into_iter()
        .zip(musicbrainz_ids(new))
        .filter(|(_, new)| new.is_none())
        .filter_map(|(old, _)| old.as_deref())
        .collect();
    if !dropped.is_empty() {
        changes.push(("MusicBrainz Ids", Some(dropped.join(" / ")), None));
    }
    changes
}

/// TagLib's common fields, as Lidarr sets them, on a format's tag split
/// into `lofty`'s common one. `label` is the key TagLib's `Publisher`
/// takes in this format.
fn write_common(tag: &mut Tag, new: &AudioTag, label: ItemKey, cover: Option<&Picture>) {
    let set = |tag: &mut Tag, key: ItemKey, value: Option<&str>| {
        tag.remove_key(key);
        if let Some(value) = value.filter(|value| !value.is_empty()) {
            tag.insert_text(key, value.to_owned());
        }
    };
    let set_all = |tag: &mut Tag, key: ItemKey, values: &[String]| {
        tag.remove_key(key);
        for value in values {
            tag.push(TagItem::new(key, ItemValue::Text(value.clone())));
        }
    };
    set(tag, ItemKey::TrackTitle, new.title.as_deref());
    set_all(tag, ItemKey::TrackArtist, &new.performers);
    set_all(tag, ItemKey::AlbumArtist, &new.album_artists);
    set(tag, ItemKey::AlbumTitle, new.album.as_deref());
    let number = |value: u32| (value > 0).then(|| value.to_string());
    set(tag, ItemKey::TrackNumber, number(new.track).as_deref());
    set(tag, ItemKey::TrackTotal, number(new.track_count).as_deref());
    set(tag, ItemKey::DiscNumber, number(new.disc).as_deref());
    set(tag, ItemKey::DiscTotal, number(new.disc_count).as_deref());
    set(tag, label, new.publisher.as_deref());
    set_all(tag, ItemKey::Genre, &new.genres);
    set(tag, ItemKey::OriginalMediaType, new.media.as_deref());
    set(tag, ItemKey::RecordingDate, day(new.date).as_deref());
    set(
        tag,
        ItemKey::OriginalReleaseDate,
        day(new.original_release_date).as_deref(),
    );
    set(
        tag,
        ItemKey::ReleaseCountry,
        new.musicbrainz_release_country.as_deref(),
    );
    set(
        tag,
        ItemKey::MusicBrainzReleaseType,
        new.musicbrainz_release_type.as_deref(),
    );
    for (key, value) in [
        (ItemKey::MusicBrainzReleaseId, &new.musicbrainz_release_id),
        (ItemKey::MusicBrainzArtistId, &new.musicbrainz_artist_id),
        (
            ItemKey::MusicBrainzReleaseArtistId,
            &new.musicbrainz_release_artist_id,
        ),
        (
            ItemKey::MusicBrainzReleaseGroupId,
            &new.musicbrainz_release_group_id,
        ),
        (ItemKey::MusicBrainzTrackId, &new.musicbrainz_track_id),
        (
            ItemKey::MusicBrainzRecordingId,
            &new.musicbrainz_recording_id,
        ),
    ] {
        set(tag, key, value.as_deref());
    }
    // Lidarr replaces the pictures only with a cover to embed.
    if let Some(cover) = cover {
        while !tag.pictures().is_empty() {
            tag.remove_picture(0);
        }
        tag.push_picture(cover.clone());
    }
}

/// Edits a format's tag through `lofty`'s common one, keeping what the
/// common tag doesn't carry.
fn rewrite<T, R>(slot: &mut T, new: &AudioTag, label: ItemKey, cover: Option<&Picture>)
where
    T: SplitTag<Remainder = R> + Default,
    R: MergeTag<Merged = T>,
{
    let (rest, mut common) = std::mem::take(slot).split_tag();
    write_common(&mut common, new, label, cover);
    *slot = rest.merge_tag(common);
}

/// Lidarr's ID3v2 extras: the media (TMED, common), dates (common) and
/// the album comment; TagLib's release status as a user text frame.
fn id3v2_extras(tag: &mut Id3v2Tag, new: &AudioTag) {
    for (description, value) in [
        ("MusicBrainz Album Status", &new.musicbrainz_release_status),
        ("MusicBrainz Album Comment", &new.musicbrainz_album_comment),
    ] {
        let _ = tag.remove_user_text(description);
        if let Some(value) = value.as_deref().filter(|value| !value.is_empty()) {
            let _ = tag.insert_user_text(description.to_owned(), value.to_owned());
        }
    }
}

/// Lidarr's Xiph extras, Picard's alternate names written too.
fn vorbis_extras(comments: &mut VorbisComments, new: &AudioTag) {
    let count = |value: u32| (value > 0).then(|| value.to_string());
    let original_year = new
        .original_release_date
        .map(|date| date.year().to_string());
    for (key, value) in [
        ("TRACKTOTAL", count(new.track_count)),
        ("TOTALTRACKS", count(new.track_count)),
        ("TOTALDISCS", count(new.disc_count)),
        ("ORIGINALYEAR", original_year),
        ("LABEL", new.publisher.clone()),
        (
            "MUSICBRAINZ_ALBUMCOMMENT",
            new.musicbrainz_album_comment.clone(),
        ),
        (
            "MUSICBRAINZ_ALBUMSTATUS",
            new.musicbrainz_release_status.clone(),
        ),
        ("RELEASESTATUS", new.musicbrainz_release_status.clone()),
        ("RELEASETYPE", new.musicbrainz_release_type.clone()),
    ] {
        let _ = comments.remove(key).count();
        if let Some(value) = value.filter(|value| !value.is_empty()) {
            comments.insert(key.to_owned(), value);
        }
    }
}

/// Lidarr's APE extras.
fn ape_extras(tag: &mut ApeTag, new: &AudioTag) {
    let original_year = new
        .original_release_date
        .map(|date| date.year().to_string());
    for (key, value) in [
        ("Year", day(new.date)),
        ("Original Date", day(new.original_release_date)),
        ("Original Year", original_year),
        ("Media", new.media.clone()),
        ("Label", new.publisher.clone()),
        (
            "MUSICBRAINZ_ALBUMCOMMENT",
            new.musicbrainz_album_comment.clone(),
        ),
    ] {
        tag.remove(key);
        if let Some(value) = value.filter(|value| !value.is_empty())
            && let Ok(item) = ApeItem::new(key.to_owned(), ItemValue::Text(value))
        {
            tag.insert(item);
        }
    }
}

/// Lidarr's MP4 extras, as iTunes' freeform atoms.
fn mp4_extras(tag: &mut Ilst, new: &AudioTag) {
    let original_year = new
        .original_release_date
        .map(|date| date.year().to_string());
    for (name, value) in [
        ("Original Date", day(new.original_release_date)),
        ("Original Year", original_year),
        (
            "MusicBrainz Album Comment",
            new.musicbrainz_album_comment.clone(),
        ),
    ] {
        let ident = AtomIdent::Freeform {
            mean: Cow::Borrowed("com.apple.iTunes"),
            name: Cow::Borrowed(name),
        };
        let _ = tag.remove(&ident).count();
        if let Some(value) = value.filter(|value| !value.is_empty()) {
            let ident = AtomIdent::Freeform {
                mean: Cow::Owned("com.apple.iTunes".to_owned()),
                name: Cow::Owned(name.to_owned()),
            };
            tag.insert(Atom::new(ident, AtomData::UTF8(value)));
        }
    }
}

/// The file's kind by its content (then its extension), so a copy under
/// a temporary name (D181) is read as what it is.
fn probed(
    path: &Path,
) -> Result<lofty::probe::Probe<std::io::BufReader<std::fs::File>>, TagWriteError> {
    Ok(lofty::probe::Probe::open(path)?
        .guess_file_type()
        .map_err(FileParseError::from)?)
}

fn read<F: AudioFile>(path: &Path) -> Result<F, TagWriteError> {
    let mut file = std::fs::File::open(path).map_err(FileParseError::from)?;
    Ok(F::read_from(&mut file, ParseOptions::new())?)
}

/// Lidarr's `AudioTag.Write`: `new`'s fields into the file's own tag,
/// with `cover` (an image file's bytes) as its only picture when given.
///
/// # Errors
/// A file that can't be read, of a kind without a writable tag, an
/// unreadable cover or a failed write.
pub fn write_audio_tag(
    path: &Path,
    new: &AudioTag,
    cover: Option<&[u8]>,
) -> Result<(), TagWriteError> {
    let cover = cover
        .map(|bytes| {
            let mut picture = Picture::from_reader(&mut &bytes[..])
                .map_err(|e| TagWriteError::Cover(e.to_string()))?;
            picture.set_pic_type(PictureType::CoverFront);
            Ok::<_, TagWriteError>(picture)
        })
        .transpose()?;
    let options = WriteOptions::default();
    let file_type = probed(path)?.read()?.file_type();
    macro_rules! id3v2_file {
        ($kind:ty) => {{
            let mut file: $kind = read(path)?;
            let mut tag = file.remove_id3v2().unwrap_or_default();
            rewrite(&mut tag, new, ItemKey::Publisher, cover.as_ref());
            id3v2_extras(&mut tag, new);
            file.set_id3v2(tag);
            file.save_to_path(path, options)?;
        }};
    }
    macro_rules! ogg_file {
        ($kind:ty) => {{
            let mut file: $kind = read(path)?;
            let comments = file.vorbis_comments_mut();
            rewrite(comments, new, ItemKey::Label, cover.as_ref());
            vorbis_extras(comments, new);
            file.save_to_path(path, options)?;
        }};
    }
    macro_rules! ape_file {
        ($kind:ty) => {{
            let mut file: $kind = read(path)?;
            let mut tag = file.remove_ape().unwrap_or_default();
            rewrite(&mut tag, new, ItemKey::Label, cover.as_ref());
            ape_extras(&mut tag, new);
            file.set_ape(tag);
            file.save_to_path(path, options)?;
        }};
    }
    match file_type {
        FileType::Mpeg => id3v2_file!(MpegFile),
        FileType::Aac => id3v2_file!(AacFile),
        FileType::Aiff => id3v2_file!(AiffFile),
        FileType::Wav => id3v2_file!(WavFile),
        FileType::Flac => {
            let mut file: FlacFile = read(path)?;
            let mut comments = file.remove_vorbis_comments().unwrap_or_default();
            rewrite(&mut comments, new, ItemKey::Label, cover.as_ref());
            vorbis_extras(&mut comments, new);
            file.set_vorbis_comments(comments);
            // FLAC keeps its pictures beside the comments: a cover
            // replaces those too.
            if cover.is_some() {
                let kinds: Vec<PictureType> = file
                    .pictures()
                    .iter()
                    .map(|(picture, _)| picture.pic_type())
                    .collect();
                for kind in kinds {
                    file.remove_picture_type(kind);
                }
            }
            file.save_to_path(path, options)?;
        }
        FileType::Opus => ogg_file!(OpusFile),
        FileType::Vorbis => ogg_file!(VorbisFile),
        FileType::Speex => ogg_file!(SpeexFile),
        FileType::Mp4 => {
            let mut file: Mp4File = read(path)?;
            let mut tag = file.remove_ilst().unwrap_or_default();
            rewrite(&mut tag, new, ItemKey::Publisher, cover.as_ref());
            mp4_extras(&mut tag, new);
            file.set_ilst(tag);
            file.save_to_path(path, options)?;
        }
        FileType::Ape => ape_file!(ApeFile),
        FileType::WavPack => ape_file!(WavPackFile),
        FileType::Mpc => ape_file!(MpcFile),
        other => return Err(TagWriteError::Unsupported(other)),
    }
    Ok(())
}

/// `AudioTagService.RemoveAllTags`: every tag the file has, for "scrub
/// audio tags" before a write.
///
/// # Errors
/// A file that can't be read or written.
pub fn remove_all_tags(path: &Path) -> Result<(), TagWriteError> {
    let file = probed(path)?.read()?;
    for tag in file.tags() {
        let mut writable = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .map_err(FileParseError::from)?;
        tag.tag_type()
            .remove_from(&mut writable, WriteOptions::default())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use lofty::id3::v2::Id3v2Tag;
    use lofty::tag::TagExt;

    use super::*;
    use crate::music_import::audio_tag::read_audio_tag;
    use crate::music_import::audio_tag::test_files::{flac, mp3};

    fn wanted() -> AudioTag {
        AudioTag {
            title: Some("One".to_owned()),
            performers: vec!["Made Up Band".to_owned()],
            album_artists: vec!["Made Up Band".to_owned()],
            track: 2,
            track_count: 9,
            album: Some("First".to_owned()),
            disc: 1,
            disc_count: 2,
            media: Some("CD".to_owned()),
            date: NaiveDate::from_ymd_opt(2001, 3, 4),
            original_release_date: NaiveDate::from_ymd_opt(1999, 5, 6),
            publisher: Some("Made Up Records".to_owned()),
            genres: vec!["Rock".to_owned(), "Pop".to_owned()],
            musicbrainz_release_country: Some("GB".to_owned()),
            musicbrainz_release_status: Some("official".to_owned()),
            musicbrainz_release_type: Some("album".to_owned()),
            musicbrainz_release_id: Some("release-1".to_owned()),
            musicbrainz_artist_id: Some("artist-1".to_owned()),
            musicbrainz_release_artist_id: Some("artist-1".to_owned()),
            musicbrainz_release_group_id: Some("group-1".to_owned()),
            musicbrainz_track_id: Some("track-1".to_owned()),
            musicbrainz_recording_id: Some("recording-1".to_owned()),
            musicbrainz_album_comment: Some("Deluxe".to_owned()),
            is_valid: true,
            ..AudioTag::default()
        }
    }

    /// The fields a write sets, as read back.
    fn assert_written(read: &AudioTag) {
        let wanted = wanted();
        assert!(
            read.is_valid,
            "the written file reads back as a valid tag: {read:?}"
        );
        assert_eq!(read.title, wanted.title);
        assert_eq!(read.performers, wanted.performers);
        assert_eq!(read.album_artists, wanted.album_artists);
        assert_eq!((read.track, read.track_count), (2, 9));
        assert_eq!((read.disc, read.disc_count), (1, 2));
        assert_eq!(read.album, wanted.album);
        assert_eq!(read.media, wanted.media);
        assert_eq!(read.date, wanted.date);
        assert_eq!(read.original_release_date, wanted.original_release_date);
        assert_eq!(read.publisher, wanted.publisher);
        assert_eq!(read.genres, wanted.genres);
        assert_eq!(
            read.musicbrainz_release_country,
            wanted.musicbrainz_release_country
        );
        assert_eq!(
            read.musicbrainz_release_status,
            wanted.musicbrainz_release_status
        );
        assert_eq!(
            read.musicbrainz_release_type,
            wanted.musicbrainz_release_type
        );
        assert_eq!(read.musicbrainz_release_id, wanted.musicbrainz_release_id);
        assert_eq!(read.musicbrainz_artist_id, wanted.musicbrainz_artist_id);
        assert_eq!(
            read.musicbrainz_release_artist_id,
            wanted.musicbrainz_release_artist_id
        );
        assert_eq!(
            read.musicbrainz_release_group_id,
            wanted.musicbrainz_release_group_id
        );
        assert_eq!(read.musicbrainz_track_id, wanted.musicbrainz_track_id);
        assert_eq!(
            read.musicbrainz_recording_id,
            wanted.musicbrainz_recording_id
        );
        assert_eq!(
            read.musicbrainz_album_comment,
            wanted.musicbrainz_album_comment
        );
        assert!(
            tag_diff(read, &wanted).is_empty(),
            "{:?}",
            tag_diff(read, &wanted)
        );
    }

    /// A 1x1 PNG.
    const PNG: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f,
        0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    #[test]
    fn flac_tags_are_written_and_others_kept() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("one.flac");
        flac(&path, 10);
        let mut comments = VorbisComments::default();
        comments.push("COMMENT".to_owned(), "kept".to_owned());
        comments.push("TITLE".to_owned(), "Old".to_owned());
        comments
            .save_to_path(&path, WriteOptions::default())
            .unwrap();
        let before = read_audio_tag(&path);
        let changes = tag_diff(&before, &wanted());
        assert_eq!(
            changes[0],
            ("Title", Some("Old".to_owned()), Some("One".to_owned()))
        );

        write_audio_tag(&path, &wanted(), Some(PNG)).unwrap();
        let read = read_audio_tag(&path);
        assert_eq!(read.image_size, PNG.len() as u64);
        let mut written = wanted();
        written.image_size = PNG.len() as u64;
        assert_written(&AudioTag {
            image_size: 0,
            ..read.clone()
        });
        assert!(
            tag_diff(&read, &written).is_empty(),
            "the tags read back are the tags written: {:?}",
            tag_diff(&read, &written)
        );
        let file: FlacFile = read_file(&path);
        let comments = file.vorbis_comments().unwrap();
        assert_eq!(comments.get("COMMENT"), Some("kept"));
        assert_eq!(comments.get("TOTALTRACKS"), Some("9"));
        assert_eq!(comments.get("ORIGINALYEAR"), Some("1999"));
        assert_eq!(comments.get("RELEASETYPE"), Some("album"));

        // Writing again without a cover keeps it; nulls clear fields.
        let mut fewer = wanted();
        fewer.musicbrainz_album_comment = None;
        fewer.genres.clear();
        write_audio_tag(&path, &fewer, None).unwrap();
        let read = read_audio_tag(&path);
        assert_eq!(read.image_size, PNG.len() as u64);
        assert_eq!(read.musicbrainz_album_comment, None);
        assert!(
            read.genres.is_empty(),
            "genres left out of a write are removed: {:?}",
            read.genres
        );

        remove_all_tags(&path).unwrap();
        let read = read_audio_tag(&path);
        assert_eq!(read.title, None);
        assert_eq!(read.image_size, 0);
    }

    fn read_file<F: AudioFile>(path: &Path) -> F {
        read(path).unwrap()
    }

    #[test]
    fn mp3_tags_are_written_and_others_kept() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("one.mp3");
        mp3(&path, false);
        let mut id3 = Id3v2Tag::new();
        let _ = id3.insert_user_text("Other".to_owned(), "kept".to_owned());
        id3.save_to_path(&path, WriteOptions::default()).unwrap();

        write_audio_tag(&path, &wanted(), Some(PNG)).unwrap();
        let read = read_audio_tag(&path);
        assert_eq!(read.image_size, PNG.len() as u64);
        assert_written(&AudioTag {
            image_size: 0,
            ..read
        });
        let file: MpegFile = read_file(&path);
        assert_eq!(file.id3v2().unwrap().get_user_text("Other"), Some("kept"));
    }

    #[test]
    fn unreadable_files_are_refused() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("one.flac");
        std::fs::write(&path, b"not audio").unwrap();
        assert!(
            matches!(
                write_audio_tag(&path, &wanted(), None),
                Err(TagWriteError::Read(_))
            ),
            "a file that isn't audio is refused before any write"
        );
    }

    #[test]
    fn diffs_follow_lidarrs() {
        let old = wanted();
        let mut new = wanted();
        new.performers = vec!["A".to_owned(), "B".to_owned()];
        new.track = 3;
        new.original_release_date = NaiveDate::from_ymd_opt(1998, 2, 3);
        new.image_size = 10;
        assert_eq!(
            tag_diff(&old, &new),
            vec![
                (
                    "Artist",
                    Some("Made Up Band".to_owned()),
                    Some("A / B".to_owned())
                ),
                ("Track", Some("2".to_owned()), Some("3".to_owned())),
                (
                    "Original Release Date",
                    Some("1999-05-06".to_owned()),
                    Some("1998-02-03".to_owned())
                ),
                ("Image Size", Some("0".to_owned()), Some("10".to_owned())),
            ]
        );
        // A first of January stands for a year only (ID3v2.3).
        let mut year_only = wanted();
        year_only.original_release_date = NaiveDate::from_ymd_opt(1999, 1, 1);
        let mut same_year = wanted();
        same_year.original_release_date = NaiveDate::from_ymd_opt(1999, 7, 8);
        assert!(
            tag_diff(&year_only, &same_year).is_empty(),
            "a first of January matches any day of its year: {:?}",
            tag_diff(&year_only, &same_year)
        );
        let invalid = AudioTag::default();
        assert!(
            tag_diff(&invalid, &new).is_empty(),
            "a tag that couldn't be read has nothing to compare: {:?}",
            tag_diff(&invalid, &new)
        );
    }

    #[test]
    fn ids_left_out_are_a_change_and_are_removed() {
        let old = wanted();
        let mut local = wanted();
        local.musicbrainz_release_id = None;
        local.musicbrainz_recording_id = None;
        assert_eq!(
            tag_diff(&old, &local),
            vec![(
                "MusicBrainz Ids",
                Some("release-1 / recording-1".to_owned()),
                None
            )],
            "a local album's file loses its ids"
        );
        assert!(
            tag_diff(&local, &old).is_empty(),
            "ids added are no change of Lidarr's"
        );

        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("one.flac");
        flac(&path, 10);
        write_audio_tag(&path, &old, None).unwrap();
        assert_eq!(
            read_audio_tag(&path).musicbrainz_release_id.as_deref(),
            Some("release-1"),
            "written first"
        );
        let mut none = wanted();
        for id in [
            &mut none.musicbrainz_release_id,
            &mut none.musicbrainz_artist_id,
            &mut none.musicbrainz_release_artist_id,
            &mut none.musicbrainz_release_group_id,
            &mut none.musicbrainz_track_id,
            &mut none.musicbrainz_recording_id,
        ] {
            *id = None;
        }
        write_audio_tag(&path, &none, None).unwrap();
        let read = read_audio_tag(&path);
        assert!(
            musicbrainz_ids(&read).iter().all(|id| id.is_none()),
            "every id is gone: {read:?}"
        );
        assert_eq!(read.title, none.title, "the rest is written");
        assert_eq!(read.album, none.album, "the rest is written");
    }
}
