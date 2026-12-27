//! Discord's embeds per event (upstream's `Discord.cs`: `OnGrab`,
//! `OnDownload`, `OnSeriesAdd`, `OnSeriesDelete`, `OnHealthIssue`,
//! `OnHealthRestored`), built from a [`Notice`].

use serde_json::{Map, Value, json};

use crate::discord::payload;
use crate::events::Event;
use crate::notice::{Notice, NoticeEpisode, NoticeSeries};

/// Upstream's `DiscordColors`.
pub(crate) mod colors {
    pub const DANGER: i64 = 15_749_200;
    pub const SUCCESS: i64 = 2_605_644;
    pub const WARNING: i64 = 16_753_920;
    pub const STANDARD: i64 = 16_761_392;
    pub const UPGRADE: i64 = 4_089_856;
}

pub(crate) const ICON: &str =
    "https://raw.githubusercontent.com/Sonarr/Sonarr/develop/Logo/256.png";

/// The selected field numbers of `name` (`grabFields`), in their order.
pub(crate) fn selected(settings: &Map<String, Value>, name: &str) -> Vec<i64> {
    settings
        .get(name)
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_i64).collect())
        .unwrap_or_default()
}

fn author(settings: &Map<String, Value>, instance_name: &str) -> Value {
    let name = settings
        .get("author")
        .and_then(Value::as_str)
        .filter(|author| !author.trim().is_empty())
        .unwrap_or(instance_name);
    json!({"name": name, "icon_url": ICON})
}

/// Upstream's `BytesToString`: `1.5 GB`, `700 MB`, `0 B`.
pub(crate) fn bytes(count: i64) -> String {
    const SUFFIXES: [&str; 7] = ["B", "KB", "MB", "GB", "TB", "PB", "EB"];
    if count == 0 {
        return "0 B".to_owned();
    }
    let size = count.unsigned_abs() as f64;
    let place = (size.ln() / 1024_f64.ln()).floor().clamp(0.0, 6.0) as usize;
    let number = (size / 1024_f64.powi(place as i32) * 10.0).round() / 10.0;
    let signed = if count < 0 { -number } else { number };
    format!("{signed} {}", SUFFIXES[place])
}

