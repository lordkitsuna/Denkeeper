//! A tracked download's state after a poll: upstream's `TrackDownload`
//! warnings with `FailedDownloadService.Check` and
//! `CompletedDownloadService.Check`, the checks that come before an
//! import; Radarr's for movie downloads (D138) and Lidarr's for music
//! (D177); and the state a download whose row was lost comes back in,
//! from its history.

use chrono::DateTime;
use chrono::Utc;
use denkeeper_db::downloads::StatusMessage;
use denkeeper_db::downloads::TrackedState;
use denkeeper_db::history::HistoryEventType;
use denkeeper_db::movies::MovieHistoryEvent;
use denkeeper_db::music::MusicHistoryEvent;
use denkeeper_download::DownloadClientItem;
use denkeeper_download::DownloadItemStatus;
use denkeeper_profiles::Library;
use serde_json::Value;

use crate::downloads::release_match::ReleaseMatch;
use crate::downloads::release_match::SeriesFound;

/// What a poll decided for one download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Evaluation {
    pub state: TrackedState,
    pub status: &'static str,
    pub messages: Vec<StatusMessage>,
}

/// What is already known about the download.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Known {
    /// The stored state; `downloading` for a new row.
    pub state: TrackedState,
    /// Denkeeper grabbed it (it has a grab time).
    pub grabbed: bool,
}

/// The state for `item` given the stored state and the title's match.
/// `None` keeps the stored state and messages: the download is past the
/// checks (`importPending`, `importing`, finished or ignored).
pub fn evaluate(
    known: Known,
    item: &DownloadClientItem,
    matched: &ReleaseMatch,
) -> Option<Evaluation> {
    if !matches!(
        known.state,
        TrackedState::Downloading | TrackedState::ImportBlocked
    ) {
        return None;
    }
    let mut warnings = Vec::new();
    let ambiguous_series = match &matched.series {
        SeriesFound::Ambiguous(titles) => Some(format!(
            "Unable to import automatically. Matches multiple series: {}",
            titles.join(", ")
        )),
        _ => None,
    };
    // Downloading or blocked, as it was.
    let mut state = known.state;

    match item.status {
        DownloadItemStatus::Failed if !known.grabbed => {
            warnings.push(
                "Download has failed wasn't grabbed by Denkeeper, skipping automatic download handling"
                    .to_owned(),
            );
        }
        // Upstream's `FailedDownloadService.Check`: the failure is handled
        // right after the poll (`failed::process_failed`).
        DownloadItemStatus::Failed => state = TrackedState::FailedPending,
        DownloadItemStatus::Completed => {
            if !known.grabbed
                && item
                    .category
                    .as_deref()
                    .is_none_or(|category| category.trim().is_empty())
            {
                warnings.extend(ambiguous_series);
                warnings.push(
                    "Download wasn't grabbed by Denkeeper and not in a category, Skipping."
                        .to_owned(),
                );
            } else if let Some(warning) = ambiguous_series {
                warnings.push(warning);
                state = TrackedState::ImportBlocked;
            } else if matched.series_id().is_none() {
                warnings.push(
                    "Series title mismatch; automatic import is not possible. Check the download troubleshooting entry on the wiki for common causes."
                        .to_owned(),
                );
                state = TrackedState::ImportBlocked;
            } else if matched.episodes_ambiguous {
                // D14, D21: a default chose between orderings that disagree.
                warnings.push(
                    "Episode numbering differs between orderings; import needs a review."
                        .to_owned(),
                );
                state = TrackedState::ImportBlocked;
            } else {
                state = TrackedState::ImportPending;
            }
        }
        _ => warnings.extend(ambiguous_series),
    }

    let messages = if warnings.is_empty() {
        Vec::new()
    } else {
        vec![StatusMessage {
            title: item.title.clone(),
            messages: warnings,
        }]
    };
    Some(Evaluation {
        state,
        status: if messages.is_empty() { "ok" } else { "warning" },
        messages,
    })
}

/// What a movie download's checks read (Radarr's `CompletedDownloadService`
/// and `FailedDownloadService`; D138).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MovieTrack {
    /// The movie the title names (Radarr's `GetMovie`).
    pub by_title: Option<i32>,
    /// The movie the grab history names.
    pub grabbed_movie: Option<i32>,
    /// The grab matched the movie by id outside an interactive search.
    pub grabbed_by_id: bool,
}

