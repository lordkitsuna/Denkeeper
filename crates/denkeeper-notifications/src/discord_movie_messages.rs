//! Discord's embeds for Radarr's notices (D166): Radarr's `Discord.cs`
//! (`OnGrab`, `OnDownload`, `OnMovieAdded`, `OnMovieDelete`,
//! `OnMovieFileDelete`, `OnMovieRename`, `OnManualInteractionRequired`),
//! built from a [`Notice`] with a movie.

use serde_json::{Map, Value, json};

use crate::discord::payload;
use crate::discord_messages::{bytes, colors, field, selected};
use crate::events::Event;
use crate::notice::{Notice, NoticeMovie};

const ICON: &str = "https://raw.githubusercontent.com/Radarr/Radarr/develop/Logo/256.png";

/// Radarr's `DiscordGrabFieldType`, `DiscordImportFieldType` and
/// `DiscordManualInteractionFieldType` numbers that differ by list.
struct Numbers {
    group: i64,
    size: i64,
    links: i64,
    release: i64,
    poster: i64,
    fanart: i64,
    tags: i64,
    custom_formats: i64,
    custom_format_score: i64,
}

const GRAB: Numbers = Numbers {
    group: 4,
    size: 5,
    links: 6,
    release: 7,
    poster: 8,
    fanart: 9,
    tags: 13,
    custom_formats: 11,
    custom_format_score: 12,
};
const IMPORT: Numbers = Numbers {
    group: 5,
    size: 6,
    links: 9,
    release: 10,
    poster: 11,
    fanart: 12,
    tags: 13,
    custom_formats: 14,
    custom_format_score: 15,
};
/// Manual interaction: 7 is the download's title; no formats.
const MANUAL: Numbers = Numbers {
    group: 4,
    size: 5,
    links: 6,
    release: 7,
    poster: 8,
    fanart: 9,
    tags: 10,
    custom_formats: -1,
    custom_format_score: -1,
};

fn author(settings: &Map<String, Value>, instance_name: &str) -> Value {
    let name = settings
        .get("author")
        .and_then(Value::as_str)
        .filter(|author| !author.trim().is_empty())
        .unwrap_or(instance_name);
    json!({"name": name, "icon_url": ICON})
}

/// Radarr's `GetTitle`: `Title (Year)`, backticks escaped, at most 256
/// characters.
fn title(movie: &NoticeMovie) -> String {
    let title = if movie.year > 0 {
        format!("{} ({})", movie.title, movie.year)
    } else {
        movie.title.clone()
    }
    .replace('`', "\\`");
    if title.chars().count() > 256 {
        let cut: String = title.chars().take(253).collect();
        format!("{}...", cut.trim_end_matches('\\'))
    } else {
        title
    }
}

/// Radarr's `GetLinksString`.
fn links(movie: &NoticeMovie) -> String {
    let mut links = vec![format!(
        "[TMDb](https://themoviedb.org/movie/{})",
        movie.tmdb_id
    )];
    if let Some(imdb) = movie.imdb_id.as_deref().filter(|id| !id.trim().is_empty()) {
        links.push(format!("[Trakt](https://trakt.tv/movies/{imdb})"));
        links.push(format!("[IMDb](https://imdb.com/title/{imdb}/)"));
    }
    if let Some(trailer) = movie
        .youtube_trailer_id
        .as_deref()
        .filter(|id| !id.trim().is_empty())
    {
        links.push(format!(
            "[YouTube](https://www.youtube.com/watch?v={trailer})"
        ));
    }
    if let Some(website) = movie
        .website
        .as_deref()
        .filter(|url| !url.trim().is_empty())
    {
        links.push(format!("[Website]({website})"));
    }
    links.join(" / ")
}

fn overview(movie: &NoticeMovie) -> String {
    let overview = movie.overview.clone().unwrap_or_default();
    if overview.chars().count() <= 300 {
        overview
    } else {
        format!("{}...", overview.chars().take(300).collect::<String>())
    }
}

fn genres(movie: &NoticeMovie) -> String {
    movie
        .genres
        .iter()
        .take(5)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ")
}

fn rating(movie: &NoticeMovie) -> String {
    movie
        .tmdb_rating
        .map(|rating| rating.to_string())
        .unwrap_or_default()
}

