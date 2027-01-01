//! The options sections of Settings (D92): Indexers > Options, Download
//! Clients > Options, Media Management's options and the UI page, each a
//! form over its resource (Indexers > Options over Radarr's
//! `/api/v3/config/indexer`, which adds the movies' options). Media
//! Management's All tab and its series' Options share Sonarr's resource;
//! the movies' and the music's Options are over Radarr's and Lidarr's
//! (D171, D177, D269).
//! Upstream:
//! `frontend/src/Settings/{Indexers,DownloadClients}/Options`,
//! `Settings/MediaManagement` and `Settings/UI`, with their English labels.

use askama::Template;
use axum::Extension;
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::client_info::ClientInfo;
use crate::season_packs;
use crate::ui::api_client::ApiCallError;
use crate::ui::form::{field, posted};
use crate::ui::page_frame::{self, PageFrame, SettingsTabs, Tab};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

/// How a setting is edited.
#[derive(Debug, Clone, Copy)]
enum Kind {
    Toggle,
    /// A whole number, with its unit.
    Number(&'static str),
    /// A number with decimals (a percentage).
    Decimal(&'static str),
    Text,
    /// Choices: the API's value and the label.
    Select(&'static [(&'static str, &'static str)]),
    /// Choices whose API values are numbers.
    NumberSelect(&'static [(i64, &'static str)]),
}

/// One setting: its API name, label, help and kind.
struct Setting {
    name: &'static str,
    label: &'static str,
    help: &'static str,
    kind: Kind,
}

const fn setting(
    name: &'static str,
    label: &'static str,
    help: &'static str,
    kind: Kind,
) -> Setting {
    Setting {
        name,
        label,
        help,
        kind,
    }
}

/// A group of settings under a heading.
struct Group {
    title: &'static str,
    settings: &'static [Setting],
}

/// One settings resource with its page.
struct Section {
    title: &'static str,
    /// Where the page is, under the URL base.
    page: &'static str,
    /// The page it belongs to, for the sidebar and the way back.
    parent: &'static str,
    api: &'static str,
    groups: &'static [Group],
    /// Other resources' settings on the same page and form, saved after
    /// this one's, in order.
    also: &'static [Part],
}

/// One resource's settings on a page.
#[derive(Clone, Copy)]
struct Part {
    api: &'static str,
    /// Put before its settings' names in the form, as two resources may
    /// have a setting of the same name (`fileDate`); empty for the
    /// section's own.
    prefix: &'static str,
    groups: &'static [Group],
}

impl Section {
    /// Its own resource's part.
    fn own(&self) -> Part {
        Part {
            api: self.api,
            prefix: "",
            groups: self.groups,
        }
    }

    /// Every resource on the page, in the order they are saved.
    fn parts(&self) -> impl Iterator<Item = Part> {
        std::iter::once(self.own()).chain(self.also.iter().copied())
    }
}

const INDEXER_OPTIONS: Section = Section {
    title: "Indexer Options",
    page: "/settings/indexers/options",
    parent: "/settings/indexers",
    // Radarr's resource: the shared options and the movies' own (D134).
    api: "/api/v3/config/indexer",
    groups: &[
        Group {
            title: "Options",
            settings: &[
                setting(
                    "minimumAge",
                    "Minimum Age",
                    "Usenet only: Minimum age in minutes of NZBs before they are grabbed. Use this to give new releases time to propagate to your usenet provider.",
                    Kind::Number("minutes"),
                ),
                setting(
                    "retention",
                    "Retention",
                    "Usenet only: Set to zero to set for unlimited retention",
                    Kind::Number("days"),
                ),
                setting(
                    "maximumSize",
                    "Maximum Size",
                    "Maximum size for a release to be grabbed in MB. Set to zero to set to unlimited",
                    Kind::Number("MB"),
                ),
                setting(
                    "rssSyncInterval",
                    "RSS Sync Interval",
                    "Interval in minutes, 10 to 1440 (a day). Set to zero to disable (this will stop all automatic release grabbing). Over 120 minutes, a busy indexer's feed may roll past releases between syncs; searches still find them.",
                    Kind::Number("minutes"),
                ),
            ],
        },
        Group {
            title: "Movies",
            settings: &[
                setting(
                    "preferIndexerFlags",
                    "Prefer Indexer Flags",
                    "Prioritize releases with special flags",
                    Kind::Toggle,
                ),
                setting(
                    "availabilityDelay",
                    "Availability Delay",
                    "Amount of time before or after available date to search for Movie",
                    Kind::Number("days"),
                ),
                setting(
                    "whitelistedHardcodedSubs",
                    "Whitelisted Subtitle Tags",
                    "Subtitle tags set here will not be considered hardcoded",
                    Kind::Text,
                ),
                setting(
                    "allowHardcodedSubs",
                    "Allow Hardcoded Subs",
                    "Detected hardcoded subs will be automatically downloaded",
                    Kind::Toggle,
                ),
            ],
        },
    ],
    also: &[],
};

const DOWNLOAD_CLIENT_OPTIONS: Section = Section {
    title: "Download Client Options",
    page: "/settings/downloadclients/options",
    parent: "/settings/downloadclients",
    api: "/api/v5/settings/downloadclient",
    groups: &[
        Group {
            title: "Completed Download Handling",
            settings: &[
                setting(
                    "enableCompletedDownloadHandling",
                    "Enable",
                    "Automatically import completed downloads from download client",
                    Kind::Toggle,
                ),
                setting(
                    "downloadClientWorkingFolders",
                    "Download Client Working Folders",
                    "Files under folders whose name starts with one of these (separated by |) aren't imported yet: the client is still unpacking them.",
                    Kind::Text,
                ),
            ],
        },
        Group {
            title: "Failed Download Handling",
            settings: &[
                setting(
                    "autoRedownloadFailed",
                    "Redownload Failed",
                    "Automatically search for and attempt to download a different release",
                    Kind::Toggle,
                ),
                setting(
                    "autoRedownloadFailedFromInteractiveSearch",
                    "Redownload Failed from Interactive Search",
                    "Automatically search for and attempt to download a different release when failed release was grabbed from interactive search",
                    Kind::Toggle,
                ),
            ],
        },
        Group {
            title: "Stalled Download Handling",
            settings: &[setting(
                STALLED_MINUTES,
                "Fail Stalled Downloads After",
                "A download Denkeeper grabbed that hasn't moved for this long is failed: blocklisted, removed from the client and, as set above, searched for again. Queued and paused downloads don't count. 0 leaves stalled downloads alone.",
                Kind::Number("minutes"),
            )],
        },
        Group {
            title: "Deleted Items",
            settings: &[setting(
                REMOVE_DELETED,
                "Remove Downloads of Deleted Items",
                "Deleting a series, movie or artist removes its downloads from the client with their data, as Activity > Cleanup does, finished or not. A download with a file still hardlinked into the library stays. Turn off to keep seeding them.",
                Kind::Toggle,
            )],
        },
        Group {
            title: "Downloads Waiting for Removal",
            settings: &[setting(
                REMOVE_AWAITING_ON_SEED_GOAL,
                "Downloads not imported as upgrades: remove after the client's seed goal",
                "A show or movie download none of whose files was an upgrade isn't imported and waits on Activity > Queue, never removed on its own. Turn on to have each new one removed, with its data, once its client's seed goal is met. You can still import it anyway or remove it yourself.",
                Kind::Toggle,
            )],
        },
    ],
    also: &[],
};

/// Denkeeper's own settings on the download client options (D187,
/// D188): not in Sonarr's resource, so read and saved beside it.
const STALLED_MINUTES: &str = "stalledDownloadMinutes";
const REMOVE_DELETED: &str = "removeDeletedDownloads";
/// Denkeeper's own too: a download that starts waiting for removal goes
/// once its client's seed goal is met.
const REMOVE_AWAITING_ON_SEED_GOAL: &str = "removeAwaitingOnSeedGoal";

/// Denkeeper's own media management options, Hardlinks Only (D191) and
/// Use Reflinks (D216), stored beside upstream's in their JSON.
const HARDLINKS_ONLY: &str = "hardlinksOnly";
const USE_REFLINKS: &str = "useReflinks";

/// Where Use Reflinks' button sends ([`convert_hardlinks`]).
const CONVERT_HARDLINKS: &str = "/settings/mediamanagement/reflinks";

/// The label of the All tab's setting `property`, when a library's own
/// options page was refused for it (D269): each page saves its whole
/// resource, so a shared setting that is no longer valid (a recycle bin
/// taken away) stops it too, and the page has no field to show it by.
fn shared_setting(section: &Section, property: &str) -> Option<&'static str> {
    if section.page == MEDIA_MANAGEMENT_OPTIONS.page {
        return None;
    }
    MEDIA_MANAGEMENT_OPTIONS
        .groups
        .iter()
        .flat_map(|group| group.settings)
        .find(|setting| setting.name.eq_ignore_ascii_case(property))
        .map(|setting| setting.label)
}

