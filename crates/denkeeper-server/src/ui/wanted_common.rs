//! What the episodes', movies' and albums' Wanted pages share (D200): the
//! lists' query, their API read, the paging, sorting, filter and
//! selection links, the tabs between the libraries, and the row search and
//! Search/(Un)monitor Selected forms. Each library's module keeps its
//! columns and rows, and names its paths, words and API calls in a
//! [`WantedKind`]; `wanted_base.html` is the page its template extends.

use axum::body::Bytes;
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::client_info::ClientInfo;
use crate::ui::activity_pages::{Pager, SortHeader, sort_headers};
use crate::ui::delay_profile_pages::{field, posted};
use crate::ui::movie_wanted_pages;
use crate::ui::music_wanted_pages;
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;
use crate::ui::wanted_pages;

const PAGE_SIZE: i32 = 50;

/// One of a library's two Wanted lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WantedList {
    Missing,
    CutoffUnmet,
}

impl WantedList {
    /// The list's name in the API's path: `wanted/missing` or `wanted/cutoff`.
    fn api_name(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::CutoffUnmet => "cutoff",
        }
    }
}

/// What a list's "Search All" command carries besides its name.
pub(crate) enum SearchAll {
    /// The list's monitored filter, as Sonarr and Radarr send it.
    WithMonitoredFilter,
    /// Nothing: Lidarr's searches the monitored albums.
    MonitoredOnly,
}

/// A library's Wanted pages: where they live, what they call their items
/// and which API calls they make.
pub(crate) struct WantedKind {
    /// The pages' root: the lists, `/search` and `/selected` sit under it.
    pub(crate) root: &'static str,
    pub(crate) missing_path: &'static str,
    pub(crate) cutoff_path: &'static str,
    /// The tab's label among the libraries.
    pub(crate) tab: &'static str,
    /// The frame's titles of the missing and the cutoff unmet lists.
    pub(crate) missing_title: &'static str,
    pub(crate) cutoff_title: &'static str,
    /// The items, plural, in the page's sentences (`episodes`).
    pub(crate) items: &'static str,
    /// The Manual Import page the missing list links to.
    pub(crate) import_path: &'static str,
    /// The note above the unmonitored list.
    pub(crate) unmonitored_note: &'static str,
    /// The notices the pages show: (the redirect's `notice`, its text).
    pub(crate) notices: &'static [(&'static str, &'static str)],
    /// The API's wanted lists, `missing` and `cutoff` under it.
    pub(crate) wanted_api: &'static str,
    /// Asked of the API's lists between the filter and the sort
    /// (`&includeArtist=true`), or empty.
    pub(crate) list_include: &'static str,
    /// The API's command endpoint.
    pub(crate) command_api: &'static str,
    /// The API endpoint that (un)monitors the checked items with
    /// `{ids_key: [...], "monitored": bool}`.
    pub(crate) monitor_api: &'static str,
    /// The search form's field naming one item (`episodeId`).
    pub(crate) id_field: &'static str,
    /// The commands' and the monitor call's list of ids (`episodeIds`).
    pub(crate) ids_key: &'static str,
    /// The commands searching one or more items, every missing one and
    /// every one below its cutoff; each is also its redirect's notice.
    pub(crate) search_items: &'static str,
    pub(crate) search_missing: &'static str,
    pub(crate) search_cutoff: &'static str,
    pub(crate) search_all: SearchAll,
}

impl WantedKind {
    /// The list's page, below the URL base.
    pub(crate) fn path(&self, list: WantedList) -> &'static str {
        match list {
            WantedList::Missing => self.missing_path,
            WantedList::CutoffUnmet => self.cutoff_path,
        }
    }

    fn title(&self, list: WantedList) -> &'static str {
        match list {
            WantedList::Missing => self.missing_title,
            WantedList::CutoffUnmet => self.cutoff_title,
        }
    }

    fn notice(&self, key: &str) -> Option<&'static str> {
        self.notices
            .iter()
            .find(|(notice, _)| *notice == key)
            .map(|(_, text)| *text)
    }
}

/// A Wanted list's query string, the same in every library.
#[derive(Debug, Deserialize)]
pub struct WantedQuery {
    page: Option<i32>,
    /// `false` lists the unmonitored ones, as upstream's filter.
    monitored: Option<bool>,
    notice: Option<String>,
    /// A sort key of the list's columns; the library's default otherwise.
    sort: Option<String>,
    /// `asc` for ascending; newest first by default.
    dir: Option<String>,
    select: Option<String>,
}

