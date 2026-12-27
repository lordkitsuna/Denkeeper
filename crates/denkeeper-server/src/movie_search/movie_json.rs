//! Radarr's JSON for a movie quality (`QualityModel`) and for languages,
//! shared by the API's resources and the `ManualImport` command's files,
//! and a sent quality laid over a parsed one.

use denkeeper_parser::movie_language::MovieLanguage;
use denkeeper_parser::movie_quality_parser::MovieQualityModel;
use serde_json::{Value, json};

/// The user's quality in place of the parsed one: a known quality id and
/// the revision's numbers, where given.
pub fn overridden_quality(quality: &mut MovieQualityModel, given: &Value) {
    if let Some(found) = given["quality"]["id"]
        .as_i64()
        .and_then(|id| i32::try_from(id).ok())
        .and_then(denkeeper_parser::movie_quality::MovieQuality::find_by_id)
    {
        quality.quality = found;
    }
    let revision = &given["revision"];
    let number = |key: &str| revision[key].as_i64().and_then(|n| i32::try_from(n).ok());
    if let Some(version) = number("version") {
        quality.revision.version = version;
    }
    if let Some(real) = number("real") {
        quality.revision.real = real;
    }
    if let Some(repack) = revision["isRepack"].as_bool() {
        quality.revision.is_repack = repack;
    }
}

/// Radarr's `QualityModel`: `{quality, revision: {version, real, isRepack}}`.
pub fn quality_json(quality: &MovieQualityModel) -> Value {
    json!({
        "quality": serde_json::to_value(quality.quality).unwrap_or(Value::Null),
        "revision": {
            "version": quality.revision.version,
            "real": quality.revision.real,
            "isRepack": quality.revision.is_repack,
        },
    })
}

/// Radarr language ids as `{id, name}`.
pub fn languages_json(ids: &[i32]) -> Vec<Value> {
    ids.iter()
        .map(|id| {
            let language = MovieLanguage::by_id(*id).unwrap_or(MovieLanguage::UNKNOWN);
            json!({ "id": language.id, "name": language.name })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use denkeeper_parser::movie_quality::MovieQuality;
    use denkeeper_parser::movie_quality_parser::parse_movie_quality;

    #[test]
    fn qualities_read_as_radarrs_model() {
        let quality = parse_movie_quality("Movie.2020.1080p.BluRay.REAL.x264-GRP");
        let value = quality_json(&quality);
        assert_eq!(value["quality"]["id"], MovieQuality::BLURAY_1080P.id);
        assert_eq!(value["revision"]["real"], 1);
        assert_eq!(value["revision"]["isRepack"], false);
    }
}
