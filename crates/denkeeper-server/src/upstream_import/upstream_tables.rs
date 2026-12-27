//! Reading upstream's tables (D35, D176, D177): the rows of one table,
//! by name.

use super::sqlite_reader::{ReadError, Row, UpstreamDatabase};

/// Every row of `table` by id, with only the `wanted` columns it has (a
/// v4 or v5 difference reads as missing); none when there's no such table.
///
/// Never `SELECT *`: Sonarr keeps large values the import doesn't use
/// (`EpisodeFiles.MediaInfo` runs to hundreds of kB a row), and the
/// `sqlite3` program's JSON output slows to minutes on them.
pub(crate) async fn rows(
    database: &UpstreamDatabase,
    table: &str,
    wanted: &[&str],
) -> Result<Vec<Row>, ReadError> {
    let columns = database.columns(table).await?;
    let selected: Vec<String> = wanted
        .iter()
        .filter(|name| columns.iter().any(|column| column == *name))
        .map(|name| format!("\"{name}\""))
        .collect();
    if selected.is_empty() {
        return Ok(Vec::new());
    }
    let order = if columns.iter().any(|column| column == "Id") {
        " ORDER BY \"Id\""
    } else {
        ""
    };
    database
        .query(&format!(
            "SELECT {} FROM \"{table}\"{order}",
            selected.join(", ")
        ))
        .await
}