fn embed(
    settings: &Map<String, Value>,
    notice: &Notice,
    movie: &NoticeMovie,
    instance_name: &str,
) -> Value {
    json!({
        "author": author(settings, instance_name),
        "url": format!("https://www.themoviedb.org/movie/{}", movie.tmdb_id),
        "title": title(movie),
        "timestamp": notice.occurred_at.to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
    })
}

/// The poster and fanart, when their field numbers are selected.
fn images(embed: &mut Value, movie: &NoticeMovie, chosen: &[i64], numbers: &Numbers) {
    if chosen.contains(&numbers.poster) {
        embed["thumbnail"] = json!({"url": movie.image("poster")});
    }
    if chosen.contains(&numbers.fanart) {
        embed["image"] = json!({"url": movie.image("fanart")});
    }
}

/// The Discord message for a movie's `notice`, or `None` for an event
/// Radarr doesn't send this way.
pub(crate) fn message(
    settings: &Map<String, Value>,
    notice: &Notice,
    movie: &NoticeMovie,
    instance_name: &str,
) -> Option<Value> {
    let embed = match notice.event {
        Event::Grab => grab(settings, notice, movie, instance_name),
        Event::Download | Event::Upgrade => import(settings, notice, movie, instance_name),
        Event::MovieAdded | Event::MovieDelete => {
            movie_change(settings, notice, movie, instance_name)
        }
        Event::MovieFileDelete | Event::MovieFileDeleteForUpgrade => {
            let file = notice.file.clone().unwrap_or_default();
            let mut embed = embed(settings, notice, movie, instance_name);
            embed["description"] = json!("Movie File Deleted");
            embed["color"] = json!(colors::DANGER);
            embed["fields"] = json!([
                {"name": "Reason", "value": notice.delete_reason.clone().unwrap_or_default()},
                {"name": "File name", "value": format!("```{}```", file.path)},
            ]);
            embed
        }
        Event::ManualInteractionRequired => {
            manual_interaction(settings, notice, movie, instance_name)
        }
        // Radarr's `OnMovieRename`: "Renamed", an embed per file.
        Event::Rename => {
            let embeds = notice
                .files
                .iter()
                .map(|file| {
                    json!({
                        "title": movie.title,
                        "description": format!(
                            "{} renamed to {}",
                            file.previous_relative_path.clone().unwrap_or_default(),
                            file.relative_path
                        ),
                    })
                })
                .collect();
            return Some(payload(settings, Some("Renamed"), embeds));
        }
        _ => return None,
    };
    Some(payload(settings, None, vec![embed]))
}

fn grab(
    settings: &Map<String, Value>,
    notice: &Notice,
    movie: &NoticeMovie,
    instance_name: &str,
) -> Value {
    let release = notice.release.clone().unwrap_or_default();
    let chosen = selected(settings, "grabFields");
    let mut embed = embed(settings, notice, movie, instance_name);
    embed["description"] = json!("Movie Grabbed");
    embed["color"] = json!(colors::STANDARD);
    images(&mut embed, movie, &chosen, &GRAB);
    let fields: Vec<Value> = chosen
        .iter()
        .filter_map(|choice| match *choice {
            0 => field("Overview", overview(movie), false),
            1 => field("Rating", rating(movie), false),
            2 => field("Genres", genres(movie), false),
            3 => field("Quality", release.quality.clone(), true),
            choice if choice == GRAB.group => field(
                "Group",
                release.release_group.clone().unwrap_or_default(),
                false,
            ),
            choice if choice == GRAB.size => field("Size", bytes(release.size), true),
            choice if choice == GRAB.release => {
                field("Release", format!("```{}```", release.title), false)
            }
            choice if choice == GRAB.links => field("Links", links(movie), false),
            choice if choice == GRAB.custom_formats => {
                field("Custom Formats", release.custom_formats.join("|"), false)
            }
            choice if choice == GRAB.custom_format_score => field(
                "Custom Format Score",
                release.custom_format_score.to_string(),
                false,
            ),
            10 => field(
                "Indexer",
                release.indexer.clone().unwrap_or_default(),
                false,
            ),
            choice if choice == GRAB.tags => field("Tags", movie.tags.join(", "), false),
            _ => None,
        })
        .collect();
    embed["fields"] = Value::Array(fields);
    embed
}