/// Whether `part` shows `name`.
fn shows(part: &Part, name: &str) -> bool {
    part.groups
        .iter()
        .flat_map(|group| group.settings)
        .any(|setting| setting.name == name)
}

/// Whether `part` holds [`HARDLINKS_ONLY`] and [`USE_REFLINKS`]: the All
/// tab, where Sonarr's resource's other half is the series' own (D269).
fn holds_hardlinks_only(part: &Part) -> bool {
    shows(part, HARDLINKS_ONLY)
}

/// Whether `part` holds the season pack options (D257): the series'.
fn holds_season_packs(part: &Part) -> bool {
    shows(part, season_packs::fill_settings::FILL)
}

/// The season pack options (D257) stored in `stored`, with their
/// defaults, into the page's `values`.
fn season_pack_values(stored: &Value, values: &mut Value) {
    use season_packs::fill_settings::{
        DEFAULT_FILL_HOURS, DEFAULT_SEED_MARGIN_DAYS, FILL, FILL_HOURS, SEED_MARGIN_DAYS,
    };
    let fill = stored
        .get(FILL)
        .and_then(Value::as_str)
        .filter(|fill| SEASON_PACK_FILL.iter().any(|(value, _)| value == fill))
        .unwrap_or("off");
    values[FILL] = json!(fill);
    values[FILL_HOURS] = stored
        .get(FILL_HOURS)
        .cloned()
        .unwrap_or(json!(DEFAULT_FILL_HOURS));
    values[SEED_MARGIN_DAYS] = stored
        .get(SEED_MARGIN_DAYS)
        .cloned()
        .unwrap_or(json!(DEFAULT_SEED_MARGIN_DAYS));
}

/// The season pack options (D257) taken out of the posted resource, each
/// checked: the wait 1 to 8760 hours (a year), the margin 0 to 365 days.
fn season_pack_posted(
    sent: &mut Value,
) -> Result<serde_json::Map<String, Value>, Vec<(String, String)>> {
    use season_packs::fill_settings::{FILL, FILL_HOURS, SEED_MARGIN_DAYS};
    let mut taken = serde_json::Map::new();
    let mut errors = Vec::new();
    let Some(object) = sent.as_object_mut() else {
        return Ok(taken);
    };
    if let Some(fill) = object.remove(FILL) {
        if fill
            .as_str()
            .is_some_and(|fill| SEASON_PACK_FILL.iter().any(|(value, _)| *value == fill))
        {
            taken.insert(FILL.to_owned(), fill);
        } else {
            errors.push((FILL.to_owned(), "Pick one of the choices".to_owned()));
        }
    }
    for (name, range, error) in [
        (
            FILL_HOURS,
            1..=8760,
            "Must be a whole number of hours from 1 to 8760 (a year)",
        ),
        (
            SEED_MARGIN_DAYS,
            0..=365,
            "Must be a whole number of days from 0 to 365",
        ),
    ] {
        if let Some(value) = object.remove(name) {
            if value.as_i64().is_some_and(|number| range.contains(&number)) {
                taken.insert(name.to_owned(), value);
            } else {
                errors.push((name.to_owned(), error.to_owned()));
            }
        }
    }
    if errors.is_empty() {
        Ok(taken)
    } else {
        Err(errors)
    }
}

