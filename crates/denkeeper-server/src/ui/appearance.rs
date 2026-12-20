//! The UI settings' style options in use (D125): theme, header colour and
//! colour-impaired mode, as `data-*` attributes on each page's `<html>`,
//! the ones upstream's `ApplyTheme` sets. The stylesheet does the rest.

use denkeeper_api::UiSettingsResource;
use denkeeper_db::client_settings;
use denkeeper_db::sqlx::PgPool;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Appearance {
    /// `data-theme`: `auto` (the browser's choice, upstream's default),
    /// `light` or `dark`.
    pub theme: &'static str,
    /// `data-header-color="gradient"`; upstream's other choice, `fullColor`
    /// (its default), sets nothing.
    pub header_gradient: bool,
    /// `data-color-impaired`.
    pub color_impaired: bool,
}

impl Default for Appearance {
    fn default() -> Self {
        Self::from_settings(&UiSettingsResource::default())
    }
}

impl Appearance {
    /// Unknown themes are Auto, as upstream offers no others.
    pub fn from_settings(settings: &UiSettingsResource) -> Self {
        let theme = match settings.theme.as_deref() {
            Some("light") => "light",
            Some("dark") => "dark",
            _ => "auto",
        };
        Self {
            theme,
            header_gradient: settings.header_color.as_deref() == Some("gradient"),
            color_impaired: settings.enable_color_impaired_mode,
        }
    }

    /// The stored settings' style. A failed or unreadable read gives
    /// upstream's defaults, logged: the page still renders.
    pub async fn read(pool: &PgPool) -> Self {
        let stored = match client_settings::ui_settings(pool).await {
            Ok(stored) => stored,
            Err(error) => {
                tracing::warn!(%error, "reading the UI settings failed; default style used");
                return Self::default();
            }
        };
        match denkeeper_api::case_insensitive::from_value::<UiSettingsResource>(stored) {
            Ok(settings) => Self::from_settings(&settings),
            Err(error) => {
                tracing::warn!(%error, "UI settings unreadable; default style used");
                Self::default()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upstreams_defaults_are_auto_and_full_colour() {
        assert_eq!(
            Appearance::default(),
            Appearance {
                theme: "auto",
                header_gradient: false,
                color_impaired: false,
            }
        );
    }

    #[test]
    fn the_style_follows_the_settings() {
        let settings = UiSettingsResource {
            theme: Some("light".to_owned()),
            header_color: Some("gradient".to_owned()),
            enable_color_impaired_mode: true,
            ..UiSettingsResource::default()
        };
        assert_eq!(
            Appearance::from_settings(&settings),
            Appearance {
                theme: "light",
                header_gradient: true,
                color_impaired: true,
            }
        );
        let odd = UiSettingsResource {
            theme: Some("\"><script>".to_owned()),
            ..UiSettingsResource::default()
        };
        assert_eq!(Appearance::from_settings(&odd).theme, "auto");
    }
}