fn import(
    settings: &Map<String, Value>,
    notice: &Notice,
    movie: &NoticeMovie,
    instance_name: &str,
) -> Value {
    let file = notice.file.clone().unwrap_or_default();
    let upgrade = notice.is_upgrade();
    let chosen = selected(settings, "importFields");
    let mut embed = embed(settings, notice, movie, instance_name);
    embed["description"] = json!(if upgrade {
        "Movie Upgraded"
    } else {
        "Movie Imported"
    });
    embed["color"] = json!(if upgrade {
        colors::UPGRADE
    } else {
        colors::SUCCESS
    });
    images(&mut embed, movie, &chosen, &IMPORT);
    let fields: Vec<Value> = chosen
        .iter()
        .filter_map(|choice| match *choice {
            0 => field("Overview", overview(movie), false),
            1 => field("Rating", rating(movie), false),
            2 => field("Genres", genres(movie), false),
            3 => field("Quality", file.quality.clone(), true),
            choice if choice == IMPORT.group => field(
                "Group",
                file.release_group.clone().unwrap_or_default(),
                false,
            ),
            choice if choice == IMPORT.size => field("Size", bytes(file.size), true),
            choice if choice == IMPORT.links => field("Links", links(movie), false),
            choice if choice == IMPORT.release => field(
                "Release",
                format!("```{}```", file.scene_name.clone().unwrap_or_default()),
                false,
            ),
            choice if choice == IMPORT.tags => field("Tags", movie.tags.join(", "), false),
            choice if choice == IMPORT.custom_formats => {
                field("Custom Formats", file.custom_formats.join("|"), false)
            }
            choice if choice == IMPORT.custom_format_score => field(
                "Custom Format Score",
                file.custom_format_score.to_string(),
                false,
            ),
            // Codecs, languages and subtitles come from media info, which
            // Denkeeper doesn't read.
            _ => None,
        })
        .collect();
    embed["fields"] = Value::Array(fields);
    embed
}

/// Radarr's `OnMovieAdded` and `OnMovieDelete`: the title (not
/// `GetTitle`), the links, and the import fields' images.
fn movie_change(
    settings: &Map<String, Value>,
    notice: &Notice,
    movie: &NoticeMovie,
    instance_name: &str,
) -> Value {
    let chosen = selected(settings, "importFields");
    let mut embed = json!({
        "author": author(settings, instance_name),
        "url": format!("https://www.themoviedb.org/movie/{}", movie.tmdb_id),
        "title": movie.title,
        "fields": [{"name": "Links", "value": links(movie)}],
    });
    if notice.event == Event::MovieAdded {
        embed["description"] = json!("Movie Added");
        embed["color"] = json!(colors::SUCCESS);
    } else {
        embed["description"] = json!(if notice.deleted_files {
            "Movie removed and all files were deleted"
        } else {
            "Movie removed, files were not deleted"
        });
        embed["color"] = json!(colors::DANGER);
    }
    images(&mut embed, movie, &chosen, &IMPORT);
    embed
}

