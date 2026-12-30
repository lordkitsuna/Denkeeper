//! Sonarr's v3 resources from v5's, and v3 request bodies as v5 reads
//! them (D230). Sonarr's `src/Sonarr.Api.V3` resources (GPLv3, Copyright
//! Team Sonarr) say what each v3 field holds. Objects are recognized by
//! their v5 shape wherever they are nested (a series in a queue item, a
//! file's media info in an episode), so one walk converts any answer.

use axum::http::{Method, StatusCode};
use serde_json::{Map, Value, json};

/// Whether the v3 body of `method` on `route` is converted before the v5
/// handler reads it; every other body passes through unread.
#[must_use]
pub fn converts_request(method: &Method, route: &str) -> bool {
    matches!(
        (method.as_str(), route),
        ("POST" | "PUT", "/releaseprofile" | "/releaseprofile/{id}")
            | ("POST", "/series")
            | ("PUT", "/series/{id}" | "/episodefile/editor")
    )
}

/// The v3 status for v5's `status` to `method route`: v3 accepts every
/// update with 202, while v5 answers two of them with 200 (upstream's
/// `EpisodeController` and `RemotePathMappingController`).
#[must_use]
pub fn status(method: &Method, route: &str, status: StatusCode) -> StatusCode {
    match (method.as_str(), route, status) {
        ("PUT", "/episode/{id}" | "/remotepathmapping/{id}", StatusCode::OK) => {
            StatusCode::ACCEPTED
        }
        _ => status,
    }
}

/// Converts a v3 request body to v5's ([`converts_request`]).
pub fn request(method: &Method, route: &str, body: &mut Value) {
    match (method.as_str(), route) {
        (_, "/releaseprofile" | "/releaseprofile/{id}") => {
            // v3's one indexer (0: any) is v5's list.
            if let Value::Object(object) = body {
                let indexer = object
                    .remove("indexerId")
                    .and_then(|id| id.as_i64())
                    .unwrap_or(0);
                // v3 has no grace period: the model's default.
                object.entry("airDateGracePeriod").or_insert(json!(0));
                object.entry("indexerIds").or_insert_with(|| {
                    if indexer > 0 {
                        json!([indexer])
                    } else {
                        json!([])
                    }
                });
            }
        }
        ("POST", "/series") => {
            // Upstream's v3 `ToModel`: `SeasonType ?? SeasonType.Official`.
            if let Value::Object(object) = body
                && object.get("seasonType").is_none_or(Value::is_null)
            {
                object.insert("seasonType".to_owned(), json!("official"));
            }
        }
        ("PUT", "/series/{id}") => {
            // Upstream's v3 `UpdateSeries`: "Don't change the season type
            // for an existing series"; without it v5 keeps the stored one.
            if let Value::Object(object) = body {
                object.remove("seasonType");
            }
        }
        ("PUT", "/episodefile/editor") => {
            // v3's `EpisodeFileListResource`: one change for many files.
            let ids: Vec<Value> = body["episodeFileIds"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let files = ids
                .into_iter()
                .map(|id| {
                    let mut file = Map::new();
                    file.insert("id".to_owned(), id);
                    for key in ["languages", "quality", "sceneName", "releaseGroup"] {
                        if let Some(value) = body.get(key).filter(|value| !value.is_null()) {
                            file.insert(key.to_owned(), value.clone());
                        }
                    }
                    Value::Object(file)
                })
                .collect();
            *body = Value::Array(files);
        }
        _ => {}
    }
}

/// Converts a successful v5 answer to v3's: every nested object by its
/// shape, then what only `route` answers.
pub fn response(method: &Method, route: &str, query: Option<&str>, body: &mut Value) {
    walk(body);
    match (method.as_str(), route) {
        ("GET", "/system/status") => {
            body["isContainerized"] = Value::Bool(false);
            body["sqliteVersion"] = Value::Null;
            // v3 lives under `/sonarr` (D230), so that is its base: Ombi's
            // connection test fails unless `urlBase` equals the base URL
            // it was given (D238).
            let url_base = body["urlBase"].as_str().unwrap_or_default();
            body["urlBase"] = Value::String(format!("{url_base}/sonarr"));
        }
        (_, "/qualitydefinition" | "/qualitydefinition/{id}" | "/qualitydefinition/update") => {
            // v3's sizes are the definition's; here they are each
            // profile's (as in v5), so the definition has none.
            for_each_object(body, |definition| {
                for key in ["minSize", "maxSize", "preferredSize"] {
                    definition.entry(key).or_insert(Value::Null);
                }
            });
        }
        ("GET", "/importlistexclusion/paged") => *body = paged(std::mem::take(body), query),
        _ => {}
    }
}

/// Every object in `value` (itself, or an array's items).
fn for_each_object(value: &mut Value, mut apply: impl FnMut(&mut Map<String, Value>)) {
    match value {
        Value::Object(object) => apply(object),
        Value::Array(items) => items
            .iter_mut()
            .filter_map(Value::as_object_mut)
            .for_each(apply),
        _ => {}
    }
}

/// Converts the objects in `value`, the innermost first.
fn walk(value: &mut Value) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(walk),
        Value::Object(object) => {
            object.values_mut().for_each(walk);
            convert_object(object);
        }
        _ => {}
    }
}

