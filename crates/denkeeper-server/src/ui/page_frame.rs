//! [`PageFrame`]: what every page's layout shows (header, sidebar), and
//! turning a rendered template into a response.

use askama::Template;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

use crate::ui::appearance::Appearance;
use crate::ui::assets;
use crate::ui::sidebar_activity::SidebarActivity;
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

/// Rows on a page of the UI's paged lists.
pub const PAGE_SIZE: i32 = 50;

/// A sidebar section, as upstream's `PageSidebar` (paths without the URL
/// base).
struct NavSection {
    title: &'static str,
    path: &'static str,
    children: &'static [(&'static str, &'static str)],
}

const NAV: &[NavSection] = &[
    NavSection {
        title: "Series",
        path: "/series",
        children: &[("Add New", "/add/new"), ("Library Import", "/add/import")],
    },
    NavSection {
        title: "Movies",
        path: "/movies",
        children: &[
            ("Add New", "/movies/add"),
            ("Manual Import", "/movies/import"),
            ("Collections", "/movies/collections"),
            ("Discover", "/movies/discover"),
        ],
    },
    NavSection {
        title: "Music",
        path: "/music",
        children: &[
            ("Add New", "/music/add"),
            ("Library Import", "/music/libraryimport"),
            ("Manual Import", "/music/import"),
        ],
    },
    NavSection {
        title: "Calendar",
        path: "/calendar",
        children: &[],
    },
    NavSection {
        title: "Activity",
        path: "/activity/queue",
        children: &[
            ("Queue", "/activity/queue"),
            ("History", "/activity/history"),
            ("Blocklist", "/activity/blocklist"),
            ("Cleanup", "/activity/cleanup"),
        ],
    },
    NavSection {
        title: "Wanted",
        path: "/wanted/missing",
        children: &[
            ("Missing", "/wanted/missing"),
            ("Cutoff Unmet", "/wanted/cutoffunmet"),
            ("Manual Import", "/wanted/import"),
        ],
    },
    NavSection {
        title: "Settings",
        path: "/settings",
        children: &[
            ("Media Management", "/settings/mediamanagement"),
            ("Profiles", "/settings/profiles"),
            ("Quality", "/settings/quality"),
            ("Custom Formats", "/settings/customformats"),
            ("Indexers", "/settings/indexers"),
            ("Download Clients", "/settings/downloadclients"),
            ("Import Lists", "/settings/importlists"),
            ("Connect", "/settings/connect"),
            ("Metadata", "/settings/metadata"),
            ("Tags", "/settings/tags"),
            ("General", "/settings/general"),
            ("UI", "/settings/ui"),
            ("Import", "/settings/import"),
        ],
    },
    NavSection {
        title: "System",
        path: "/system/status",
        children: &[
            ("Status", "/system/status"),
            ("Tasks", "/system/tasks"),
            ("Backup", "/system/backup"),
            ("Library Reset", "/system/libraryreset"),
            ("Recycle Bin", "/system/recyclebin"),
            ("Events", "/system/events"),
            ("Dry Run", "/system/dryrun"),
            ("Log Files", "/system/logs/files"),
        ],
    },
];

/// Every sidebar path, with its title: the pages that exist or will.
pub fn nav_pages() -> impl Iterator<Item = (&'static str, &'static str)> {
    NAV.iter().flat_map(|section| {
        std::iter::once((section.title, section.path)).chain(section.children.iter().copied())
    })
}

#[derive(Debug, Clone)]
pub struct NavEntry {
    pub title: &'static str,
    pub path: &'static str,
    pub active: bool,
    pub children: Vec<NavEntry>,
}

#[derive(Debug, Clone)]
pub struct PageFrame {
    pub title: String,
    /// The URL base, prefixed to every link.
    pub base: String,
    pub css: String,
    pub js: String,
    pub logo: String,
    pub nav: Vec<NavEntry>,
    /// The header search box's text.
    pub search: String,
    /// Shown with a sign-out button; `None` when signed in without an
    /// account (external, or a local address).
    pub username: Option<String>,
    pub appearance: Appearance,
    /// While dry run mode is on (D178): what the kernel does about it,
    /// for the banner over every page.
    pub dry_run: Option<String>,
    /// The running commands at the foot of the sidebar (D219).
    pub activity: SidebarActivity,
    /// A settings category's tabs, one per library (D269); empty
    /// elsewhere.
    pub tabs: Vec<LibraryTab>,
}

/// One tab of a settings category.
#[derive(Debug, Clone)]
pub struct LibraryTab {
    pub label: &'static str,
    /// With the URL base.
    pub href: String,
    pub active: bool,
}

/// The settings categories with a page per library, shown as tabs of
/// one sidebar entry (D269).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTabs {
    MediaManagement,
    Profiles,
    Quality,
    CustomFormats,
    ImportLists,
}

/// The tab a library's page is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    /// Media Management's settings every library shares.
    All,
    Series,
    Movies,
    Music,
}

impl Tab {
    /// A library's tab.
    #[must_use]
    pub fn of(library: denkeeper_profiles::Library) -> Self {
        match library {
            denkeeper_profiles::Library::Series => Self::Series,
            denkeeper_profiles::Library::Movies => Self::Movies,
            denkeeper_profiles::Library::Music => Self::Music,
        }
    }
}