/// Radarr's checks for a movie download: as [`evaluate`], with its
/// messages. A title naming no movie falls back on the grab's movie,
/// unless the grab matched by id away from an interactive search.
pub fn evaluate_movie(
    known: Known,
    item: &DownloadClientItem,
    track: MovieTrack,
) -> Option<Evaluation> {
    if !matches!(
        known.state,
        TrackedState::Downloading | TrackedState::ImportBlocked
    ) {
        return None;
    }
    // Downloading or blocked, as it was.
    let mut state = known.state;
    let mut warnings = Vec::new();
    match item.status {
        DownloadItemStatus::Failed if !known.grabbed => warnings.push(
            "Download has failed wasn't grabbed by Denkeeper, skipping automatic download handling"
                .to_owned(),
        ),
        DownloadItemStatus::Failed => state = TrackedState::FailedPending,
        DownloadItemStatus::Completed => {
            if !known.grabbed
                && item
                    .category
                    .as_deref()
                    .is_none_or(|category| category.trim().is_empty())
            {
                warnings.push(
                    "Download wasn't grabbed by Denkeeper and not in a category, Skipping."
                        .to_owned(),
                );
            } else if track.by_title.is_some() {
                state = TrackedState::ImportPending;
            } else if track.grabbed_movie.is_none() {
                warnings.push(
                    "Movie title mismatch, automatic import is not possible. Manual Import required."
                        .to_owned(),
                );
                state = TrackedState::ImportBlocked;
            } else if track.grabbed_by_id {
                warnings.push(
                    "Found matching movie via grab history, but release was matched to movie by ID. Manual Import required."
                        .to_owned(),
                );
                state = TrackedState::ImportBlocked;
            } else {
                state = TrackedState::ImportPending;
            }
        }
        _ => {}
    }
    let messages = if warnings.is_empty() {
        Vec::new()
    } else {
        vec![StatusMessage {
            title: item.title.clone(),
            messages: warnings,
        }]
    };
    Some(Evaluation {
        state,
        status: if messages.is_empty() { "ok" } else { "warning" },
        messages,
    })
}

/// Lidarr's checks for a music download (`FailedDownloadService.Check`
/// and `CompletedDownloadService.Check`): as [`evaluate_movie`], with
/// its messages. `artist_known` is an artist from the title (Lidarr's
/// `GetArtist`) or the grab's.
pub fn evaluate_music(
    known: Known,
    item: &DownloadClientItem,
    artist_known: bool,
) -> Option<Evaluation> {
    if !matches!(
        known.state,
        TrackedState::Downloading | TrackedState::ImportBlocked
    ) {
        return None;
    }
    // Downloading or blocked, as it was.
    let mut state = known.state;
    let mut warnings = Vec::new();
    match item.status {
        DownloadItemStatus::Failed if !known.grabbed => {
            warnings.push("Download wasn't grabbed by Denkeeper, skipping".to_owned());
        }
        DownloadItemStatus::Failed => state = TrackedState::FailedPending,
        DownloadItemStatus::Completed => {
            if !known.grabbed
                && item
                    .category
                    .as_deref()
                    .is_none_or(|category| category.trim().is_empty())
            {
                warnings.push(
                    "Download wasn't grabbed by Denkeeper and not in a category, Skipping."
                        .to_owned(),
                );
            } else if artist_known {
                state = TrackedState::ImportPending;
            } else {
                warnings.push(
                    "Artist name mismatch, automatic import is not possible. Check the download troubleshooting entry on the wiki for common causes."
                        .to_owned(),
                );
                state = TrackedState::ImportBlocked;
            }
        }
        _ => {}
    }
    let messages = if warnings.is_empty() {
        Vec::new()
    } else {
        vec![StatusMessage {
            title: item.title.clone(),
            messages: warnings,
        }]
    };
    Some(Evaluation {
        state,
        status: if messages.is_empty() { "ok" } else { "warning" },
        messages,
    })
}

/// What a history row says of its download, the same for every library.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadEvent {
    DownloadFailed,
    DownloadIgnored,
    /// Sonarr's and Radarr's `DownloadFolderImported`, Lidarr's
    /// `DownloadImported`.
    DownloadImported,
    /// Lidarr's `AlbumImportIncomplete`.
    AlbumImportIncomplete,
    /// A grab, or an event that isn't about the download.
    Other,
}

