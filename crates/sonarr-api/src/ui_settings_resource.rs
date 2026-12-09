//! [`UiSettingsResource`]: upstream's v5 UI options, with upstream's
//! defaults for anything not sent or stored.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UiSettingsResource {
    pub id: i32,
    /// 0 is Sunday.
    pub first_day_of_week: i32,
    pub calendar_week_column_header: Option<String>,
    pub short_date_format: Option<String>,
    pub long_date_format: Option<String>,
    pub time_format: Option<String>,
    pub time_zone: Option<String>,
    pub show_relative_dates: bool,
    pub enable_color_impaired_mode: bool,
    /// `gradient` or `fullColor`.
    pub header_color: Option<String>,
    pub theme: Option<String>,
    /// A `Language` id.
    pub ui_language: i32,
}

impl Default for UiSettingsResource {
    /// Upstream's `ConfigService` defaults (the first day of the week by
    /// the invariant culture: Sunday).
    fn default() -> Self {
        Self {
            id: 1,
            first_day_of_week: 0,
            calendar_week_column_header: Some("ddd M/D".to_owned()),
            short_date_format: Some("MMM D YYYY".to_owned()),
            long_date_format: Some("dddd, MMMM D YYYY".to_owned()),
            time_format: Some("h(:mm)a".to_owned()),
            time_zone: Some(String::new()),
            show_relative_dates: true,
            enable_color_impaired_mode: false,
            header_color: Some("fullColor".to_owned()),
            theme: Some("auto".to_owned()),
            ui_language: 1,
        }
    }
}