/// A page of a list as the API returns it.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PagedRecords {
    page: i32,
    total_records: i32,
    pub(crate) records: Vec<Value>,
}

/// A tab to the same list of one library.
pub(crate) struct WantedTab {
    pub(crate) label: &'static str,
    pub(crate) path: &'static str,
    /// The page's own library.
    pub(crate) current: bool,
}

/// What `wanted_base.html` shows alike for every library.
pub(crate) struct WantedView {
    pub(crate) kind: &'static WantedKind,
    pub(crate) cutoff: bool,
    pub(crate) monitored: bool,
    pub(crate) notice: Option<&'static str>,
    pub(crate) pager: Pager,
    /// Sortable column headers (D120).
    pub(crate) headers: Vec<SortHeader>,
    pub(crate) select: bool,
    pub(crate) select_href: String,
    /// The list with its options, for forms that come back to it.
    pub(crate) back: String,
    pub(crate) monitored_href: String,
    /// This list's path, for the forms' `from`.
    pub(crate) path: &'static str,
    pub(crate) tabs: Vec<WantedTab>,
}

/// A list's request: the query settled against the library's columns.
pub(crate) struct WantedRequest<'a> {
    kind: &'static WantedKind,
    list: WantedList,
    query: &'a WantedQuery,
    columns: &'a [(&'static str, &'static str, &'static str)],
    page: i32,
    monitored: bool,
    /// One of `columns`' sort keys.
    sort: &'a str,
    descending: bool,
}

impl<'a> WantedRequest<'a> {
    /// `columns` are (label, sort key, class); a `sort` that isn't one of
    /// their keys falls back to `default_sort`.
    pub(crate) fn new(
        kind: &'static WantedKind,
        list: WantedList,
        query: &'a WantedQuery,
        columns: &'a [(&'static str, &'static str, &'static str)],
        default_sort: &'static str,
    ) -> Self {
        let sort = query
            .sort
            .as_deref()
            .filter(|key| {
                columns
                    .iter()
                    .any(|(_, sort, _)| !sort.is_empty() && sort == key)
            })
            .unwrap_or(default_sort);
        Self {
            kind,
            list,
            query,
            columns,
            page: query.page.unwrap_or(1).max(1),
            monitored: query.monitored.unwrap_or(true),
            sort,
            descending: query.dir.as_deref() != Some("asc"),
        }
    }

    /// The list's page from the API, or the error page when it fails.
    pub(crate) async fn fetch(&self, ui: &UiState) -> Result<PagedRecords, Response> {
        let path = format!(
            "{}/{}?page={}&pageSize={PAGE_SIZE}&monitored={}{}&sortKey={}&sortDirection={}",
            self.kind.wanted_api,
            self.list.api_name(),
            self.page,
            self.monitored,
            self.kind.list_include,
            self.sort,
            if self.descending {
                "descending"
            } else {
                "ascending"
            }
        );
        ui.api()
            .get(&path)
            .await
            .map_err(|error| page_frame::server_error(&error))
    }

    /// The page's frame; the nav's Wanted entries are the episodes' lists.
    pub(crate) fn frame(&self, ui: &UiState, viewer: &Viewer) -> PageFrame {
        PageFrame::new(
            ui,
            viewer,
            self.kind.title(self.list),
            wanted_pages::EPISODES.path(self.list),
        )
    }

    /// The page's shared part: the list's links with its options, and the
    /// notice the query names.
    pub(crate) fn view(&self, ui: &UiState, paged: &PagedRecords) -> WantedView {
        let here = format!("{}{}", ui.url_base, self.kind.path(self.list));
        let link = |key: &str, descending: bool, monitored: bool| {
            format!(
                "{here}?monitored={monitored}&sort={key}&dir={}",
                if descending { "desc" } else { "asc" }
            )
        };
        let monitored = self.monitored;
        let list_here = link(self.sort, self.descending, monitored);
        let select = self.query.select.is_some();
        WantedView {
            kind: self.kind,
            pager: Pager::new(
                paged.page,
                paged.total_records,
                format!("{list_here}&page="),
            ),
            headers: sort_headers(
                self.columns,
                self.sort,
                self.descending,
                |key, descending| link(key, descending, monitored),
            ),
            select,
            select_href: if select {
                list_here.clone()
            } else {
                format!("{list_here}&select=1")
            },
            monitored_href: link(self.sort, self.descending, !monitored),
            back: list_here,
            cutoff: self.list == WantedList::CutoffUnmet,
            monitored,
            notice: self
                .query
                .notice
                .as_deref()
                .and_then(|key| self.kind.notice(key)),
            path: self.kind.path(self.list),
            tabs: tabs(self.kind, self.list),
        }
    }
}