/// Whether `part` holds [`STALLED_MINUTES`], [`REMOVE_DELETED`] and
/// [`REMOVE_AWAITING_ON_SEED_GOAL`].
fn holds_stalled(part: &Part) -> bool {
    part.api == DOWNLOAD_CLIENT_OPTIONS.api
}

const PROPERS: &[(&str, &str)] = &[
    ("preferAndUpgrade", "Prefer and Upgrade"),
    ("doNotUpgrade", "Do not Upgrade Automatically"),
    ("doNotPrefer", "Do not Prefer"),
];
const EPISODE_TITLE_REQUIRED: &[(&str, &str)] = &[
    ("always", "Always"),
    ("bulkSeasonReleases", "Only for Bulk Season Releases"),
    ("never", "Never"),
];
const RESCAN_AFTER_REFRESH: &[(&str, &str)] = &[
    ("always", "Always"),
    ("afterManual", "After Manual Refresh"),
    ("never", "Never"),
];
const FILE_DATE: &[(&str, &str)] = &[
    ("none", "None"),
    ("localAirDate", "Local Air Date"),
    ("utcAirDate", "UTC Air Date"),
];
/// Denkeeper's season pack options (D257).
const SEASON_PACK_FILL: &[(&str, &str)] = &[
    ("off", "Off"),
    ("time", "After the wait below"),
    ("seed", "Once the season's downloads have seeded"),
    ("noLimit", "As soon as the pack is found"),
];

const SEASON_PACK_UPGRADE: &[(&str, &str)] = &[
    ("all", "All episodes"),
    ("threshold", "Threshold percentage"),
    ("any", "Any episode"),
];

/// Media Management's All tab (D269): the options every library acts
/// on, in Sonarr's resource, which Radarr's and Lidarr's share them
/// from.
const MEDIA_MANAGEMENT_OPTIONS: Section = Section {
    title: "Media Management",
    page: "/settings/mediamanagement",
    parent: "/settings/mediamanagement",
    api: "/api/v5/settings/mediamanagement",
    groups: &[
        Group {
            title: "Folders",
            settings: &[setting(
                "deleteEmptyFolders",
                "Delete Empty Folders",
                "Delete empty series, season, movie and album folders during disk scan and when files are deleted",
                Kind::Toggle,
            )],
        },
        Group {
            title: "Importing",
            settings: &[
                setting(
                    "skipFreeSpaceCheckWhenImporting",
                    "Skip Free Space Check",
                    "Use when the root folder's free space can't be detected",
                    Kind::Toggle,
                ),
                setting(
                    "minimumFreeSpaceWhenImporting",
                    "Minimum Free Space",
                    "Prevent import if it would leave less than this amount of disk space available",
                    Kind::Number("MB"),
                ),
                setting(
                    "copyUsingHardlinks",
                    "Use Hardlinks instead of Copy",
                    "Hardlinks let torrents keep seeding without taking extra space",
                    Kind::Toggle,
                ),
                setting(
                    HARDLINKS_ONLY,
                    "Hardlinks Only",
                    "Never copy a torrent's files: when neither a hardlink nor, with Use Reflinks on, a reflink can be made (the library is on another filesystem), the import fails and says why, instead of filling the disk with a copy. Needs Use Hardlinks instead of Copy.",
                    Kind::Toggle,
                ),
                setting(
                    USE_REFLINKS,
                    "Use Reflinks",
                    "Where the filesystem can (Btrfs, XFS made with reflink=1, bcachefs, ZFS 2.2 or later), a file that would be hardlinked or copied into the library is reflinked instead: it takes no extra space, and retagging or changing the library's copy never touches the download's. Tools that look for hardlinks to decide what a torrent client may delete (qbit_manage's noHL tag, cross-seed setups) see reflinked files as unlinked; leave this off if you use them.",
                    Kind::Toggle,
                ),
                setting(
                    "useScriptImport",
                    "Import Using Script",
                    "Copy files for importing using a script (ex. for transcoding)",
                    Kind::Toggle,
                ),
                setting(
                    "scriptImportPath",
                    "Import Script Path",
                    "The path to the script to use for importing. It runs for shows, movies and music with Sonarr's, Radarr's or Lidarr's variables; for shows and movies its output says what it did ([MoveStatus]), for music its exit code (0 placed, 2 placed and to be renamed, 3 left to Denkeeper)",
                    Kind::Text,
                ),
                setting(
                    "importExtraFiles",
                    "Import Extra Files",
                    "Import matching extra files (subtitles, nfo, etc) after importing an episode, movie or track file",
                    Kind::Toggle,
                ),
                setting(
                    "extraFileExtensions",
                    "Import Extra Files Extensions",
                    "Comma separated list of extra files to import (.nfo will be imported as .nfo-orig)",
                    Kind::Text,
                ),
            ],
        },
        Group {
            title: "File Management",
            settings: &[
                setting(
                    "downloadPropersAndRepacks",
                    "Propers and Repacks",
                    "Whether to automatically upgrade to Propers/Repacks",
                    Kind::Select(PROPERS),
                ),
                setting(
                    "enableMediaInfo",
                    "Analyse video files",
                    "Extract video information such as resolution, runtime and codec information from files",
                    Kind::Toggle,
                ),
                setting(
                    "rescanAfterRefresh",
                    "Rescan Folder after Refresh",
                    "Rescan the series', movie's or artist's folder after refreshing it",
                    Kind::Select(RESCAN_AFTER_REFRESH),
                ),
                setting(
                    "recycleBin",
                    "Recycling Bin",
                    "Deleted files go here instead of being permanently deleted",
                    Kind::Text,
                ),
                setting(
                    "recycleBinCleanupDays",
                    "Recycling Bin Cleanup",
                    "Set to 0 to disable automatic cleanup",
                    Kind::Number("days"),
                ),
                setting(
                    "userRejectedExtensions",
                    "Rejected File Extensions",
                    "Comma separated list of file extensions that should be rejected",
                    Kind::Text,
                ),
                setting(
                    "skipFreeSpaceCheckWhenGrabbing",
                    "Skip Free Space Check When Grabbing",
                    "Grab releases without checking that the root folder has room for them",
                    Kind::Toggle,
                ),
            ],
        },
        Group {
            title: "Permissions",
            settings: &[
                setting(
                    "setPermissionsLinux",
                    "Set Permissions",
                    "Should chmod be run when files are imported/renamed?",
                    Kind::Toggle,
                ),
                setting(
                    "chmodFolder",
                    "chmod Folder",
                    "Octal, applied during import/rename to media folders and files (without execute bits)",
                    Kind::Text,
                ),
                setting(
                    "chownGroup",
                    "chown Group",
                    "Group name or gid. Use gid for remote file systems.",
                    Kind::Text,
                ),
            ],
        },
    ],
    also: &[],
};