fn has(object: &Map<String, Value>, keys: &[&str]) -> bool {
    keys.iter().all(|key| object.contains_key(*key))
}

/// One object, by its v5 shape.
fn convert_object(object: &mut Map<String, Value>) {
    if has(object, &["titleSlug", "seriesType"]) {
        // A series: language profiles are gone, every series names
        // upstream's one deprecated profile.
        object.insert("languageProfileId".to_owned(), json!(1));
    } else if has(object, &["release", "decision", "parsedInfo"]) {
        flatten_release(object);
    } else if has(object, &["episodeIds", "trackedDownloadState"]) {
        queue_item(object);
    } else if has(object, &["indexerIds", "airDateRestriction"]) {
        let first = object["indexerIds"]
            .as_array()
            .and_then(|ids| ids.first())
            .cloned()
            .unwrap_or(json!(0));
        object.insert("indexerId".to_owned(), first);
    } else if object.contains_key("audioStreams") {
        media_info(object);
    }
}

/// v3's flat `ReleaseResource` from v5's parts: the release, what the
/// parser read and the decision side by side, the rejections as their
/// messages, and the season as upstream's first (-1 for none).
fn flatten_release(object: &mut Map<String, Value>) {
    let release = object.remove("release").unwrap_or(Value::Null);
    let parsed = object.remove("parsedInfo").unwrap_or(Value::Null);
    let decision = object.remove("decision").unwrap_or(Value::Null);
    object.remove("history");
    for part in [&release, &parsed] {
        if let Value::Object(fields) = part {
            for (key, value) in fields {
                object.insert(key.clone(), value.clone());
            }
        }
    }
    if let Value::Object(fields) = &decision {
        for key in ["approved", "temporarilyRejected", "rejected"] {
            if let Some(value) = fields.get(key) {
                object.insert(key.to_owned(), value.clone());
            }
        }
        let messages: Vec<Value> = fields
            .get("rejections")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|rejection| match rejection {
                Value::String(_) => rejection.clone(),
                other => other.get("message").cloned().unwrap_or(Value::Null),
            })
            .collect();
        object.insert("rejections".to_owned(), Value::Array(messages));
    }
    let season = parsed["seasonNumbers"]
        .as_array()
        .and_then(|seasons| seasons.first())
        .cloned()
        .unwrap_or(json!(-1));
    object.insert("seasonNumber".to_owned(), season);
}

/// v3's queue item: one episode (the first of v5's), its season and
/// whether it has a file, and `sizeleft`/`timeleft` spelt as v3 does.
fn queue_item(object: &mut Map<String, Value>) {
    let first_id = object["episodeIds"]
        .as_array()
        .and_then(|ids| ids.first())
        .cloned()
        .unwrap_or(Value::Null);
    let episode = object
        .get("episodes")
        .and_then(Value::as_array)
        .and_then(|episodes| episodes.first())
        .cloned();
    let season = object
        .get("seasons")
        .and_then(Value::as_array)
        .and_then(|seasons| seasons.first())
        .and_then(|season| season.get("seasonNumber"))
        .cloned()
        .or_else(|| {
            episode
                .as_ref()
                .and_then(|episode| episode.get("seasonNumber").cloned())
        })
        .unwrap_or(Value::Null);
    let has_file = episode
        .as_ref()
        .and_then(|episode| episode.get("hasFile"))
        .cloned()
        .unwrap_or(Value::Bool(false));
    object.insert("episodeId".to_owned(), first_id);
    object.insert("seasonNumber".to_owned(), season);
    object.insert("episodeHasFile".to_owned(), has_file);
    if let Some(episode) = episode {
        object.insert("episode".to_owned(), episode);
    }
    for (from, to) in [("sizeLeft", "sizeleft"), ("timeLeft", "timeleft")] {
        if let Some(value) = object.get(from).cloned() {
            object.insert(to.to_owned(), value);
        }
    }
}