/// Upstream's `SeasonNumbersFormatter.Format`.
fn seasons(numbers: &[i32]) -> String {
    match numbers {
        [one] => format!("Season {one}"),
        [first, .., last] if (last - first + 1) as usize == numbers.len() => {
            format!("Seasons {first}-{last}")
        }
        _ => format!(
            "Seasons {}",
            numbers
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// Upstream's `GetTitle`.
fn title(series: &NoticeSeries, episodes: &[NoticeEpisode]) -> String {
    let escape = |text: String| text.replace('`', "\\`");
    let Some(first) = episodes.first() else {
        return escape(series.title.clone());
    };
    if series.series_type == "daily" {
        return escape(format!(
            "{} - {} - {}",
            series.title,
            first.air_date.clone().unwrap_or_default(),
            first.title.clone().unwrap_or_default()
        ));
    }
    let mut numbers: Vec<i32> = episodes.iter().map(|e| e.season_number).collect();
    numbers.sort_unstable();
    numbers.dedup();
    if numbers.len() > 1 {
        return escape(format!("{} - {}", series.title, seasons(&numbers)));
    }
    let episode_numbers: String = episodes
        .iter()
        .map(|e| format!("x{:02}", e.episode_number))
        .collect();
    let titles = episodes
        .iter()
        .map(|e| e.title.clone().unwrap_or_default())
        .collect::<Vec<_>>()
        .join(" + ");
    let title = escape(format!(
        "{} - {}{episode_numbers} - {titles}",
        series.title, first.season_number
    ));
    if title.chars().count() > 256 {
        let cut: String = title.chars().take(253).collect();
        format!("{}...", cut.trim_end_matches('\\'))
    } else {
        title
    }
}

/// Upstream's `GetLinksString`.
fn links(series: &NoticeSeries) -> String {
    let mut links = vec![
        format!(
            "[The TVDB](https://thetvdb.com/?tab=series&id={})",
            series.tvdb_id
        ),
        format!(
            "[Trakt](https://trakt.tv/search/tvdb/{}?id_type=show)",
            series.tvdb_id
        ),
    ];
    if let Some(imdb) = series.imdb_id.as_deref().filter(|id| !id.is_empty()) {
        links.push(format!("[IMDB](https://imdb.com/title/{imdb}/)"));
    }
    links.join(" / ")
}

fn overview(episodes: &[NoticeEpisode]) -> String {
    let overview = episodes
        .first()
        .and_then(|e| e.overview.clone())
        .unwrap_or_default();
    if overview.chars().count() <= 300 {
        overview
    } else {
        format!("{}...", overview.chars().take(300).collect::<String>())
    }
}

pub(crate) fn field(name: &str, value: String, inline: bool) -> Option<Value> {
    (!value.trim().is_empty()).then(|| {
        let mut field = json!({"name": name, "value": value});
        if inline {
            field["inline"] = Value::Bool(true);
        }
        field
    })
}

/// The poster and fanart, when the matching field numbers are selected.
fn images(embed: &mut Value, series: &NoticeSeries, chosen: &[i64], poster: i64, fanart: i64) {
    if chosen.contains(&poster) {
        embed["thumbnail"] = json!({"url": series.image("poster")});
    }
    if chosen.contains(&fanart) {
        embed["image"] = json!({"url": series.image("fanart")});
    }
}

fn base_embed(settings: &Map<String, Value>, instance_name: &str, notice: &Notice) -> Value {
    json!({
        "author": author(settings, instance_name),
        "timestamp": notice.occurred_at.to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
    })
}

/// The Discord message for `notice`, or `None` for an event this port
/// doesn't send yet.
pub(crate) fn message(
    settings: &Map<String, Value>,
    notice: &Notice,
    instance_name: &str,
) -> Option<Value> {
    if let Some(movie) = &notice.movie {
        return crate::discord_movie_messages::message(settings, notice, movie, instance_name);
    }
    if let Some(artist) = &notice.artist {
        return crate::discord_music_messages::message(settings, notice, artist, instance_name);
    }
    let embed = match notice.event {
        Event::Grab => grab(settings, notice, instance_name)?,
        Event::Download | Event::Upgrade => import(settings, notice, instance_name)?,
        Event::SeriesAdd | Event::SeriesDelete => series_change(settings, notice, instance_name)?,
        Event::HealthIssue | Event::HealthRestored => health(settings, notice, instance_name)?,
        Event::ImportComplete => import_complete(settings, notice, instance_name)?,
        Event::EpisodeFileDelete | Event::EpisodeFileDeleteForUpgrade => {
            file_delete(settings, notice, instance_name)?
        }
        Event::ManualInteractionRequired => manual_interaction(settings, notice, instance_name),
        // Upstream's `OnRename`: "Renamed" with the series title.
        Event::Rename => {
            let series = notice.series.as_ref()?;
            return Some(payload(
                settings,
                Some("Renamed"),
                vec![json!({"title": series.title})],
            ));
        }
        _ => return None,
    };
    Some(payload(settings, None, vec![embed]))
}

fn grab(settings: &Map<String, Value>, notice: &Notice, instance_name: &str) -> Option<Value> {
    let series = notice.series.as_ref()?;
    let release = notice.release.clone().unwrap_or_default();
    let chosen = selected(settings, "grabFields");
    let mut embed = base_embed(settings, instance_name, notice);
    embed["url"] = json!(format!(
        "http://thetvdb.com/?tab=series&id={}",
        series.tvdb_id
    ));
    embed["description"] = json!("Episode Grabbed");
    embed["title"] = json!(title(series, &notice.episodes));
    embed["color"] = json!(colors::STANDARD);
    images(&mut embed, series, &chosen, 8, 9);
    let fields: Vec<Value> = chosen
        .iter()
        .filter_map(|choice| match choice {
            0 => field("Overview", overview(&notice.episodes), false),
            1 => field("Rating", series.rating.to_string(), false),
            2 => field(
                "Genres",
                series
                    .genres
                    .iter()
                    .take(5)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", "),
                false,
            ),
            3 => field("Quality", release.quality.clone(), true),
            4 => field(
                "Group",
                release.release_group.clone().unwrap_or_default(),
                false,
            ),
            5 => field("Size", bytes(release.size), true),
            6 => field("Links", links(series), false),
            7 => field("Release", format!("```{}```", release.title), false),
            10 => field(
                "Indexer",
                release.indexer.clone().unwrap_or_default(),
                false,
            ),
            11 => field("Custom Formats", release.custom_formats.join("|"), false),
            12 => field(
                "Custom Format Score",
                release.custom_format_score.to_string(),
                false,
            ),
            _ => None,
        })
        .collect();
    embed["fields"] = Value::Array(fields);
    Some(embed)
}

fn import(settings: &Map<String, Value>, notice: &Notice, instance_name: &str) -> Option<Value> {
    let series = notice.series.as_ref()?;
    let file = notice.file.clone().unwrap_or_default();
    let upgrade = notice.is_upgrade();
    let chosen = selected(settings, "importFields");
    let mut embed = base_embed(settings, instance_name, notice);
    embed["url"] = json!(format!(
        "http://thetvdb.com/?tab=series&id={}",
        series.tvdb_id
    ));
    embed["description"] = json!(if upgrade {
        "Episode Upgraded"
    } else {
        "Episode Imported"
    });
    embed["title"] = json!(title(series, &notice.episodes));
    embed["color"] = json!(if upgrade {
        colors::UPGRADE
    } else {
        colors::SUCCESS
    });
    images(&mut embed, series, &chosen, 11, 12);
    let fields: Vec<Value> = chosen
        .iter()
        .filter_map(|choice| match choice {
            0 => field("Overview", overview(&notice.episodes), false),
            1 => field("Rating", series.rating.to_string(), false),
            2 => field(
                "Genres",
                series
                    .genres
                    .iter()
                    .take(5)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", "),
                false,
            ),
            3 => field("Quality", file.quality.clone(), true),
            5 => field(
                "Group",
                file.release_group.clone().unwrap_or_default(),
                false,
            ),
            6 => field("Size", bytes(file.size), true),
            9 => field("Links", links(series), false),
            10 => field(
                "Release",
                format!("```{}```", file.scene_name.clone().unwrap_or_default()),
                false,
            ),
            13 => field("Custom Formats", file.custom_formats.join("|"), false),
            14 => field(
                "Custom Format Score",
                file.custom_format_score.to_string(),
                false,
            ),
            // Codecs, languages and subtitles come from media info, which
            // Denkeeper doesn't read yet.
            _ => None,
        })
        .collect();
    embed["fields"] = Value::Array(fields);
    Some(embed)
}

fn series_change(
    settings: &Map<String, Value>,
    notice: &Notice,
    instance_name: &str,
) -> Option<Value> {
    let series = notice.series.as_ref()?;
    let added = notice.event == Event::SeriesAdd;
    let chosen = selected(settings, "importFields");
    let mut embed = json!({
        "author": author(settings, instance_name),
        "url": format!("http://thetvdb.com/?tab=series&id={}", series.tvdb_id),
        "title": series.title,
        "description": if added {
            "Series Added".to_owned()
        } else if notice.deleted_files {
            "Series removed and all files were deleted".to_owned()
        } else {
            "Series removed, files were not deleted".to_owned()
        },
        "color": if added { colors::SUCCESS } else { colors::DANGER },
        "fields": [{"name": "Links", "value": links(series)}],
    });
    images(&mut embed, series, &chosen, 11, 12);
    Some(embed)
}

/// Upstream's `OnImportComplete`.
fn import_complete(
    settings: &Map<String, Value>,
    notice: &Notice,
    instance_name: &str,
) -> Option<Value> {
    let series = notice.series.as_ref()?;
    let chosen = selected(settings, "importFields");
    let release = notice.release.clone().unwrap_or_default();
    let mut embed = base_embed(settings, instance_name, notice);
    embed["url"] = json!(format!(
        "http://thetvdb.com/?tab=series&id={}",
        series.tvdb_id
    ));
    embed["description"] = json!("Import Complete");
    embed["title"] = json!(title(series, &notice.episodes));
    embed["color"] = json!(colors::SUCCESS);
    images(&mut embed, series, &chosen, 11, 12);
    let size = if release.size > 0 {
        release.size
    } else {
        notice.files.iter().map(|file| file.size).sum()
    };
    let fields: Vec<Value> = chosen
        .iter()
        .filter_map(|choice| match choice {
            0 => field("Overview", overview(&notice.episodes), false),
            1 => field("Rating", series.rating.to_string(), false),
            2 => field(
                "Genres",
                series
                    .genres
                    .iter()
                    .take(5)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", "),
                false,
            ),
            3 => field("Quality", release.quality.clone(), true),
            5 => field(
                "Group",
                release.release_group.clone().unwrap_or_default(),
                false,
            ),
            6 => field("Size", bytes(size), true),
            9 => field("Links", links(series), false),
            10 => field("Release", format!("```{}```", release.title), false),
            _ => None,
        })
        .collect();
    embed["fields"] = Value::Array(fields);
    Some(embed)
}