/// The series' own options (D269), in the same resource.
const SERIES_MEDIA_OPTIONS: Section = Section {
    title: "Series Options",
    page: "/settings/mediamanagement/series/options",
    parent: "/settings/mediamanagement/series",
    api: "/api/v5/settings/mediamanagement",
    groups: &[
        Group {
            title: "Folders",
            settings: &[setting(
                "createEmptySeriesFolders",
                "Create Empty Series Folders",
                "Create missing series folders during disk scan",
                Kind::Toggle,
            )],
        },
        Group {
            title: "Importing",
            settings: &[setting(
                "episodeTitleRequired",
                "Episode Title Required",
                "Prevent importing for up to 48 hours if the episode title is in the naming format and the episode title is TBA",
                Kind::Select(EPISODE_TITLE_REQUIRED),
            )],
        },
        Group {
            title: "File Management",
            settings: &[
                setting(
                    "autoUnmonitorPreviouslyDownloadedEpisodes",
                    "Unmonitor Deleted Episodes",
                    "Episodes deleted from disk are automatically unmonitored",
                    Kind::Toggle,
                ),
                setting(
                    "fileDate",
                    "Change File Date",
                    "Change file date on import/rescan",
                    Kind::Select(FILE_DATE),
                ),
                setting(
                    "seasonPackUpgrade",
                    "Season Pack Upgrade",
                    "When a season pack may replace the files already there",
                    Kind::Select(SEASON_PACK_UPGRADE),
                ),
                setting(
                    "seasonPackUpgradeThreshold",
                    "Season Pack Upgrade Threshold",
                    "With \"Threshold percentage\": the share of the season's episodes the pack must upgrade",
                    Kind::Decimal("%"),
                ),
            ],
        },
        Group {
            title: "Season Packs",
            settings: &[
                setting(
                    season_packs::fill_settings::FILL,
                    "Replace a Season Missing Episodes",
                    "When a season has every episode but some the tracker now only has in its season pack (the singles merged into it), grab the pack and move the season onto it: the pack replaces the season's files, and the single downloads are removed from their client once each has seeded its indexer's seed time and the margin below. Off still leaves Replace with Season Pack on the season's menu.",
                    Kind::Select(SEASON_PACK_FILL),
                ),
                setting(
                    season_packs::fill_settings::FILL_HOURS,
                    "Wait Before Replacing",
                    "With After the wait below: how long after the missing episode aired the pack is grabbed, giving the single time to turn up",
                    Kind::Number("hours"),
                ),
                setting(
                    season_packs::fill_settings::SEED_MARGIN_DAYS,
                    "Extra Seed Time",
                    "Seed time beyond the indexer's seed time before a replaced single is removed, or counts as seeded. Trackers' counts can lag the client's; a download whose indexer sets no seed time, or whose client doesn't report seed time, is never removed on its own.",
                    Kind::Number("days"),
                ),
            ],
        },
    ],
    also: &[],
};

const ALLOW_FINGERPRINTING: &[(&str, &str)] = &[
    ("allFiles", "Always"),
    ("newFiles", "For new imports only"),
    ("never", "Never"),
];
const MUSIC_FILE_DATE: &[(&str, &str)] =
    &[("none", "None"), ("albumReleaseDate", "Album Release Date")];

/// The movies' own options (D171, D269), through Radarr's resource.
/// Only those Denkeeper acts on: Radarr's `fileDate`,
/// `autoRenameFolders` and `pathsDefaultStatic` are stored only, so they
/// stay off the page (and keep what the API saved).
const MOVIE_MEDIA_OPTIONS: Section = Section {
    title: "Movie Options",
    page: "/settings/movies/options",
    parent: "/settings/movies",
    api: "/api/v3/config/mediamanagement",
    groups: &[Group {
        title: "Movies",
        settings: &[
            setting(
                "createEmptyMovieFolders",
                "Create Empty Movie Folders",
                "Create missing movie folders during disk scan",
                Kind::Toggle,
            ),
            setting(
                "autoUnmonitorPreviouslyDownloadedMovies",
                "Unmonitor Deleted Movies",
                "Movies deleted from disk are automatically unmonitored",
                Kind::Toggle,
            ),
        ],
    }],
    also: &[],
};

/// The music's own options (D177, D269), through Lidarr's resource.
/// Lidarr's `watchLibraryForChanges` is stored only, so it stays off the
/// page.
const MUSIC_MEDIA_OPTIONS: Section = Section {
    title: "Music Options",
    page: "/settings/music/options",
    parent: "/settings/music",
    api: "/api/v1/config/mediamanagement",
    groups: &[Group {
        title: "Music",
        settings: &[
            setting(
                "createEmptyArtistFolders",
                "Create Empty Artist Folders",
                "Create missing artist folders during disk scan",
                Kind::Toggle,
            ),
            // In Lidarr's resource but not on its page.
            setting(
                "autoUnmonitorPreviouslyDownloadedTracks",
                "Unmonitor Deleted Tracks",
                "RSS sync passes over releases of an album whose track files are missing from disk, as Lidarr does with this option on",
                Kind::Toggle,
            ),
            setting(
                "allowFingerprinting",
                "Allow Fingerprinting",
                "Use fingerprinting to improve accuracy of track matching. Needs an AcoustID key; reads parts of each file, which slows imports and may cause high disk or network activity.",
                Kind::Select(ALLOW_FINGERPRINTING),
            ),
            setting(
                "fileDate",
                "Change File Date",
                "Change file date on import/rescan",
                Kind::Select(MUSIC_FILE_DATE),
            ),
        ],
    }],
    also: &[],
};