impl From<HistoryEventType> for DownloadEvent {
    fn from(event: HistoryEventType) -> Self {
        match event {
            HistoryEventType::DownloadFailed => Self::DownloadFailed,
            HistoryEventType::DownloadIgnored => Self::DownloadIgnored,
            HistoryEventType::DownloadFolderImported => Self::DownloadImported,
            _ => Self::Other,
        }
    }
}

impl From<MovieHistoryEvent> for DownloadEvent {
    fn from(event: MovieHistoryEvent) -> Self {
        match event {
            MovieHistoryEvent::DownloadFailed => Self::DownloadFailed,
            MovieHistoryEvent::DownloadIgnored => Self::DownloadIgnored,
            MovieHistoryEvent::DownloadFolderImported => Self::DownloadImported,
            _ => Self::Other,
        }
    }
}

impl From<MusicHistoryEvent> for DownloadEvent {
    fn from(event: MusicHistoryEvent) -> Self {
        match event {
            MusicHistoryEvent::DownloadFailed => Self::DownloadFailed,
            MusicHistoryEvent::DownloadIgnored => Self::DownloadIgnored,
            MusicHistoryEvent::DownloadImported => Self::DownloadImported,
            MusicHistoryEvent::AlbumImportIncomplete => Self::AlbumImportIncomplete,
            _ => Self::Other,
        }
    }
}

/// A history row as [`history_state`] reads it.
#[derive(Debug, Clone, Copy)]
pub struct HistoryEvent<'a> {
    pub event_type: DownloadEvent,
    pub date: DateTime<Utc>,
    pub id: i32,
    /// The episode the row is for (the shows' rows).
    pub episode_id: Option<i32>,
    pub data: &'a Value,
}