impl SettingsTabs {
    /// Each tab's label and page, in order.
    fn tabs(self) -> &'static [(Tab, &'static str, &'static str)] {
        match self {
            Self::MediaManagement => &[
                (Tab::All, "All", "/settings/mediamanagement"),
                (Tab::Series, "Series", "/settings/mediamanagement/series"),
                (Tab::Movies, "Movies", "/settings/movies"),
                (Tab::Music, "Music", "/settings/music"),
            ],
            Self::Profiles => &[
                (Tab::Series, "Series", "/settings/profiles"),
                (Tab::Movies, "Movies", "/settings/movies/profiles"),
                (Tab::Music, "Music", "/settings/music/profiles"),
            ],
            Self::Quality => &[
                (Tab::Series, "Series", "/settings/quality"),
                (Tab::Movies, "Movies", "/settings/movies/quality"),
                (Tab::Music, "Music", "/settings/music/quality"),
            ],
            Self::CustomFormats => &[
                (Tab::Series, "Series", "/settings/customformats"),
                (Tab::Movies, "Movies", "/settings/movies/customformats"),
                (Tab::Music, "Music", "/settings/music/customformats"),
            ],
            Self::ImportLists => &[
                (Tab::Series, "Series", "/settings/importlists"),
                (Tab::Movies, "Movies", "/settings/movies/importlists"),
                (Tab::Music, "Music", "/settings/music/importlists"),
            ],
        }
    }
}

/// The sidebar entry a settings page is under (D269): a movie or music
/// page of a category is the category's (`/settings/movies/profiles` is
/// Profiles'); root folders, naming and options are Media Management's, the
/// movies' metadata and the music's tags Metadata's.
fn sidebar_path(path: &str) -> String {
    let Some(rest) = path
        .strip_prefix("/settings/movies")
        .or_else(|| path.strip_prefix("/settings/music"))
    else {
        return path.to_owned();
    };
    let first = rest
        .trim_start_matches('/')
        .split('/')
        .next()
        .unwrap_or_default();
    match first {
        "" | "rootfolder" | "naming" | "options" => "/settings/mediamanagement".to_owned(),
        "metadata" | "tags" => "/settings/metadata".to_owned(),
        _ => format!("/settings{rest}"),
    }
}

impl PageFrame {
    /// The frame for a page titled `title` at `path` (without the URL base).
    pub fn new(ui: &UiState, viewer: &Viewer, title: &str, path: &str) -> Self {
        let path = sidebar_path(path);
        let path = path.as_str();
        let mut nav = Vec::with_capacity(NAV.len());
        for section in NAV {
            let children: Vec<NavEntry> = section
                .children
                .iter()
                .map(|(title, child)| NavEntry {
                    title,
                    path: child,
                    // A settings page's own pages (a profile's form) are
                    // under its entry.
                    active: *child == path
                        || (child.starts_with("/settings/")
                            && path
                                .strip_prefix(*child)
                                .is_some_and(|rest| rest.starts_with('/'))),
                    children: Vec::new(),
                })
                .collect();
            let active = section.path == path
                || children.iter().any(|child| child.active)
                || (section.path == "/series" && path.starts_with("/series"))
                || (section.path == "/movies" && path.starts_with("/movies/"))
                || (section.path == "/music" && path.starts_with("/music/"));
            nav.push(NavEntry {
                title: section.title,
                path: section.path,
                active,
                children,
            });
        }
        Self {
            title: title.to_owned(),
            base: ui.url_base.to_string(),
            css: assets::asset_url(&ui.url_base, "denkeeper.css"),
            js: assets::asset_url(&ui.url_base, "denkeeper.js"),
            logo: assets::asset_url(&ui.url_base, "logo.svg"),
            nav,
            search: String::new(),
            username: viewer.username.clone(),
            appearance: viewer.appearance,
            dry_run: crate::dry_run::enforcement().map(crate::dry_run::Enforcement::describe),
            activity: SidebarActivity::new(&ui.url_base, &viewer.activity),
            tabs: Vec::new(),
        }
    }

    /// With `category`'s tabs, `active` the page's own.
    #[must_use]
    pub fn with_tabs(mut self, category: SettingsTabs, active: Tab) -> Self {
        self.tabs = category
            .tabs()
            .iter()
            .map(|(tab, label, page)| LibraryTab {
                label,
                href: format!("{}{page}", self.base),
                active: *tab == active,
            })
            .collect();
        self
    }
}

/// Upstream's frontend loads images from TMDB later (posters); scripts and
/// styles only from here. Inline `style` attributes carry bar widths.
const CONTENT_SECURITY_POLICY: &str = "default-src 'self'; img-src 'self' data: https://image.tmdb.org; \
     style-src 'self'; style-src-attr 'unsafe-inline'; script-src 'self'; \
     frame-ancestors 'none'; form-action 'self'; base-uri 'none'";

/// A rendered page with `status`, never cached, framed by nobody.
pub fn render(template: &impl Template, status: StatusCode) -> Response {
    match template.render() {
        Ok(html) => {
            let mut response = (status, html).into_response();
            let headers = response.headers_mut();
            headers.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/html; charset=utf-8"),
            );
            headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            headers.insert(
                header::CONTENT_SECURITY_POLICY,
                HeaderValue::from_static(CONTENT_SECURITY_POLICY),
            );
            headers.insert(
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            );
            headers.insert(
                header::REFERRER_POLICY,
                HeaderValue::from_static("same-origin"),
            );
            response
        }
        Err(error) => {
            tracing::error!(%error, "rendering a page failed");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

/// A failed page: logged, shown as a bare 500.
pub fn server_error(error: &dyn std::fmt::Display) -> Response {
    tracing::error!(%error, "a page failed");
    StatusCode::INTERNAL_SERVER_ERROR.into_response()
}