const FIRST_DAY: &[(i64, &str)] = &[(0, "Sunday"), (1, "Monday")];
const WEEK_COLUMN: &[(&str, &str)] = &[
    ("ddd M/D", "Tue 3/25"),
    ("ddd MM/DD", "Tue 03/25"),
    ("ddd D/M", "Tue 25/3"),
    ("ddd DD/MM", "Tue 25/03"),
];
const SHORT_DATE: &[(&str, &str)] = &[
    ("MMM D YYYY", "Mar 25 2014"),
    ("DD MMM YYYY", "25 Mar 2014"),
    ("MM/D/YYYY", "03/25/2014"),
    ("MM/DD/YYYY", "03/25/2014"),
    ("DD/MM/YYYY", "25/03/2014"),
    ("YYYY-MM-DD", "2014-03-25"),
];
const LONG_DATE: &[(&str, &str)] = &[
    ("dddd, MMMM D YYYY", "Tuesday, March 25 2014"),
    ("dddd, D MMMM YYYY", "Tuesday, 25 March 2014"),
];
const TIME_FORMAT: &[(&str, &str)] = &[("h(:mm)a", "5pm/5:30pm"), ("HH:mm", "17:00/17:30")];
const THEMES: &[(&str, &str)] = &[("auto", "Auto"), ("light", "Light"), ("dark", "Dark")];
const HEADER_COLORS: &[(&str, &str)] = &[("fullColor", "Full Color"), ("gradient", "Gradient")];

const UI_SETTINGS: Section = Section {
    title: "UI",
    page: "/settings/ui",
    parent: "/settings/ui",
    api: "/api/v5/settings/ui",
    groups: &[
        Group {
            title: "Calendar",
            settings: &[
                setting(
                    "firstDayOfWeek",
                    "First Day of Week",
                    "",
                    Kind::NumberSelect(FIRST_DAY),
                ),
                setting(
                    "calendarWeekColumnHeader",
                    "Week Column Header",
                    "Shown above each column when week is the active view",
                    Kind::Select(WEEK_COLUMN),
                ),
            ],
        },
        Group {
            title: "Dates",
            settings: &[
                setting(
                    "shortDateFormat",
                    "Short Date Format",
                    "",
                    Kind::Select(SHORT_DATE),
                ),
                setting(
                    "longDateFormat",
                    "Long Date Format",
                    "",
                    Kind::Select(LONG_DATE),
                ),
                setting("timeFormat", "Time Format", "", Kind::Select(TIME_FORMAT)),
                setting(
                    "timeZone",
                    "Time Zone",
                    "An IANA name (America/Los_Angeles); empty for the server's",
                    Kind::Text,
                ),
                setting(
                    "showRelativeDates",
                    "Show Relative Dates",
                    "Show relative (Today/Yesterday/etc) or absolute dates",
                    Kind::Toggle,
                ),
            ],
        },
        Group {
            title: "Style",
            settings: &[
                setting(
                    "theme",
                    "Theme",
                    "Change Application UI Theme, 'Auto' Theme will use your OS Theme to set Light or Dark mode",
                    Kind::Select(THEMES),
                ),
                setting(
                    "enableColorImpairedMode",
                    "Enable Color-Impaired Mode",
                    "Altered style to allow color-impaired users to better distinguish color coded information",
                    Kind::Toggle,
                ),
                setting(
                    "headerColor",
                    "Header Color",
                    "Color of the bar at the top of the page",
                    Kind::Select(HEADER_COLORS),
                ),
            ],
        },
    ],
    also: &[],
};