/// The state a download whose tracked row was lost (its client deleted
/// and added again) comes back in, from its history, as upstream's
/// `TrackDownload` sets it (`GetStateFromHistory` over the latest download
/// event): failed, ignored or imported after its newest grab `grab`;
/// `None` keeps it downloading. `events` are the download's rows of the
/// library's outcome events, in any order. The shows' import counts only
/// once every episode in `grabbed` was imported from the download after
/// the grab, as upstream writes the download's `DownloadImported` only
/// then; Lidarr's incomplete album import comes back as `importFailed`
/// with its messages.
#[must_use]
pub fn history_state(
    library: Library,
    grab: &HistoryEvent<'_>,
    grabbed: &[i32],
    events: &[HistoryEvent<'_>],
) -> Option<Evaluation> {
    let after: Vec<&HistoryEvent<'_>> = events
        .iter()
        .filter(|event| (event.date, event.id) > (grab.date, grab.id))
        .collect();
    let latest = after.iter().max_by_key(|event| (event.date, event.id))?;
    let state = match (library, latest.event_type) {
        (_, DownloadEvent::DownloadFailed) => TrackedState::Failed,
        (_, DownloadEvent::DownloadIgnored) => TrackedState::Ignored,
        (Library::Series, DownloadEvent::DownloadImported) => {
            let all_imported = grabbed.iter().all(|episode| {
                after.iter().any(|event| {
                    event.event_type == DownloadEvent::DownloadImported
                        && event.episode_id == Some(*episode)
                })
            });
            if !all_imported {
                return None;
            }
            TrackedState::Imported
        }
        (Library::Movies | Library::Music, DownloadEvent::DownloadImported) => {
            TrackedState::Imported
        }
        (Library::Music, DownloadEvent::AlbumImportIncomplete) => {
            let messages: Vec<StatusMessage> = latest.data["statusMessages"]
                .as_str()
                .and_then(|stored| serde_json::from_str(stored).ok())
                .unwrap_or_default();
            return Some(Evaluation {
                state: TrackedState::ImportFailed,
                status: "warning",
                messages,
            });
        }
        _ => return None,
    };
    Some(Evaluation {
        state,
        status: "ok",
        messages: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event<'a>(
        event_type: impl Into<DownloadEvent>,
        id: i32,
        episode_id: i32,
        data: &'a Value,
    ) -> HistoryEvent<'a> {
        HistoryEvent {
            event_type: event_type.into(),
            date: DateTime::from_timestamp(1_700_000_000 + i64::from(id), 0).expect("a date"),
            id,
            episode_id: Some(episode_id),
            data,
        }
    }

    #[test]
    fn a_lost_download_comes_back_as_its_history_left_it() {
        let empty = Value::Null;
        let grab = event(HistoryEventType::Grabbed, 10, 1, &empty);
        let state = |library, events: &[HistoryEvent<'_>]| {
            history_state(library, &grab, &[1, 2], events).map(|evaluation| evaluation.state)
        };
        assert_eq!(state(Library::Series, &[]), None, "nothing after the grab");
        let imported = [
            event(HistoryEventType::DownloadFolderImported, 11, 1, &empty),
            event(HistoryEventType::DownloadFolderImported, 12, 2, &empty),
        ];
        assert_eq!(
            state(Library::Series, &imported),
            Some(TrackedState::Imported),
            "every episode imported"
        );
        assert_eq!(
            state(Library::Series, &imported[..1]),
            None,
            "one of two episodes imported: still to import"
        );
        let before = [
            event(HistoryEventType::DownloadFolderImported, 8, 1, &empty),
            event(HistoryEventType::DownloadFolderImported, 9, 2, &empty),
        ];
        assert_eq!(
            state(Library::Series, &before),
            None,
            "imported before a newer grab: imported again"
        );
        let failed = [
            event(HistoryEventType::DownloadFolderImported, 11, 1, &empty),
            event(HistoryEventType::DownloadFailed, 13, 1, &empty),
        ];
        assert_eq!(
            state(Library::Series, &failed),
            Some(TrackedState::Failed),
            "the latest"
        );
        let ignored = [event(MovieHistoryEvent::DownloadIgnored, 11, 1, &empty)];
        assert_eq!(
            state(Library::Movies, &ignored),
            Some(TrackedState::Ignored),
            "ignored"
        );
        let movie = [event(
            MovieHistoryEvent::DownloadFolderImported,
            11,
            0,
            &empty,
        )];
        assert_eq!(
            state(Library::Movies, &movie),
            Some(TrackedState::Imported),
            "the movie imported"
        );
        let album = [event(MusicHistoryEvent::DownloadImported, 11, 0, &empty)];
        assert_eq!(
            state(Library::Music, &album),
            Some(TrackedState::Imported),
            "Lidarr's DownloadImported"
        );
        let track = [event(MusicHistoryEvent::TrackFileImported, 11, 0, &empty)];
        assert_eq!(
            state(Library::Music, &track),
            None,
            "not one of the music's download events"
        );
    }

    #[test]
    fn an_incomplete_album_import_comes_back_with_its_messages() {
        let data = serde_json::json!({
            "statusMessages": r#"[{"title":"01.flac","messages":["Not an upgrade"]}]"#
        });
        let empty = Value::Null;
        let grab = event(MusicHistoryEvent::Grabbed, 10, 0, &empty);
        let evaluation = history_state(
            Library::Music,
            &grab,
            &[],
            &[event(
                MusicHistoryEvent::AlbumImportIncomplete,
                11,
                0,
                &data,
            )],
        )
        .expect("a state");
        assert_eq!(
            (evaluation.state, evaluation.status),
            (TrackedState::ImportFailed, "warning"),
            "{evaluation:?}"
        );
        assert_eq!(
            evaluation.messages,
            [StatusMessage {
                title: "01.flac".to_owned(),
                messages: vec!["Not an upgrade".to_owned()],
            }],
            "the stored messages"
        );
    }

    fn item(status: DownloadItemStatus, category: Option<&str>) -> DownloadClientItem {
        DownloadClientItem {
            download_id: "HASH".to_owned(),
            title: "Droned.S01E01.1080p".to_owned(),
            category: category.map(str::to_owned),
            output_path: "/downloads/Droned.S01E01.1080p".to_owned(),
            total_size: 1000,
            remaining_size: 0,
            remaining_time: None,
            seed_ratio: None,
            added: None,
            seeding_time: None,
            status,
            message: None,
            can_be_removed: false,
            can_move_files: false,
            has_post_import_category: false,
            on_hold: false,
        }
    }

    fn matched(series: SeriesFound, episodes_ambiguous: bool) -> ReleaseMatch {
        ReleaseMatch {
            series,
            episode_ids: vec![1],
            episodes_ambiguous,
        }
    }

    const NEW: Known = Known {
        state: TrackedState::Downloading,
        grabbed: false,
    };

    fn only_message(evaluation: &Evaluation) -> &str {
        assert_eq!(evaluation.messages.len(), 1, "{evaluation:?}");
        assert_eq!(evaluation.messages[0].messages.len(), 1, "{evaluation:?}");
        &evaluation.messages[0].messages[0]
    }

    #[test]
    fn a_completed_matched_download_waits_for_import() {
        let evaluation = evaluate(
            NEW,
            &item(DownloadItemStatus::Completed, Some("tv-sonarr")),
            &matched(SeriesFound::Found(3), false),
        )
        .expect("checked");
        assert_eq!(
            evaluation.state,
            TrackedState::ImportPending,
            "{evaluation:?}"
        );
        assert_eq!(evaluation.status, "ok", "{evaluation:?}");
    }

    #[test]
    fn completed_downloads_that_cannot_import_are_blocked_with_a_reason() {
        let completed = item(DownloadItemStatus::Completed, Some("tv-sonarr"));
        let cases = [
            (SeriesFound::NotFound, false, "Series title mismatch"),
            (SeriesFound::Unparsed, false, "Series title mismatch"),
            (
                SeriesFound::Ambiguous(vec!["Droned".to_owned(), "Droned (2020)".to_owned()]),
                false,
                "Matches multiple series: Droned, Droned (2020)",
            ),
            (SeriesFound::Found(3), true, "differs between orderings"),
        ];
        for (series, ambiguous, expected) in cases {
            let evaluation =
                evaluate(NEW, &completed, &matched(series.clone(), ambiguous)).expect("checked");
            assert_eq!(evaluation.state, TrackedState::ImportBlocked, "{series:?}");
            assert_eq!(evaluation.status, "warning", "{series:?}");
            assert!(
                only_message(&evaluation).contains(expected),
                "{evaluation:?}"
            );
            assert_eq!(
                evaluation.messages[0].title, completed.title,
                "titled by the download"
            );
        }
    }

    #[test]
    fn downloads_outside_a_category_are_skipped() {
        let evaluation = evaluate(
            NEW,
            &item(DownloadItemStatus::Completed, None),
            &matched(SeriesFound::Found(3), false),
        )
        .expect("checked");
        assert_eq!(
            evaluation.state,
            TrackedState::Downloading,
            "upstream skips, state unchanged"
        );
        assert!(
            only_message(&evaluation).contains("not in a category"),
            "{evaluation:?}"
        );
    }

    #[test]
    fn failed_downloads_denkeeper_did_not_grab_are_only_warned_about() {
        let evaluation = evaluate(
            NEW,
            &item(DownloadItemStatus::Failed, Some("tv-sonarr")),
            &matched(SeriesFound::Found(3), false),
        )
        .expect("checked");
        assert_eq!(
            evaluation.state,
            TrackedState::Downloading,
            "{evaluation:?}"
        );
        assert!(
            only_message(&evaluation).contains("wasn't grabbed"),
            "{evaluation:?}"
        );
    }

    #[test]
    fn a_blocked_download_is_checked_again_and_can_unblock() {
        let blocked = Known {
            state: TrackedState::ImportBlocked,
            grabbed: false,
        };
        let evaluation = evaluate(
            blocked,
            &item(DownloadItemStatus::Completed, Some("tv-sonarr")),
            &matched(SeriesFound::Found(3), false),
        )
        .expect("checked");
        assert_eq!(
            evaluation.state,
            TrackedState::ImportPending,
            "the series was added since"
        );
        assert!(evaluation.messages.is_empty(), "old warnings dropped");
    }

    #[test]
    fn downloads_past_the_checks_keep_their_state() {
        for state in [
            TrackedState::ImportPending,
            TrackedState::Importing,
            TrackedState::Imported,
            TrackedState::Failed,
            TrackedState::Ignored,
            TrackedState::FailedPending,
        ] {
            let known = Known {
                state,
                grabbed: true,
            };
            let result = evaluate(
                known,
                &item(DownloadItemStatus::Completed, Some("tv-sonarr")),
                &matched(SeriesFound::NotFound, false),
            );
            assert_eq!(result, None, "{state:?}");
        }
    }

    #[test]
    fn an_ambiguous_series_warns_while_downloading() {
        let evaluation = evaluate(
            NEW,
            &item(DownloadItemStatus::Downloading, Some("tv-sonarr")),
            &matched(
                SeriesFound::Ambiguous(vec!["A".to_owned(), "B".to_owned()]),
                false,
            ),
        )
        .expect("checked");
        assert_eq!(
            evaluation.state,
            TrackedState::Downloading,
            "{evaluation:?}"
        );
        assert_eq!(
            only_message(&evaluation),
            "Unable to import automatically. Matches multiple series: A, B",
            "upstream's WarnIfAmbiguous"
        );
    }

    #[test]
    fn failures_of_grabbed_downloads_are_handled() {
        let failed = item(DownloadItemStatus::Failed, Some("tv-sonarr"));
        let grabbed = Known {
            state: TrackedState::Downloading,
            grabbed: true,
        };
        let evaluation =
            evaluate(grabbed, &failed, &matched(SeriesFound::Found(1), false)).expect("checked");
        assert_eq!(evaluation.state, TrackedState::FailedPending);
    }

    #[test]
    fn movie_downloads_follow_radarrs_checks() {
        let grabbed = Known {
            state: TrackedState::Downloading,
            grabbed: true,
        };
        let done = item(DownloadItemStatus::Completed, Some("radarr"));
        let by_title = MovieTrack {
            by_title: Some(1),
            ..MovieTrack::default()
        };
        assert_eq!(
            evaluate_movie(grabbed, &done, by_title).unwrap().state,
            TrackedState::ImportPending
        );
        let from_history = MovieTrack {
            grabbed_movie: Some(1),
            ..MovieTrack::default()
        };
        assert_eq!(
            evaluate_movie(grabbed, &done, from_history).unwrap().state,
            TrackedState::ImportPending
        );
        let by_id = MovieTrack {
            grabbed_by_id: true,
            ..from_history
        };
        let blocked = evaluate_movie(grabbed, &done, by_id).unwrap();
        assert_eq!(
            (blocked.state, blocked.status),
            (TrackedState::ImportBlocked, "warning")
        );
        let unknown = evaluate_movie(grabbed, &done, MovieTrack::default()).unwrap();
        assert!(
            unknown.messages[0].messages[0].starts_with("Movie title mismatch"),
            "an unknown movie is told as a title mismatch: {}",
            unknown.messages[0].messages[0]
        );
        let failed = item(DownloadItemStatus::Failed, Some("radarr"));
        assert_eq!(
            evaluate_movie(grabbed, &failed, by_title).unwrap().state,
            TrackedState::FailedPending
        );
        let stranger = Known {
            state: TrackedState::Downloading,
            grabbed: false,
        };
        let loose = item(DownloadItemStatus::Completed, None);
        assert_eq!(
            evaluate_movie(stranger, &loose, by_title).unwrap().state,
            TrackedState::Downloading
        );
        let imported = Known {
            state: TrackedState::Imported,
            grabbed: true,
        };
        assert_eq!(evaluate_movie(imported, &done, by_title), None);
    }

    #[test]
    fn music_downloads_are_checked_as_lidarrs() {
        let grabbed = Known {
            state: TrackedState::Downloading,
            grabbed: true,
        };
        let stranger = Known {
            state: TrackedState::Downloading,
            grabbed: false,
        };
        let done = item(DownloadItemStatus::Completed, None);
        let pending = evaluate_music(grabbed, &done, true).unwrap();
        assert_eq!(
            (pending.state, pending.status),
            (TrackedState::ImportPending, "ok")
        );
        let blocked = evaluate_music(grabbed, &done, false).unwrap();
        assert_eq!(
            (blocked.state, blocked.status),
            (TrackedState::ImportBlocked, "warning")
        );
        assert!(
            blocked.messages[0].messages[0].starts_with("Artist name mismatch"),
            "an unknown artist is told as a name mismatch: {}",
            blocked.messages[0].messages[0]
        );
        let skipped = evaluate_music(stranger, &done, true).unwrap();
        assert_eq!(skipped.state, TrackedState::Downloading);
        assert!(
            skipped.messages[0].messages[0].contains("not in a category"),
            "a download outside the category is told why it is skipped: {}",
            skipped.messages[0].messages[0]
        );
        let in_category = item(DownloadItemStatus::Completed, Some("music"));
        assert_eq!(
            evaluate_music(stranger, &in_category, true).unwrap().state,
            TrackedState::ImportPending
        );
        let failed = item(DownloadItemStatus::Failed, None);
        assert_eq!(
            evaluate_music(grabbed, &failed, true).unwrap().state,
            TrackedState::FailedPending
        );
        assert_eq!(
            evaluate_music(stranger, &failed, true).unwrap().status,
            "warning"
        );
        let imported = Known {
            state: TrackedState::Imported,
            grabbed: true,
        };
        assert!(
            evaluate_music(imported, &done, true).is_none(),
            "an imported music download needs no more checks"
        );
    }
}