/// v3's media info: the first audio stream's bitrate, channels and
/// codec, every stream's language and every subtitle's, `/`-joined.
fn media_info(object: &mut Map<String, Value>) {
    let streams: Vec<Value> = object["audioStreams"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let first = streams.first().cloned().unwrap_or(Value::Null);
    let joined = |items: &[Value]| {
        items
            .iter()
            .filter_map(|item| item.get("language").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("/")
    };
    let subtitles: Vec<Value> = object
        .get("subtitleStreams")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    object.insert(
        "audioBitrate".to_owned(),
        first.get("bitrate").cloned().unwrap_or(json!(0)),
    );
    object.insert(
        "audioChannels".to_owned(),
        first.get("channels").cloned().unwrap_or(json!(0)),
    );
    object.insert(
        "audioCodec".to_owned(),
        first.get("codec").cloned().unwrap_or(Value::Null),
    );
    object.insert("audioLanguages".to_owned(), json!(joined(&streams)));
    object.insert("audioStreamCount".to_owned(), json!(streams.len()));
    object.insert("subtitles".to_owned(), json!(joined(&subtitles)));
}

/// v3's paged list from a whole one: `page` and `pageSize` from the
/// query (1 and 10, as upstream's defaults), `id` order.
fn paged(list: Value, query: Option<&str>) -> Value {
    let mut page = 1_usize;
    let mut page_size = 10_usize;
    for (key, value) in form_urlencoded::parse(query.unwrap_or_default().as_bytes()) {
        let number = value.parse::<usize>().ok().filter(|number| *number > 0);
        match (key.to_ascii_lowercase().as_str(), number) {
            ("page", Some(number)) => page = number,
            ("pagesize", Some(number)) => page_size = number,
            _ => {}
        }
    }
    let records: Vec<Value> = list.as_array().cloned().unwrap_or_default();
    let total = records.len();
    let start = (page - 1).saturating_mul(page_size);
    let shown: Vec<Value> = records.into_iter().skip(start).take(page_size).collect();
    json!({
        "page": page,
        "pageSize": page_size,
        "sortKey": "id",
        "sortDirection": "ascending",
        "totalRecords": total,
        "records": shown,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_series_anywhere_names_the_one_language_profile() {
        let mut queue =
            json!({"records": [{"series": {"titleSlug": "show", "seriesType": "standard"}}]});
        walk(&mut queue);
        assert_eq!(
            queue["records"][0]["series"]["languageProfileId"], 1,
            "nested in a queue record"
        );
    }

    #[test]
    fn a_release_is_flat_with_its_rejections_as_messages() {
        let mut release = json!({
            "id": 0,
            "release": {"guid": "g", "indexerId": 2, "title": "Show.S01E01"},
            "parsedInfo": {"seasonNumbers": [1], "episodeNumbers": [1], "quality": {"quality": {"id": 1}}},
            "decision": {"approved": false, "rejected": true, "rejections": [{"reason": "x", "message": "Wrong season"}]},
            "history": null,
        });
        walk(&mut release);
        assert_eq!(release["guid"], "g", "the release's fields at the top");
        assert_eq!(release["seasonNumber"], 1, "upstream's first season");
        assert_eq!(
            release["rejections"],
            json!(["Wrong season"]),
            "messages only"
        );
        assert!(release.get("decision").is_none(), "the parts are gone");
    }

    #[test]
    fn a_queue_item_is_its_first_episode() {
        let mut item = json!({
            "episodeIds": [7, 8],
            "trackedDownloadState": "downloading",
            "episodes": [{"id": 7, "seasonNumber": 2, "hasFile": true}],
            "seasons": [{"seasonNumber": 2}],
            "sizeLeft": 10,
            "timeLeft": "00:01:00",
        });
        walk(&mut item);
        assert_eq!(item["episodeId"], 7, "the first episode");
        assert_eq!(item["seasonNumber"], 2, "its season");
        assert_eq!(item["episodeHasFile"], true, "whether it has a file");
        assert_eq!(item["sizeleft"], 10, "v3's spelling");
    }

    #[test]
    fn media_info_names_the_first_audio_stream() {
        let mut info = json!({
            "audioStreams": [{"codec": "AAC", "channels": 2.0, "bitrate": 128, "language": "jpn"},
                             {"codec": "AC3", "channels": 6.0, "language": "eng"}],
            "subtitleStreams": [{"language": "eng"}],
        });
        walk(&mut info);
        assert_eq!(info["audioCodec"], "AAC", "the first stream's codec");
        assert_eq!(info["audioLanguages"], "jpn/eng", "every stream's language");
        assert_eq!(info["audioStreamCount"], 2, "how many streams");
        assert_eq!(info["subtitles"], "eng", "the subtitles' languages");
    }

    #[test]
    fn release_profiles_and_file_edits_read_as_v5() {
        let mut profile = json!({"name": "x", "indexerId": 3});
        request(&Method::PUT, "/releaseprofile/{id}", &mut profile);
        assert_eq!(profile["indexerIds"], json!([3]), "one indexer, as a list");
        let mut edit = json!({"episodeFileIds": [1, 2], "releaseGroup": "GRP", "quality": null});
        request(&Method::PUT, "/episodefile/editor", &mut edit);
        assert_eq!(
            edit,
            json!([{"id": 1, "releaseGroup": "GRP"}, {"id": 2, "releaseGroup": "GRP"}]),
            "a file each, with only what was given"
        );
    }

    #[test]
    fn a_whole_list_is_paged_as_v3_asks() {
        let list = json!([1, 2, 3, 4, 5]);
        let page = paged(list, Some("page=2&pageSize=2"));
        assert_eq!(page["records"], json!([3, 4]), "the second page of two");
        assert_eq!(page["totalRecords"], 5, "out of all");
    }
}
