//! Query strings read as ASP.NET Core binds them: parameter names ignore case,
//! and a list is the parameter repeated (`episodeIds=1&episodeIds=2`).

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
}

fn invalid(name: &str, text: &str) -> ApiError {
    ApiError::BadRequest(format!("The value '{text}' is not valid for {name}."))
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
        assert!(query.int("term").is_err());
        assert!(Query::parse(None).unwrap().ints("x").unwrap().is_empty());
    }
}