/// The same list of each library, the page's own marked.
fn tabs(current: &WantedKind, list: WantedList) -> Vec<WantedTab> {
    [
        &wanted_pages::EPISODES,
        &movie_wanted_pages::MOVIES,
        &music_wanted_pages::MUSIC,
    ]
    .into_iter()
    .map(|kind| WantedTab {
        label: kind.tab,
        path: kind.path(list),
        current: kind.root == current.root,
    })
    .collect()
}

/// A row's search (`id`) or a list's "Search All" (`from` names the list,
/// the missing one unless it is the cutoff unmet one); back to that list
/// with the command's name as the notice.
pub(crate) async fn search(
    ui: &UiState,
    client: &ClientInfo,
    kind: &WantedKind,
    id: Option<i32>,
    from: &str,
    monitored: Option<bool>,
) -> Response {
    let back = if from == kind.cutoff_path {
        WantedList::CutoffUnmet
    } else {
        WantedList::Missing
    };
    let monitored = monitored.unwrap_or(true);
    let name = match (id, back) {
        (Some(_), _) => kind.search_items,
        (None, WantedList::Missing) => kind.search_missing,
        (None, WantedList::CutoffUnmet) => kind.search_cutoff,
    };
    let body = match (id, &kind.search_all) {
        (Some(id), _) => json!({"name": name, (kind.ids_key): [id]}),
        (None, SearchAll::WithMonitoredFilter) => json!({"name": name, "monitored": monitored}),
        (None, SearchAll::MonitoredOnly) => json!({"name": name}),
    };
    match ui
        .api()
        .send(Method::POST, kind.command_api, Some(&body), Some(client))
        .await
    {
        Ok(_) => Redirect::to(&format!(
            "{}{}?monitored={monitored}&notice={name}",
            ui.url_base,
            kind.path(back),
        ))
        .into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, error.summary()).into_response(),
    }
}

/// Upstream's Search Selected and (Un)monitor Selected over the checked
/// `ids`, as the library's search command or its monitor call; back to the
/// list in `back` (the missing one unless `back` is one of the lists).
pub(crate) async fn selected(
    ui: &UiState,
    client: &ClientInfo,
    kind: &WantedKind,
    body: &Bytes,
) -> Response {
    let posted = posted(body);
    let lists = [kind.missing_path, kind.cutoff_path].map(|path| format!("{}{path}", ui.url_base));
    let back = field(&posted, "back")
        .filter(|back| {
            lists.iter().any(|list| {
                back.strip_prefix(list.as_str())
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('?'))
            })
        })
        .unwrap_or(&lists[0]);
    let joiner = if back.contains('?') { '&' } else { '?' };
    let ids: Vec<i32> = posted
        .iter()
        .filter(|(key, _)| key == "ids")
        .filter_map(|(_, value)| value.parse().ok())
        .collect();
    if ids.is_empty() {
        return Redirect::to(&format!("{back}{joiner}notice=noneSelected")).into_response();
    }
    let (method, path, body, notice) = match field(&posted, "action") {
        Some("search") => (
            Method::POST,
            kind.command_api,
            json!({"name": kind.search_items, (kind.ids_key): ids}),
            "searchSelected",
        ),
        Some(action @ ("monitor" | "unmonitor")) => (
            Method::PUT,
            kind.monitor_api,
            json!({(kind.ids_key): ids, "monitored": action == "monitor"}),
            if action == "monitor" {
                "monitored"
            } else {
                "unmonitored"
            },
        ),
        _ => return (StatusCode::BAD_REQUEST, "Unknown action").into_response(),
    };
    match ui.api().send(method, path, Some(&body), Some(client)).await {
        Ok(_) => Redirect::to(&format!("{back}{joiner}notice={notice}")).into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, error.summary()).into_response(),
    }
}
