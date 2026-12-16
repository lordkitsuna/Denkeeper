//! [`LanguageResource`]: upstream's v5 language listing entry.

use denkeeper_parser::language::Language;
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LanguageResource {
    pub id: i32,
    pub name: String,
    pub name_lower: String,
}

impl From<Language> for LanguageResource {
    fn from(language: Language) -> Self {
        Self {
            id: language.id,
            name: language.name.to_owned(),
            name_lower: language.name.to_lowercase(),
        }
    }
}