/// A setting as the template shows it.
struct Shown {
    /// Its name in the form: the API's, after its part's prefix.
    name: String,
    label: &'static str,
    help: &'static str,
    /// `toggle`, `number`, `text` or `select`.
    control: &'static str,
    unit: &'static str,
    /// Step for numbers: `1`, or `any` with decimals.
    step: &'static str,
    value: String,
    checked: bool,
    /// Value, label, whether chosen.
    options: Vec<(String, &'static str, bool)>,
    error: Option<String>,
}

struct ShownGroup {
    title: &'static str,
    settings: Vec<Shown>,
}

#[derive(Template)]
#[template(path = "settings_options.html")]
struct OptionsPage {
    frame: PageFrame,
    action: String,
    back: Option<String>,
    notice: Option<&'static str>,
    error: Option<String>,
    groups: Vec<ShownGroup>,
    /// Where the button replacing hardlinked library files with reflinks
    /// sends, shown while Use Reflinks is on (D216).
    convert_hardlinks: Option<String>,
}

fn text_of(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// The page's groups, each part's over its resource in `values` (in
/// [`Section::parts`]' order); `errors` are by form name.
fn shown(section: &Section, values: &[Value], errors: &[(String, String)]) -> Vec<ShownGroup> {
    let mut groups = Vec::new();
    for (part, saved) in section.parts().zip(values) {
        for group in part.groups {
            groups.push(shown_group(&part, group, saved, errors));
        }
    }
    groups
}

fn shown_group(
    part: &Part,
    group: &Group,
    saved: &Value,
    errors: &[(String, String)],
) -> ShownGroup {
    ShownGroup {
        title: group.title,
        settings: group
            .settings
            .iter()
            .map(|setting| shown_setting(part, setting, saved, errors))
            .collect(),
    }
}

fn shown_setting(
    part: &Part,
    setting: &Setting,
    saved: &Value,
    errors: &[(String, String)],
) -> Shown {
    let name = format!("{}{}", part.prefix, setting.name);
    let value = &saved[setting.name];
    let (control, unit, step, options) = match setting.kind {
        Kind::Toggle => ("toggle", "", "1", Vec::new()),
        Kind::Number(unit) => ("number", unit, "1", Vec::new()),
        Kind::Decimal(unit) => ("number", unit, "any", Vec::new()),
        Kind::Text => ("text", "", "1", Vec::new()),
        Kind::Select(choices) => (
            "select",
            "",
            "1",
            choices
                .iter()
                .map(|(key, label)| ((*key).to_owned(), *label, value.as_str() == Some(key)))
                .collect(),
        ),
        Kind::NumberSelect(choices) => (
            "select",
            "",
            "1",
            choices
                .iter()
                .map(|(key, label)| (key.to_string(), *label, value.as_i64() == Some(*key)))
                .collect(),
        ),
    };
    let error = errors
        .iter()
        .find(|(property, _)| property.eq_ignore_ascii_case(&name))
        .map(|(_, message)| message.clone());
    Shown {
        name,
        label: setting.label,
        help: setting.help,
        control,
        unit,
        step,
        value: text_of(value),
        checked: value.as_bool() == Some(true),
        options,
        error,
    }
}

#[derive(Debug, Deserialize)]
pub struct OptionsQuery {
    notice: Option<String>,
}

/// The page over `values`, one per part (in [`Section::parts`]' order).
async fn render(
    ui: &UiState,
    viewer: &Viewer,
    section: &Section,
    values: &[Value],
    notice: Option<&'static str>,
    errors: &[(String, String)],
    unplaced: Option<String>,
) -> Response {
    let frame = PageFrame::new(ui, viewer, section.title, section.parent);
    // Media Management's options are on its tabs (D269).
    let tab = match section.parent {
        "/settings/mediamanagement" => Some(Tab::All),
        "/settings/mediamanagement/series" => Some(Tab::Series),
        "/settings/movies" => Some(Tab::Movies),
        "/settings/music" => Some(Tab::Music),
        _ => None,
    };
    let frame = match tab {
        Some(tab) => frame.with_tabs(SettingsTabs::MediaManagement, tab),
        None => frame,
    };
    let page = OptionsPage {
        frame,
        action: format!("{}{}", ui.url_base, section.page),
        back: (section.page != section.parent)
            .then(|| format!("{}{}", ui.url_base, section.parent)),
        notice,
        error: unplaced,
        groups: shown(section, values, errors),
        convert_hardlinks: (section.page == MEDIA_MANAGEMENT_OPTIONS.page
            && values
                .first()
                .is_some_and(|saved| saved[USE_REFLINKS].as_bool() == Some(true)))
        .then(|| format!("{}{CONVERT_HARDLINKS}", ui.url_base)),
    };
    let status = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::BAD_REQUEST
    };
    page_frame::render(&page, status)
}

async fn show(ui: &UiState, viewer: &Viewer, section: &Section, query: &OptionsQuery) -> Response {
    let mut values = Vec::new();
    for part in section.parts() {
        let mut saved: Value = match ui.api().get(part.api).await {
            Ok(saved) => saved,
            Err(error) => return page_frame::server_error(&error),
        };
        if holds_stalled(&part) {
            match denkeeper_db::downloads::stalled_download_minutes(&ui.pool).await {
                Ok(minutes) => saved[STALLED_MINUTES] = json!(minutes),
                Err(error) => return page_frame::server_error(&error),
            }
            match denkeeper_db::downloads::remove_deleted_downloads(&ui.pool).await {
                Ok(remove) => saved[REMOVE_DELETED] = json!(remove),
                Err(error) => return page_frame::server_error(&error),
            }
            match denkeeper_db::downloads::remove_awaiting_on_seed_goal(&ui.pool).await {
                Ok(remove) => saved[REMOVE_AWAITING_ON_SEED_GOAL] = json!(remove),
                Err(error) => return page_frame::server_error(&error),
            }
        }
        if holds_hardlinks_only(&part) {
            match crate::media_settings::hardlinks_only(&ui.pool).await {
                Ok(only) => saved[HARDLINKS_ONLY] = json!(only),
                Err(error) => return page_frame::server_error(&error),
            }
            match crate::media_settings::use_reflinks(&ui.pool).await {
                Ok(on) => saved[USE_REFLINKS] = json!(on),
                Err(error) => return page_frame::server_error(&error),
            }
        }
        if holds_season_packs(&part) {
            match denkeeper_db::client_settings::media_management_settings(&ui.pool).await {
                Ok(stored) => season_pack_values(&stored, &mut saved),
                Err(error) => return page_frame::server_error(&error),
            }
        }
        values.push(saved);
    }
    let notice = (query.notice.as_deref() == Some("saved")).then_some("Settings saved.");
    render(ui, viewer, section, &values, notice, &[], None).await
}

/// The saved resource with the posted values over it: an unticked box
/// isn't posted, so a toggle missing from the form is off.
fn merged(part: &Part, mut saved: Value, posted: &[(String, String)]) -> Value {
    for setting in part.groups.iter().flat_map(|group| group.settings) {
        let name = format!("{}{}", part.prefix, setting.name);
        let posted_text = field(posted, &name).map(str::trim);
        saved[setting.name] = match setting.kind {
            Kind::Toggle => json!(posted_text.is_some()),
            Kind::Number(_) | Kind::NumberSelect(_) => match posted_text {
                Some(text) => text
                    .parse::<i64>()
                    .map_or_else(|_| json!(text), |number| json!(number)),
                None => continue,
            },
            Kind::Decimal(_) => match posted_text {
                Some(text) => text
                    .parse::<f64>()
                    .map_or_else(|_| json!(text), |number| json!(number)),
                None => continue,
            },
            Kind::Text | Kind::Select(_) => match posted_text {
                Some(text) => json!(text),
                None => continue,
            },
        };
    }
    saved
}

/// Saves each part in turn; a refused one stops there, the ones before
/// it staying saved.
async fn save(
    ui: &UiState,
    viewer: &Viewer,
    client: &ClientInfo,
    section: &Section,
    body: &Bytes,
) -> Response {
    let posted = posted(body);
    for part in section.parts() {
        if let Some(refusal) = save_part(ui, viewer, client, section, &part, &posted).await {
            return refusal;
        }
    }
    Redirect::to(&format!("{}{}?notice=saved", ui.url_base, section.page)).into_response()
}

/// The page again after a refused save: every part as stored now, with
/// what was posted over it. `errors` are by form name.
async fn refused(
    ui: &UiState,
    viewer: &Viewer,
    section: &Section,
    posted: &[(String, String)],
    errors: &[(String, String)],
    unplaced: Option<String>,
) -> Response {
    let mut values = Vec::new();
    for part in section.parts() {
        match ui.api().get::<Value>(part.api).await {
            Ok(saved) => values.push(merged(&part, saved, posted)),
            Err(error) => return page_frame::server_error(&error),
        }
    }
    render(ui, viewer, section, &values, None, errors, unplaced).await
}

/// Saves `part` through its API, its resource read just before: the
/// resources share settings, so one sent from an older read would undo
/// the part saved before it. `None` once saved, else the answer.
async fn save_part(
    ui: &UiState,
    viewer: &Viewer,
    client: &ClientInfo,
    section: &Section,
    part: &Part,
    posted: &[(String, String)],
) -> Option<Response> {
    let saved: Value = match ui.api().get(part.api).await {
        Ok(saved) => saved,
        Err(error) => return Some(page_frame::server_error(&error)),
    };
    let id = saved["id"].as_i64().unwrap_or(1);
    // Denkeeper's own settings go beside the API's resource.
    let mut sent = merged(part, saved, posted);
    let own_media: serde_json::Map<String, Value> = if holds_hardlinks_only(part) {
        [HARDLINKS_ONLY, USE_REFLINKS]
            .into_iter()
            .filter_map(|name| {
                sent.as_object_mut()
                    .and_then(|object| object.remove(name))
                    .filter(Value::is_boolean)
                    .map(|value| (name.to_owned(), value))
            })
            .collect()
    } else {
        serde_json::Map::new()
    };
    let mut own_media = own_media;
    if holds_season_packs(part) {
        match season_pack_posted(&mut sent) {
            Ok(values) => own_media.extend(values),
            Err(errors) => return Some(refused(ui, viewer, section, posted, &errors, None).await),
        }
    }
    let remove_deleted = if holds_stalled(part) {
        sent.as_object_mut()
            .and_then(|object| object.remove(REMOVE_DELETED))
            .and_then(|value| value.as_bool())
    } else {
        None
    };
    let remove_awaiting = if holds_stalled(part) {
        sent.as_object_mut()
            .and_then(|object| object.remove(REMOVE_AWAITING_ON_SEED_GOAL))
            .and_then(|value| value.as_bool())
    } else {
        None
    };
    let stalled = if holds_stalled(part) {
        let value = sent
            .as_object_mut()
            .and_then(|object| object.remove(STALLED_MINUTES));
        match value
            .as_ref()
            .and_then(Value::as_i64)
            .and_then(|minutes| i32::try_from(minutes).ok())
            .filter(|minutes| (0..=10_080).contains(minutes))
        {
            Some(minutes) => Some(minutes),
            None if value.is_none() => None,
            None => {
                let errors = [(
                    STALLED_MINUTES.to_owned(),
                    "Must be a whole number of minutes from 0 to 10080 (a week)".to_owned(),
                )];
                return Some(refused(ui, viewer, section, posted, &errors, None).await);
            }
        }
    } else {
        None
    };
    match ui
        .api()
        .send(
            Method::PUT,
            &format!("{}/{id}", part.api),
            Some(&sent),
            Some(client),
        )
        .await
    {
        Ok(_) => {
            if let Some(minutes) = stalled
                && let Err(error) =
                    denkeeper_db::downloads::save_stalled_download_minutes(&ui.pool, minutes).await
            {
                return Some(page_frame::server_error(&error));
            }
            if let Some(remove) = remove_deleted
                && let Err(error) =
                    denkeeper_db::downloads::save_remove_deleted_downloads(&ui.pool, remove).await
            {
                return Some(page_frame::server_error(&error));
            }
            if let Some(remove) = remove_awaiting
                && let Err(error) =
                    denkeeper_db::downloads::save_remove_awaiting_on_seed_goal(&ui.pool, remove)
                        .await
            {
                return Some(page_frame::server_error(&error));
            }
            if !own_media.is_empty()
                && let Err(error) = denkeeper_db::client_settings::save_media_management_settings(
                    &ui.pool,
                    &Value::Object(own_media),
                )
                .await
            {
                return Some(page_frame::server_error(&error));
            }
            None
        }
        Err(ApiCallError::Validation(failures)) => {
            let known = |property: &str| {
                part.groups
                    .iter()
                    .flat_map(|group| group.settings)
                    .any(|setting| setting.name.eq_ignore_ascii_case(property))
            };
            let unplaced = {
                let messages: Vec<String> = failures
                    .iter()
                    .filter(|failure| !known(&failure.property))
                    .map(|failure| match shared_setting(section, &failure.property) {
                        Some(label) => format!(
                            "{} ({label}, on Media Management's All tab)",
                            failure.message
                        ),
                        None => failure.message.clone(),
                    })
                    .collect();
                (!messages.is_empty()).then(|| messages.join(" "))
            };
            // By form name, as the page shows them.
            let errors: Vec<(String, String)> = failures
                .into_iter()
                .map(|failure| {
                    (
                        format!("{}{}", part.prefix, failure.property),
                        failure.message,
                    )
                })
                .collect();
            let page = refused(ui, viewer, section, posted, &errors, unplaced).await;
            Some(page)
        }
        Err(error @ ApiCallError::Refused { .. }) => {
            let summary = Some(error.summary());
            Some(refused(ui, viewer, section, posted, &[], summary).await)
        }
        Err(error) => Some(page_frame::server_error(&error)),
    }
}

/// `POST /settings/mediamanagement/reflinks`: queues
/// `ConvertHardlinksToReflinks` (D216) and shows it on System > Tasks.
pub async fn convert_hardlinks(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
) -> Response {
    let name = denkeeper_db::commands::command_names::CONVERT_HARDLINKS_TO_REFLINKS;
    let body = json!({ "name": name });
    match ui
        .api()
        .send(Method::POST, "/api/v5/command", Some(&body), Some(&client))
        .await
    {
        Ok(_) => {
            Redirect::to(&format!("{}/system/tasks?queued={name}", ui.url_base)).into_response()
        }
        Err(error) => (StatusCode::BAD_REQUEST, error.summary()).into_response(),
    }
}

macro_rules! options_routes {
    ($show:ident, $save:ident, $section:expr, $doc:literal) => {
        #[doc = concat!("`GET ", $doc, "`.")]
        pub async fn $show(
            State(ui): State<UiState>,
            Extension(viewer): Extension<Viewer>,
            Query(query): Query<OptionsQuery>,
        ) -> Response {
            show(&ui, &viewer, &$section, &query).await
        }

        #[doc = concat!("`POST ", $doc, "`: saved through the API, its errors shown.")]
        pub async fn $save(
            State(ui): State<UiState>,
            Extension(viewer): Extension<Viewer>,
            Extension(client): Extension<ClientInfo>,
            body: Bytes,
        ) -> Response {
            save(&ui, &viewer, &client, &$section, &body).await
        }
    };
}

options_routes!(
    indexer_options,
    save_indexer_options,
    INDEXER_OPTIONS,
    "/settings/indexers/options"
);
options_routes!(
    download_client_options,
    save_download_client_options,
    DOWNLOAD_CLIENT_OPTIONS,
    "/settings/downloadclients/options"
);
options_routes!(
    media_management_options,
    save_media_management_options,
    MEDIA_MANAGEMENT_OPTIONS,
    "/settings/mediamanagement"
);
options_routes!(
    series_media_options,
    save_series_media_options,
    SERIES_MEDIA_OPTIONS,
    "/settings/mediamanagement/series/options"
);
options_routes!(
    movie_media_options,
    save_movie_media_options,
    MOVIE_MEDIA_OPTIONS,
    "/settings/movies/options"
);
options_routes!(
    music_media_options,
    save_music_media_options,
    MUSIC_MEDIA_OPTIONS,
    "/settings/music/options"
);
options_routes!(ui_settings, save_ui_settings, UI_SETTINGS, "/settings/ui");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posted_values_go_over_the_saved_ones() {
        let saved = json!({"id": 1, "enableCompletedDownloadHandling": true,
            "autoRedownloadFailed": true, "downloadClientWorkingFolders": "_UNPACK_|_FAILED_",
            "autoRedownloadFailedFromInteractiveSearch": true});
        let posted = vec![
            ("autoRedownloadFailed".to_owned(), "on".to_owned()),
            (
                "downloadClientWorkingFolders".to_owned(),
                " _UNPACK_ ".to_owned(),
            ),
        ];
        let changed = merged(&DOWNLOAD_CLIENT_OPTIONS.own(), saved, &posted);
        assert_eq!(
            changed["enableCompletedDownloadHandling"], false,
            "unticked"
        );
        assert_eq!(changed["autoRedownloadFailed"], true);
        assert_eq!(changed["downloadClientWorkingFolders"], "_UNPACK_");
        assert_eq!(changed["id"], 1);

        let numbers = merged(
            &INDEXER_OPTIONS.own(),
            json!({"retention": 0}),
            &[
                ("retention".to_owned(), "30".to_owned()),
                ("maximumSize".to_owned(), "x".to_owned()),
            ],
        );
        assert_eq!(numbers["retention"], 30);
        assert_eq!(numbers["maximumSize"], "x", "left for the API to refuse");
    }

