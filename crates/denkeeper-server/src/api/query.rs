//! Query strings read as ASP.NET Core binds them: parameter names ignore case,
//! and a list is the parameter repeated (`episodeIds=1&episodeIds=2`).

use denkeeper_api::PagingResource;

use crate::api::api_error::ApiError;

/// The decoded `name=value` pairs of a query string.
#[derive(Debug, Default)]
pub struct Query {
    pairs: Vec<(String, String)>,
}

impl Query {
    pub fn parse(raw: Option<&str>) -> Result<Self, ApiError> {
        let pairs = serde_urlencoded::from_str::<Vec<(String, String)>>(raw.unwrap_or(""))
            .map_err(|error| ApiError::BadRequest(format!("Invalid query string: {error}")))?;
        Ok(Self { pairs })
    }

    fn values<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.pairs
            .iter()
            .filter(move |(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// The first value, as ASP.NET takes for a single-valued parameter.
    pub fn text(&self, name: &str) -> Option<&str> {
        self.pairs
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// An optional `int`; an empty value counts as absent, as ASP.NET's binder.
    pub fn int(&self, name: &str) -> Result<Option<i32>, ApiError> {
        match self.text(name).map(str::trim) {
            None | Some("") => Ok(None),
            Some(text) => text
                .parse::<i32>()
                .map(Some)
                .map_err(|_| invalid(name, text)),
        }
    }

    /// A `bool`, `default` when absent or empty; ASP.NET's binder takes
    /// `true`/`false` in any letter case.
    pub fn bool(&self, name: &str, default: bool) -> Result<bool, ApiError> {
        match self.text(name).map(str::trim) {
            None | Some("") => Ok(default),
            Some(text) if text.eq_ignore_ascii_case("true") => Ok(true),
            Some(text) if text.eq_ignore_ascii_case("false") => Ok(false),
            Some(text) => Err(invalid(name, text)),
        }
    }

    /// Every value of a repeated text parameter; commas also separate values.
    /// Whether `includeSubresources` names `subresource` (case ignored, as
    /// ASP.NET binds enums).
    pub fn includes(&self, subresource: &str) -> bool {
        self.texts("includeSubresources")
            .iter()
            .any(|name| name.eq_ignore_ascii_case(subresource))
    }

    pub fn texts<'a>(&'a self, name: &'a str) -> Vec<&'a str> {
        let mut texts = Vec::new();
        for value in self.values(name) {
            for text in value
                .split(',')
                .map(str::trim)
                .filter(|text| !text.is_empty())
            {
                texts.push(text);
            }
        }
        texts
    }

    /// Every value of a repeated `int` parameter; commas also separate values.
    pub fn ints(&self, name: &str) -> Result<Vec<i32>, ApiError> {
        let mut ints = Vec::new();
        for value in self.values(name) {
            for text in value
                .split(',')
                .map(str::trim)
                .filter(|text| !text.is_empty())
            {
                ints.push(text.parse::<i32>().map_err(|_| invalid(name, text))?);
            }
        }
        Ok(ints)
    }

    /// `page` and `pageSize` as the paged lists read them: page 1 and 10 to
    /// a page when absent, each at least 1.
    pub fn paging(&self) -> Result<Paging, ApiError> {
        Ok(Paging {
            page: self.int("page")?.unwrap_or(1).max(1),
            page_size: self.int("pageSize")?.unwrap_or(10).max(1),
        })
    }

    /// `sortDirection` (trimmed, case ignored); `default` when it names
    /// neither direction, which is each list's own (Radarr's queue is
    /// ascending then, Lidarr's descending).
    pub fn sort_direction(&self, default: SortDirection) -> SortDirection {
        match self.text("sortDirection").map(str::trim) {
            Some(text) if text.eq_ignore_ascii_case("ascending") => SortDirection::Ascending,
            Some(text) if text.eq_ignore_ascii_case("descending") => SortDirection::Descending,
            _ => default,
        }
    }

    /// Every value of a repeated `DownloadProtocol` parameter as its name:
    /// `usenet` or `torrent` (case ignored), or upstream's numbers (1, 2);
    /// 400 for the first other value.
    pub fn protocols(&self, name: &str) -> Result<Vec<String>, ApiError> {
        let mut found = Vec::new();
        for text in self.texts(name) {
            let text = text.trim();
            let protocol = if text.eq_ignore_ascii_case("usenet") || text == "1" {
                "usenet"
            } else if text.eq_ignore_ascii_case("torrent") || text == "2" {
                "torrent"
            } else {
                return Err(invalid(name, text));
            };
            found.push(protocol.to_owned());
        }
        Ok(found)
    }
}

fn invalid(name: &str, text: &str) -> ApiError {
    ApiError::BadRequest(format!("The value '{text}' is not valid for {name}."))
}

/// A list's sort direction, as upstream's `SortDirection`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortDirection {
    Ascending,
    Descending,
}

impl SortDirection {
    pub fn is_ascending(self) -> bool {
        self == Self::Ascending
    }

    /// The name a `PagingResource` gives it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ascending => "ascending",
            Self::Descending => "descending",
        }
    }
}

