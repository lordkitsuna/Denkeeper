//! Settings > Tags: every tag with what uses it, and deleting unused ones.
//! Upstream: `frontend/src/Settings/Tags` (`Tag.tsx`, `TagInUse.tsx`,
//! `Details/TagDetailsModalContent.tsx`). Tags are shared by both
//! libraries (D98), so the movies and their profiles count too.

use std::collections::HashMap;

use askama::Template;
use axum::Extension;
use axum::extract::{Path, Query, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use denkeeper_db::library::{self, TagUsage};
use serde::Deserialize;
use serde_json::Value;

use crate::client_info::ClientInfo;
use crate::ui::api_client::ApiCallError;
use crate::ui::auto_tag_pages::{self, AutoTagCard};
use crate::ui::delay_profile_pages::{self, DelayRow};
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::profile_pages::{Library, MOVIES, SHOWS};
use crate::ui::release_profile_pages::{self, ReleaseRow};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

/// One thing a tag is on, linked to its page.
pub struct TagLink {
    pub text: String,
    pub href: String,
}

/// One section of a tag's details: a kind of item and the items.
pub struct TagSection {
    pub title: &'static str,
    pub links: Vec<TagLink>,
}

/// Why the page couldn't be built.
#[derive(Debug, thiserror::Error)]
enum LoadError {
    #[error(transparent)]
    Api(#[from] ApiCallError),
    #[error(transparent)]
    Database(#[from] denkeeper_db::sqlx::Error),
}

/// One tag's card.
pub struct TagCard {
    pub id: i32,
    pub label: String,
    /// Upstream's `TagInUse` labels: "2 series", "1 indexer".
    pub counts: Vec<String>,
    pub sections: Vec<TagSection>,
}

impl TagCard {
    fn in_use(&self) -> bool {
        !self.counts.is_empty()
    }
}

#[derive(Template)]
#[template(path = "settings_tags.html")]
struct TagsPage {
    frame: PageFrame,
    cards: Vec<TagCard>,
    rules: Vec<AutoTagCard>,
    /// The movies' rules (D174).
    movie_rules: Vec<AutoTagCard>,
    music_rules: Vec<AutoTagCard>,
    notice: Option<&'static str>,
}

#[derive(Debug, Deserialize)]
pub struct TagsQuery {
    notice: Option<String>,
}

fn notice(key: Option<&str>) -> Option<&'static str> {
    Some(match key? {
        "deleted" => "Tag deleted.",
        "inuse" => "The tag is in use, so it wasn't deleted.",
        "ruleSaved" => "Auto tag saved.",
        "ruleDeleted" => "Auto tag removed.",
        _ => return None,
    })
}

/// Upstream's `TagInUse`: nothing for none, the plural past one when the
/// kind has one ("series" has none).
fn count_label(count: usize, singular: &str, plural: &str) -> Option<String> {
    match count {
        0 => None,
        1 => Some(format!("1 {singular}")),
        _ => Some(format!("{count} {plural}")),
    }
}

/// Ids and names from a provider list (`/api/v5/indexer` and the like).
async fn names(ui: &UiState, path: &str) -> Result<HashMap<i64, String>, ApiCallError> {
    let items: Vec<Value> = ui.api().get(path).await?;
    Ok(items
        .iter()
        .map(|item| {
            (
                item["id"].as_i64().unwrap_or_default(),
                item["name"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect())
}

/// Links for `ids`, in the order `names` gives (by name), unknown ids last.
fn named_links(ids: &[i32], names: &HashMap<i64, String>, href: &str) -> Vec<TagLink> {
    let mut links: Vec<TagLink> = ids
        .iter()
        .map(|id| TagLink {
            text: names
                .get(&i64::from(*id))
                .cloned()
                .unwrap_or_else(|| format!("#{id}")),
            href: format!("{href}/{id}"),
        })
        .collect();
    links.sort_by_key(|link| link.text.to_lowercase());
    links
}

/// The rules using a tag, by name, each to its library's form.
fn rule_tag_links(ids: &[i32], rules: &HashMap<i32, (String, String)>) -> Vec<TagLink> {
    let mut links: Vec<TagLink> = ids
        .iter()
        .map(|id| match rules.get(id) {
            Some((name, href)) => TagLink {
                text: name.clone(),
                href: href.clone(),
            },
            None => TagLink {
                text: format!("#{id}"),
                href: String::new(),
            },
        })
        .collect();
    links.sort_by_key(|link| link.text.to_lowercase());
    links
}

/// Upstream's `TagDetailsDelayProfile`: the protocol and both delays.
fn delay_links(ids: &[i32], rows: &[DelayRow], library: &Library) -> Vec<TagLink> {
    rows.iter()
        .filter(|row| ids.iter().any(|id| i64::from(*id) == row.id))
        .map(|row| TagLink {
            text: format!(
                "{} · Usenet: {} · Torrent: {}",
                row.protocol, row.usenet_delay, row.torrent_delay
            ),
            href: format!("{}/delay/{}", library.profiles, row.id),
        })
        .collect()
}

/// A release profile is shown by its name, or its terms when unnamed.
fn release_links(ids: &[i32], rows: &[ReleaseRow], library: &Library) -> Vec<TagLink> {
    rows.iter()
        .filter(|row| ids.iter().any(|id| i64::from(*id) == row.id))
        .map(|row| TagLink {
            text: if row.name.is_empty() {
                row.required
                    .iter()
                    .chain(&row.ignored)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            } else {
                row.name.clone()
            },
            href: format!("{}/release/{}", library.profiles, row.id),
        })
        .collect()
}

fn merged(a: &[i32], b: &[i32]) -> Vec<i32> {
    let mut ids: Vec<i32> = a.iter().chain(b).copied().collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// Every tag's card, by label, and every auto tagging rule's.
/// The tags' cards and both libraries' rules: the shows', the movies'.
type Cards = (
    Vec<TagCard>,
    Vec<AutoTagCard>,
    Vec<AutoTagCard>,
    Vec<AutoTagCard>,
);

async fn cards(ui: &UiState) -> Result<Cards, LoadError> {
    let mut usages: Vec<TagUsage> = library::tag_usage(&ui.pool).await?;
    usages.sort_by(|a, b| a.label.cmp(&b.label));
    let base = &ui.url_base;
    let any = |pick: fn(&TagUsage) -> bool| usages.iter().any(pick);

    let series: HashMap<i64, (String, String, String)> = if any(|u| !u.series_ids.is_empty()) {
        let all: Vec<Value> = ui.api().get("/api/v5/series").await?;
        all.iter()
            .map(|series| {
                (
                    series["id"].as_i64().unwrap_or_default(),
                    (
                        series["sortTitle"].as_str().unwrap_or_default().to_owned(),
                        series["title"].as_str().unwrap_or_default().to_owned(),
                        series["titleSlug"].as_str().unwrap_or_default().to_owned(),
                    ),
                )
            })
            .collect()
    } else {
        HashMap::new()
    };
    let movies: HashMap<i32, (String, String, String)> = if any(|u| !u.movie_ids.is_empty()) {
        denkeeper_db::movies::movies(&ui.pool)
            .await?
            .into_iter()
            .map(|movie| (movie.id, (movie.sort_title, movie.title, movie.title_slug)))
            .collect()
    } else {
        HashMap::new()
    };
    let show_delays = if any(|u| !u.delay_profile_ids.is_empty()) {
        delay_profile_pages::delay_rows(ui, &SHOWS).await?
    } else {
        Vec::new()
    };
    let movie_delays = if any(|u| !u.movie_delay_profile_ids.is_empty()) {
        delay_profile_pages::delay_rows(ui, &MOVIES).await?
    } else {
        Vec::new()
    };
    let show_releases = if any(|u| {
        !(u.release_profile_ids.is_empty() && u.excluded_release_profile_ids.is_empty())
    }) {
        release_profile_pages::release_rows(ui, &SHOWS).await?
    } else {
        Vec::new()
    };
    let movie_releases = if any(|u| !u.movie_release_profile_ids.is_empty()) {
        release_profile_pages::release_rows(ui, &MOVIES).await?
    } else {
        Vec::new()
    };
    let connections = names(ui, "/api/v5/connection").await?;
    let import_lists = names(ui, "/api/v5/importlist").await?;
    let indexers = names(ui, "/api/v5/indexer").await?;
    let download_clients = names(ui, "/api/v5/downloadclient").await?;
    let labels = usages
        .iter()
        .map(|usage| (i64::from(usage.id), usage.label.clone()))
        .collect();
    let rules = auto_tag_pages::auto_tag_cards(ui, &labels, &auto_tag_pages::SHOWS).await?;
    let movie_rules = auto_tag_pages::auto_tag_cards(ui, &labels, &auto_tag_pages::MOVIES).await?;
    let music_rules = auto_tag_pages::auto_tag_cards(ui, &labels, &auto_tag_pages::MUSIC).await?;
    // A rule's name and form, whichever library it's in.
    let rule_links: HashMap<i32, (String, String)> = rules
        .iter()
        .chain(&movie_rules)
        .chain(&music_rules)
        .filter_map(|rule| {
            Some((
                i32::try_from(rule.id).ok()?,
                (rule.name.clone(), format!("{base}{}", rule.href)),
            ))
        })
        .collect();

    let mut cards = Vec::with_capacity(usages.len());
    for usage in usages {
        let release_ids = merged(
            &usage.release_profile_ids,
            &usage.excluded_release_profile_ids,
        );
        let mut series_links: Vec<(String, TagLink)> = usage
            .series_ids
            .iter()
            .filter_map(|id| series.get(&i64::from(*id)))
            .map(|(sort, title, slug)| {
                (
                    sort.clone(),
                    TagLink {
                        text: title.clone(),
                        href: format!("{base}/series/{slug}"),
                    },
                )
            })
            .collect();
        series_links.sort_by(|a, b| a.0.cmp(&b.0));
        let mut movie_links: Vec<(String, TagLink)> = usage
            .movie_ids
            .iter()
            .filter_map(|id| movies.get(id))
            .map(|(sort, title, slug)| {
                (
                    sort.clone(),
                    TagLink {
                        text: title.clone(),
                        href: format!("{base}/movies/{slug}"),
                    },
                )
            })
            .collect();
        movie_links.sort_by(|a, b| a.0.cmp(&b.0));
        let delay_count = usage.delay_profile_ids.len() + usage.movie_delay_profile_ids.len();
        let release_count = release_ids.len() + usage.movie_release_profile_ids.len();
        let counts = [
            count_label(usage.series_ids.len(), "series", "series"),
            count_label(usage.movie_ids.len(), "movie", "movies"),
            count_label(delay_count, "delay profile", "delay profiles"),
            count_label(
                usage.import_list_ids.len() + usage.movie_import_list_ids.len(),
                "import list",
                "import lists",
            ),
            count_label(usage.connection_ids.len(), "connection", "connections"),
            count_label(release_count, "release profile", "release profiles"),
            count_label(usage.indexer_ids.len(), "indexer", "indexers"),
            count_label(
                usage.download_client_ids.len(),
                "download client",
                "download clients",
            ),
            count_label(usage.auto_tag_ids.len(), "auto tagging", "auto tagging"),
        ]
        .into_iter()
        .flatten()
        .collect();
        let mut delays = delay_links(&usage.delay_profile_ids, &show_delays, &SHOWS);
        delays.extend(delay_links(
            &usage.movie_delay_profile_ids,
            &movie_delays,
            &MOVIES,
        ));
        let mut releases = release_links(&release_ids, &show_releases, &SHOWS);
        releases.extend(release_links(
            &usage.movie_release_profile_ids,
            &movie_releases,
            &MOVIES,
        ));
        for link in delays.iter_mut().chain(releases.iter_mut()) {
            link.href = format!("{base}{}", link.href);
        }
        let sections = [
            ("Series", series_links.into_iter().map(|(_, l)| l).collect()),
            ("Movies", movie_links.into_iter().map(|(_, l)| l).collect()),
            ("Delay Profiles", delays),
            (
                "Connections",
                named_links(
                    &usage.connection_ids,
                    &connections,
                    &format!("{base}/settings/connect"),
                ),
            ),
            (
                "Import Lists",
                named_links(
                    &usage.import_list_ids,
                    &import_lists,
                    &format!("{base}/settings/importlists"),
                ),
            ),
            ("Release Profiles", releases),
            (
                "Indexers",
                named_links(
                    &usage.indexer_ids,
                    &indexers,
                    &format!("{base}/settings/indexers"),
                ),
            ),
            (
                "Download Clients",
                named_links(
                    &usage.download_client_ids,
                    &download_clients,
                    &format!("{base}/settings/downloadclients"),
                ),
            ),
            (
                "Auto Tagging",
                rule_tag_links(&usage.auto_tag_ids, &rule_links),
            ),
        ]
        .into_iter()
        .filter(|(_, links): &(_, Vec<TagLink>)| !links.is_empty())
        .map(|(title, links)| TagSection { title, links })
        .collect();
        cards.push(TagCard {
            id: usage.id,
            label: usage.label,
            counts,
            sections,
        });
    }
    Ok((cards, rules, movie_rules, music_rules))
}

/// `GET /settings/tags`.
pub async fn page(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<TagsQuery>,
) -> Response {
    match cards(&ui).await {
        Ok((cards, rules, movie_rules, music_rules)) => page_frame::render(
            &TagsPage {
                frame: PageFrame::new(&ui, &viewer, "Tags", "/settings/tags"),
                cards,
                rules,
                movie_rules,
                music_rules,
                notice: notice(query.notice.as_deref()),
            },
            StatusCode::OK,
        ),
        Err(error) => page_frame::server_error(&error),
    }
}

/// `POST /settings/tags/{id}/delete`: upstream deletes only unused tags;
/// the API answers 409 for one in use.
pub async fn delete(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    let outcome = match ui
        .api()
        .send(
            Method::DELETE,
            &format!("/api/v5/tag/{id}"),
            None,
            Some(&client),
        )
        .await
    {
        Ok(_) | Err(ApiCallError::NotFound) => "deleted",
        Err(ApiCallError::Refused {
            status: StatusCode::CONFLICT,
            ..
        }) => "inuse",
        Err(error) => return page_frame::server_error(&error),
    };
    Redirect::to(&format!("{}/settings/tags?notice={outcome}", ui.url_base)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_read_as_upstreams_labels() {
        assert_eq!(count_label(0, "indexer", "indexers"), None);
        assert_eq!(count_label(1, "indexer", "indexers").unwrap(), "1 indexer");
        assert_eq!(count_label(3, "series", "series").unwrap(), "3 series");
        assert_eq!(merged(&[3, 1], &[1, 2]), vec![1, 2, 3]);
    }
}