    #[test]
    fn choices_show_the_saved_one() {
        let groups = shown(
            &UI_SETTINGS,
            &[json!({"firstDayOfWeek": 1, "theme": "dark"})],
            &[],
        );
        let day = &groups[0].settings[0];
        assert_eq!(day.options[1], ("1".to_owned(), "Monday", true));
        let theme = &groups[2].settings[0];
        assert!(
            theme
                .options
                .iter()
                .any(|(key, _, chosen)| key == "dark" && *chosen),
            "the saved theme is the chosen option: {:?}",
            theme.options
        );
    }

    #[test]
    fn other_resources_settings_have_their_own_form_names() {
        // No page combines resources since D269; a form that does keeps
        // each one's names apart.
        const MOVIES: Part = Part {
            api: MOVIE_MEDIA_OPTIONS.api,
            prefix: "movies.",
            groups: MOVIE_MEDIA_OPTIONS.groups,
        };
        const COMBINED: Section = Section {
            also: &[Part {
                api: MUSIC_MEDIA_OPTIONS.api,
                prefix: "music.",
                groups: MUSIC_MEDIA_OPTIONS.groups,
            }],
            ..SERIES_MEDIA_OPTIONS
        };
        let movies = MOVIES;
        let form = Bytes::from_static(b"fileDate=utcAirDate&movies.createEmptyMovieFolders=on");
        let changed = merged(
            &movies,
            json!({"fileDate": "cinemas", "createEmptyMovieFolders": false}),
            &posted(&form),
        );
        assert_eq!(
            changed,
            json!({"fileDate": "cinemas", "createEmptyMovieFolders": true,
                   "autoUnmonitorPreviouslyDownloadedMovies": false}),
            "only the movies' names are read; the shows' fileDate isn't the movies'"
        );

        let shows = json!({"fileDate": "utcAirDate"});
        let music = json!({"fileDate": "albumReleaseDate"});
        let values = [shows, music];
        let errors = [("music.fileDate".to_owned(), "Invalid".to_owned())];
        let groups = shown(&COMBINED, &values, &errors);
        let music_date = groups
            .iter()
            .flat_map(|group| &group.settings)
            .find(|setting| setting.name == "music.fileDate")
            .expect("the music's file date is on the page");
        assert!(
            music_date
                .options
                .iter()
                .any(|(key, _, chosen)| key == "albumReleaseDate" && *chosen),
            "the music's own value is chosen: {:?}",
            music_date.options
        );
        assert_eq!(music_date.error.as_deref(), Some("Invalid"), "its error");
        let shows_date = groups
            .iter()
            .flat_map(|group| &group.settings)
            .find(|setting| setting.name == "fileDate")
            .expect("the shows' file date is on the page");
        assert_eq!(shows_date.error, None, "not the music's error");
    }
}