/// The page a paged list asks for; `page` counts from 1.
#[derive(Debug, Clone, Copy)]
pub struct Paging {
    pub page: i32,
    pub page_size: i32,
}

impl Paging {
    /// The rows on a page, as an SQL `LIMIT`.
    pub fn limit(self) -> i64 {
        i64::from(self.page_size)
    }

    /// The rows before the page, as an SQL `OFFSET`.
    pub fn offset(self) -> i64 {
        i64::from(self.page - 1) * i64::from(self.page_size)
    }

    /// The page's part of `items` (sorted already); empty past the end.
    pub fn slice<T: Clone>(self, items: &[T]) -> Vec<T> {
        let start =
            usize::try_from((self.page - 1).saturating_mul(self.page_size)).unwrap_or(usize::MAX);
        let end = start.saturating_add(usize::try_from(self.page_size).unwrap_or(usize::MAX));
        items
            .get(start.min(items.len())..end.min(items.len()))
            .unwrap_or_default()
            .to_vec()
    }

    /// The answer for this page: `total` records in all (at most
    /// `i32::MAX`), `records` on the page, the sort as applied.
    pub fn resource<T, N>(
        self,
        sort_key: &str,
        direction: SortDirection,
        total: N,
        records: Vec<T>,
    ) -> PagingResource<T>
    where
        i32: TryFrom<N>,
    {
        PagingResource {
            page: self.page,
            page_size: self.page_size,
            sort_key: Some(sort_key.to_owned()),
            sort_direction: direction.as_str().to_owned(),
            total_records: i32::try_from(total).unwrap_or(i32::MAX),
            records,
        }
    }
}

/// The sort of `known` that `key` names (trimmed, case ignored), with its
/// name as the answer gives it; `fallback` for any other key or none.
pub fn pick_sort<S, const N: usize>(
    key: Option<&str>,
    known: [(&'static str, S); N],
    fallback: (S, &'static str),
) -> (S, &'static str) {
    let key = key.map(str::trim).unwrap_or_default();
    known
        .into_iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(key))
        .map_or(fallback, |(name, sort)| (sort, name))
}

/// The one of `known` that `key` names (trimmed, case ignored), spelled as
/// `known` has it; `fallback` for any other key or none.
pub fn pick_key(key: Option<&str>, known: &[&'static str], fallback: &'static str) -> &'static str {
    key.map(str::trim)
        .and_then(|key| known.iter().find(|name| name.eq_ignore_ascii_case(key)))
        .copied()
        .unwrap_or(fallback)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_ignore_case_and_lists_repeat() {
        let query = Query::parse(Some(
            "SERIESID=3&episodeIds=1&episodeids=2,3&term=a%20b&seasonNumber=",
        ))
        .unwrap();
        assert_eq!(query.int("seriesId").unwrap(), Some(3));
        assert_eq!(query.int("seasonNumber").unwrap(), None);
        assert_eq!(query.ints("episodeIds").unwrap(), vec![1, 2, 3]);
        assert_eq!(query.text("Term"), Some("a b"));
        assert!(
            query.int("term").is_err(),
            "a value that isn't a number is refused as one"
        );
        assert!(
            Query::parse(None).unwrap().ints("x").unwrap().is_empty(),
            "no query string has no list"
        );
    }
}