/// Upstream's `OnEpisodeFileDelete`.
fn file_delete(
    settings: &Map<String, Value>,
    notice: &Notice,
    instance_name: &str,
) -> Option<Value> {
    let series = notice.series.as_ref()?;
    let file = notice.file.clone().unwrap_or_default();
    let mut embed = base_embed(settings, instance_name, notice);
    embed["url"] = json!(format!(
        "http://thetvdb.com/?tab=series&id={}",
        series.tvdb_id
    ));
    embed["title"] = json!(title(series, &notice.episodes));
    embed["description"] = json!("Episode Deleted");
    embed["color"] = json!(colors::DANGER);
    embed["fields"] = json!([
        {"name": "Reason", "value": notice.delete_reason.clone().unwrap_or_default()},
        {"name": "File name", "value": format!("```{}```", file.path)},
    ]);
    Some(embed)
}

/// Upstream's `OnManualInteractionRequired`: the series may be unknown.
fn manual_interaction(
    settings: &Map<String, Value>,
    notice: &Notice,
    instance_name: &str,
) -> Value {
    let series = notice.series.as_ref();
    let release = notice.release.clone().unwrap_or_default();
    let chosen = selected(settings, "manualInteractionFields");
    let mut embed = base_embed(settings, instance_name, notice);
    if let Some(series) = series.filter(|series| series.tvdb_id > 0) {
        embed["url"] = json!(format!(
            "http://thetvdb.com/?tab=series&id={}",
            series.tvdb_id
        ));
    }
    embed["description"] = json!("Manual interaction needed");
    if let Some(series) = series {
        embed["title"] = json!(title(series, &notice.episodes));
        images(&mut embed, series, &chosen, 8, 9);
    }
    embed["color"] = json!(colors::STANDARD);
    let fields: Vec<Value> = chosen
        .iter()
        .filter_map(|choice| match choice {
            0 => field("Overview", overview(&notice.episodes), false),
            1 => field(
                "Rating",
                series.map(|s| s.rating.to_string()).unwrap_or_default(),
                false,
            ),
            2 => field(
                "Genres",
                series
                    .map(|s| {
                        s.genres
                            .iter()
                            .take(5)
                            .cloned()
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default(),
                false,
            ),
            3 => field("Quality", release.quality.clone(), true),
            4 => field(
                "Group",
                release.release_group.clone().unwrap_or_default(),
                false,
            ),
            5 => field("Size", bytes(notice.download_size.unwrap_or(0)), true),
            6 => field("Links", series.map(links).unwrap_or_default(), false),
            7 => field(
                "Download",
                format!(
                    "```{}```",
                    notice.download_title.clone().unwrap_or_default()
                ),
                false,
            ),
            _ => None,
        })
        .collect();
    embed["fields"] = Value::Array(fields);
    embed
}

fn health(settings: &Map<String, Value>, notice: &Notice, instance_name: &str) -> Option<Value> {
    let health = notice.health.as_ref()?;
    let mut embed = base_embed(settings, instance_name, notice);
    if notice.event == Event::HealthIssue {
        embed["title"] = json!(health.source);
        embed["description"] = json!(health.message);
        embed["color"] = json!(if health.kind == "warning" {
            colors::WARNING
        } else {
            colors::DANGER
        });
    } else {
        embed["title"] = json!(format!("Health Issue Resolved: {}", health.source));
        embed["description"] = json!(format!(
            "The following issue is now resolved: {}",
            health.message
        ));
        embed["color"] = json!(colors::SUCCESS);
    }
    Some(embed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notice::{NoticeFile, NoticeHealth, NoticeRelease};

    fn series() -> NoticeSeries {
        NoticeSeries {
            id: 1,
            title: "Kim Possible".to_owned(),
            tvdb_id: 77808,
            imdb_id: Some("tt0279600".to_owned()),
            series_type: "standard".to_owned(),
            genres: vec!["Animation".to_owned(), "Comedy".to_owned()],
            rating: 7.9,
            images: vec![json!({"coverType": "poster", "remoteUrl": "https://img/p.jpg"})],
            ..NoticeSeries::default()
        }
    }

    fn episode(season: i32, number: i32, title: &str) -> NoticeEpisode {
        NoticeEpisode {
            season_number: season,
            episode_number: number,
            title: Some(title.to_owned()),
            overview: Some("Kim saves the day.".to_owned()),
            ..NoticeEpisode::default()
        }
    }

    fn settings(fields: &str, chosen: &[i64]) -> Map<String, Value> {
        let mut settings = Map::new();
        settings.insert(fields.to_owned(), json!(chosen));
        settings
    }

    #[test]
    fn titles_follow_upstream() {
        let series = series();
        assert_eq!(
            title(
                &series,
                &[episode(1, 1, "Crush"), episode(1, 2, "Bueller's Day Off")]
            ),
            "Kim Possible - 1x01x02 - Crush + Bueller's Day Off"
        );
        assert_eq!(
            title(
                &series,
                &[episode(1, 1, "a"), episode(2, 1, "b"), episode(3, 1, "c")]
            ),
            "Kim Possible - Seasons 1-3"
        );
        assert_eq!(seasons(&[1, 3]), "Seasons 1, 3");
        assert_eq!(title(&series, &[]), "Kim Possible");
        let mut quoted = series;
        quoted.title = "A `B`".to_owned();
        assert_eq!(title(&quoted, &[]), "A \\`B\\`");
    }

    #[test]
    fn sizes_read_as_upstream() {
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(1_610_612_736), "1.5 GB");
        assert_eq!(bytes(734_003_200), "700 MB");
    }

    #[test]
    fn a_grab_has_the_chosen_fields_in_order() {
        let mut notice = Notice::new(Event::Grab);
        notice.series = Some(series());
        notice.episodes = vec![episode(1, 1, "Crush")];
        notice.release = Some(NoticeRelease {
            title: "Kim.Possible.S01E01.1080p.WEB-DL-GRP".to_owned(),
            quality: "WEBDL-1080p".to_owned(),
            size: 734_003_200,
            indexer: Some("Jackett".to_owned()),
            ..NoticeRelease::default()
        });
        let sent = message(
            &settings("grabFields", &[3, 5, 8, 4, 10]),
            &notice,
            "Denkeeper",
        )
        .unwrap();
        let embed = &sent["embeds"][0];
        assert_eq!(embed["description"], "Episode Grabbed");
        assert_eq!(embed["title"], "Kim Possible - 1x01 - Crush");
        assert_eq!(embed["color"], colors::STANDARD);
        assert_eq!(embed["author"]["name"], "Denkeeper");
        assert_eq!(embed["thumbnail"]["url"], "https://img/p.jpg");
        let names: Vec<&str> = embed["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["name"].as_str().unwrap())
            .collect();
        // Group is empty, so it's left out.
        assert_eq!(names, ["Quality", "Size", "Indexer"]);
        assert_eq!(embed["fields"][1]["value"], "700 MB");
        assert_eq!(embed["fields"][0]["inline"], true);
    }

    #[test]
    fn an_import_with_replaced_files_is_an_upgrade() {
        let mut notice = Notice::new(Event::Download);
        notice.series = Some(series());
        notice.episodes = vec![episode(1, 1, "Crush")];
        notice.file = Some(NoticeFile {
            quality: "Bluray-1080p".to_owned(),
            ..NoticeFile::default()
        });
        let mut settings = settings("importFields", &[3, 9]);
        settings.insert("author".to_owned(), json!("Living Room"));
        let embed = message(&settings, &notice, "Denkeeper").unwrap()["embeds"][0].clone();
        assert_eq!(embed["description"], "Episode Imported");
        assert_eq!(embed["author"]["name"], "Living Room");
        notice.replaced_files = vec![NoticeFile::default()];
        let embed = message(&settings, &notice, "Denkeeper").unwrap()["embeds"][0].clone();
        assert_eq!(embed["description"], "Episode Upgraded");
        assert_eq!(embed["color"], colors::UPGRADE);
        assert!(
            embed["fields"][1]["value"]
                .as_str()
                .unwrap()
                .ends_with("[IMDB](https://imdb.com/title/tt0279600/)"),
            "the links field ends with the IMDb link: {embed}"
        );
    }

    #[test]
    fn health_issues_and_restores() {
        let mut notice = Notice::new(Event::HealthIssue);
        notice.health = Some(NoticeHealth {
            source: "RootFolderCheck".to_owned(),
            kind: "warning".to_owned(),
            message: "Empty root folder: /tv".to_owned(),
            wiki_url: None,
        });
        let embed = message(&Map::new(), &notice, "Denkeeper").unwrap()["embeds"][0].clone();
        assert_eq!(
            (embed["title"].clone(), embed["color"].clone()),
            (json!("RootFolderCheck"), json!(colors::WARNING))
        );
        notice.event = Event::HealthRestored;
        let embed = message(&Map::new(), &notice, "Denkeeper").unwrap()["embeds"][0].clone();
        assert_eq!(embed["title"], "Health Issue Resolved: RootFolderCheck");
        assert_eq!(
            embed["description"],
            "The following issue is now resolved: Empty root folder: /tv"
        );
    }

    #[test]
    fn deletes_name_the_reason_and_file() {
        let mut notice = Notice::new(Event::EpisodeFileDelete);
        notice.series = Some(series());
        notice.episodes = vec![episode(1, 1, "Crush")];
        notice.delete_reason = Some("Upgrade".to_owned());
        notice.file = Some(NoticeFile {
            path: "/tv/Kim Possible/Season 01/e01.mkv".to_owned(),
            ..NoticeFile::default()
        });
        let embed = message(&Map::new(), &notice, "x").unwrap()["embeds"][0].clone();
        assert_eq!(embed["description"], "Episode Deleted");
        assert_eq!(embed["fields"][0]["value"], "Upgrade");
        assert_eq!(
            embed["fields"][1]["value"],
            "```/tv/Kim Possible/Season 01/e01.mkv```"
        );
    }

    #[test]
    fn manual_interaction_works_without_a_series() {
        let mut notice = Notice::new(Event::ManualInteractionRequired);
        notice.download_title = Some("Unknown.Show.S01E01".to_owned());
        notice.download_size = Some(1_073_741_824);
        let embed = message(
            &settings("manualInteractionFields", &[5, 7, 6]),
            &notice,
            "x",
        )
        .unwrap()["embeds"][0]
            .clone();
        assert_eq!(embed["description"], "Manual interaction needed");
        assert!(
            embed.get("url").is_none(),
            "a notice without a series links nowhere: {embed}"
        );
        let names: Vec<&str> = embed["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["Size", "Download"]);
        assert_eq!(embed["fields"][0]["value"], "1 GB");
    }

    #[test]
    fn import_complete_sums_the_files_without_a_release_size() {
        let mut notice = Notice::new(Event::ImportComplete);
        notice.series = Some(series());
        notice.episodes = vec![episode(1, 1, "Crush")];
        notice.files = vec![
            NoticeFile {
                size: 524_288_000,
                ..NoticeFile::default()
            },
            NoticeFile {
                size: 524_288_000,
                ..NoticeFile::default()
            },
        ];
        let embed =
            message(&settings("importFields", &[6]), &notice, "x").unwrap()["embeds"][0].clone();
        assert_eq!(embed["description"], "Import Complete");
        assert_eq!(embed["fields"][0]["value"], "1000 MB");
    }

    #[test]
    fn a_rename_names_the_series() {
        let mut notice = Notice::new(Event::Rename);
        notice.series = Some(series());
        let sent = message(&Map::new(), &notice, "x").unwrap();
        assert_eq!(sent["content"], "Renamed");
        assert_eq!(sent["embeds"][0]["title"], notice.series.unwrap().title);
    }

    #[test]
    fn a_series_delete_says_whether_files_went() {
        let mut notice = Notice::new(Event::SeriesDelete);
        notice.series = Some(series());
        notice.deleted_files = true;
        let embed = message(&Map::new(), &notice, "x").unwrap()["embeds"][0].clone();
        assert_eq!(
            embed["description"],
            "Series removed and all files were deleted"
        );
        assert_eq!(embed["color"], colors::DANGER);
    }
}