fn manual_interaction(
    settings: &Map<String, Value>,
    notice: &Notice,
    movie: &NoticeMovie,
    instance_name: &str,
) -> Value {
    let release = notice.release.clone().unwrap_or_default();
    let chosen = selected(settings, "manualInteractionFields");
    let mut embed = embed(settings, notice, movie, instance_name);
    if movie.tmdb_id <= 0 {
        embed["url"] = Value::Null;
    }
    embed["description"] = json!("Manual interaction needed");
    embed["color"] = json!(colors::STANDARD);
    images(&mut embed, movie, &chosen, &MANUAL);
    let fields: Vec<Value> = chosen
        .iter()
        .filter_map(|choice| match *choice {
            0 => field("Overview", overview(movie), false),
            1 => field("Rating", rating(movie), false),
            2 => field("Genres", genres(movie), false),
            3 => field("Quality", release.quality.clone(), true),
            choice if choice == MANUAL.group => field(
                "Group",
                release.release_group.clone().unwrap_or_default(),
                false,
            ),
            choice if choice == MANUAL.size => {
                field("Size", bytes(notice.download_size.unwrap_or(0)), true)
            }
            choice if choice == MANUAL.release => field(
                "Download",
                format!(
                    "```{}```",
                    notice.download_title.clone().unwrap_or_default()
                ),
                false,
            ),
            choice if choice == MANUAL.links => field("Links", links(movie), false),
            choice if choice == MANUAL.tags => field("Tags", movie.tags.join(", "), false),
            _ => None,
        })
        .collect();
    embed["fields"] = Value::Array(fields);
    embed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notice::{NoticeFile, NoticeRelease};

    fn heist() -> NoticeMovie {
        NoticeMovie {
            id: 7,
            title: "Possible Heist".to_owned(),
            year: 2021,
            tmdb_id: 900_001,
            imdb_id: Some("tt9100010".to_owned()),
            overview: Some("A job.".to_owned()),
            genres: vec!["Crime".to_owned()],
            tmdb_rating: Some(7.5),
            images: vec![json!({"coverType": "poster", "remoteUrl": "https://p"})],
            tags: vec!["heist".to_owned()],
            ..NoticeMovie::default()
        }
    }

    fn settings(fields: Value) -> Map<String, Value> {
        fields.as_object().cloned().unwrap()
    }

    #[test]
    fn a_grab_is_radarrs_embed() {
        let mut notice = Notice::new(Event::Grab);
        notice.movie = Some(heist());
        notice.release = Some(NoticeRelease {
            title: "Possible.Heist.2021.1080p-GRP".to_owned(),
            quality: "WEBDL-1080p".to_owned(),
            size: 1_610_612_736,
            ..NoticeRelease::default()
        });
        let message = message(
            &settings(json!({"grabFields": [0, 1, 3, 5, 6, 7, 8, 13]})),
            &notice,
            notice.movie.as_ref().unwrap(),
            "Denkeeper",
        )
        .unwrap();
        let embed = &message["embeds"][0];
        assert_eq!(embed["title"], "Possible Heist (2021)");
        assert_eq!(embed["description"], "Movie Grabbed");
        assert_eq!(embed["url"], "https://www.themoviedb.org/movie/900001");
        assert_eq!(embed["author"]["icon_url"], ICON);
        assert_eq!(embed["thumbnail"]["url"], "https://p");
        let names: Vec<&str> = embed["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|field| field["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "Overview", "Rating", "Quality", "Size", "Links", "Release", "Tags"
            ]
        );
        assert_eq!(embed["fields"][1]["value"], "7.5");
        assert_eq!(embed["fields"][3]["value"], "1.5 GB");
        assert_eq!(
            embed["fields"][4]["value"],
            "[TMDb](https://themoviedb.org/movie/900001) / [Trakt](https://trakt.tv/movies/tt9100010) / [IMDb](https://imdb.com/title/tt9100010/)"
        );
    }

    #[test]
    fn deletes_renames_and_adds_say_radarrs_words() {
        let mut deleted = Notice::new(Event::MovieDelete);
        deleted.movie = Some(heist());
        deleted.deleted_files = true;
        let movie = heist();
        let message = message(&Map::new(), &deleted, &movie, "x").unwrap();
        assert_eq!(
            message["embeds"][0]["description"],
            "Movie removed and all files were deleted"
        );
        assert_eq!(message["embeds"][0]["title"], "Possible Heist");

        let mut renamed = Notice::new(Event::Rename);
        renamed.files = vec![NoticeFile {
            relative_path: "New.mkv".to_owned(),
            previous_relative_path: Some("Old.mkv".to_owned()),
            ..NoticeFile::default()
        }];
        let message = super::message(&Map::new(), &renamed, &movie, "x").unwrap();
        assert_eq!(message["content"], "Renamed");
        assert_eq!(
            message["embeds"][0]["description"],
            "Old.mkv renamed to New.mkv"
        );

        let mut removed = Notice::new(Event::MovieFileDelete);
        removed.delete_reason = Some("MissingFromDisk".to_owned());
        removed.file = Some(NoticeFile {
            path: "/movies/a.mkv".to_owned(),
            ..NoticeFile::default()
        });
        let message = super::message(&Map::new(), &removed, &movie, "x").unwrap();
        assert_eq!(
            message["embeds"][0]["fields"][0]["value"],
            "MissingFromDisk"
        );
        assert_eq!(
            message["embeds"][0]["fields"][1]["value"],
            "```/movies/a.mkv```"
        );
    }

    #[test]
    fn long_titles_are_cut_as_radarrs() {
        let movie = NoticeMovie {
            title: "x".repeat(300),
            ..NoticeMovie::default()
        };
        assert_eq!(title(&movie).chars().count(), 256);
        assert!(
            title(&movie).ends_with("..."),
            "a cut title ends with an ellipsis"
        );
    }
}
