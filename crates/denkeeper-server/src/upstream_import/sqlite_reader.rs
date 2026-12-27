//! Reads a Sonarr, Radarr or Lidarr SQLite database through the system
//! `sqlite3` program (D35): opened read-only, each query's rows as JSON
//! objects. Nothing C is linked into Denkeeper; the program is needed only
//! while importing.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde_json::{Map, Value};

/// The oldest `sqlite3` with `-json` output.
pub const MIN_SQLITE_VERSION: (u32, u32) = (3, 33);

/// One row: column name to value (`null`, a number or a string; SQLite has
/// no booleans, and Sonarr stores lists and objects as JSON text).
pub type Row = Map<String, Value>;

#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    #[error("{0} doesn't exist or isn't a file")]
    NoDatabase(PathBuf),
    #[error(
        "the sqlite3 program ({command}) wasn't found; install sqlite3 {}.{} or later to import",
        MIN_SQLITE_VERSION.0,
        MIN_SQLITE_VERSION.1
    )]
    NoSqlite { command: String },
    #[error("sqlite3 {found} is too old; {}.{} or later is needed for its JSON output", MIN_SQLITE_VERSION.0, MIN_SQLITE_VERSION.1)]
    OldSqlite { found: String },
    #[error("running sqlite3 failed: {0}")]
    Run(#[from] io::Error),
    #[error("sqlite3 couldn't read the database: {0}")]
    Query(String),
    #[error("sqlite3's output wasn't the JSON expected: {0}")]
    Output(String),
    #[error("{}", wrong_program(*expected, *found))]
    WrongProgram {
        expected: Program,
        found: Option<Program>,
    },
}

/// The program a database comes from, as its tables show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Program {
    Sonarr,
    Radarr,
    Lidarr,
}

impl Program {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Sonarr => "Sonarr",
            Self::Radarr => "Radarr",
            Self::Lidarr => "Lidarr",
        }
    }
}

fn wrong_program(expected: Program, found: Option<Program>) -> String {
    match found {
        Some(found) => format!(
            "this is a {} database, not {}'s: choose {} as the program, or give {}'s database",
            found.name(),
            expected.name(),
            found.name(),
            expected.name()
        ),
        None => format!(
            "this isn't a Sonarr, Radarr or Lidarr database (none of their tables are in it), so not {}'s",
            expected.name()
        ),
    }
}

/// An upstream database file and the `sqlite3` program that reads it.
#[derive(Debug, Clone)]
pub struct UpstreamDatabase {
    path: PathBuf,
    sqlite_command: String,
}

impl UpstreamDatabase {
    /// Checks that `path` is a file and that `sqlite3_command` runs and is
    /// new enough. The database itself is opened by each query.
    pub async fn open(path: &Path, sqlite_command: &str) -> Result<Self, ReadError> {
        let path = std::path::absolute(path)?;
        if !path.is_file() {
            return Err(ReadError::NoDatabase(path));
        }
        let output = tokio::process::Command::new(sqlite_command)
            .arg("-version")
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output()
            .await
            .map_err(|error| match error.kind() {
                io::ErrorKind::NotFound => ReadError::NoSqlite {
                    command: sqlite_command.to_owned(),
                },
                _ => ReadError::Run(error),
            })?;
        let found = String::from_utf8_lossy(&output.stdout)
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_owned();
        if !version_at_least(&found, MIN_SQLITE_VERSION) {
            return Err(ReadError::OldSqlite { found });
        }
        Ok(Self {
            path,
            sqlite_command: sqlite_command.to_owned(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Runs one read-only statement and returns its rows (none for an
    /// empty result: `sqlite3` prints nothing then).
    pub async fn query(&self, sql: &str) -> Result<Vec<Row>, ReadError> {
        let output = tokio::process::Command::new(&self.sqlite_command)
            .args(["-readonly", "-json", "-bail", "-batch"])
            // A path never starts with '-' here (it's absolute), so sqlite3
            // can't read it as an option.
            .arg(&self.path)
            .arg(sql)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output()
            .await?;
        if !output.status.success() {
            return Err(ReadError::Query(
                String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            ));
        }
        let text = String::from_utf8_lossy(&output.stdout);
        if text.trim().is_empty() {
            return Ok(Vec::new());
        }
        let rows: Vec<Row> =
            serde_json::from_str(&text).map_err(|error| ReadError::Output(error.to_string()))?;
        Ok(rows)
    }

    /// The table's columns, empty when there is no such table: Sonarr v4
    /// and v5 differ, so readers ask before naming a column.
    pub async fn columns(&self, table: &str) -> Result<Vec<String>, ReadError> {
        let rows = self
            .query(&format!(
                "SELECT name FROM pragma_table_info({})",
                quote_literal(table)
            ))
            .await?;
        Ok(rows
            .into_iter()
            .filter_map(|row| row.get("name").and_then(Value::as_str).map(str::to_owned))
            .collect())
    }

    /// The program whose database this is: Sonarr's has series and
    /// episodes, Lidarr's artists and albums, Radarr's movies.
    pub async fn program(&self) -> Result<Option<Program>, ReadError> {
        let rows = self
            .query("SELECT name FROM sqlite_master WHERE type = 'table'")
            .await?;
        let has = |table: &str| {
            rows.iter()
                .any(|row| row.get("name").and_then(Value::as_str) == Some(table))
        };
        Ok(if has("Series") && has("Episodes") {
            Some(Program::Sonarr)
        } else if has("Artists") && has("Albums") {
            Some(Program::Lidarr)
        } else if has("Movies") {
            Some(Program::Radarr)
        } else {
            None
        })
    }

    /// Refuses a database that isn't `expected`'s, before anything is
    /// read from it.
    ///
    /// # Errors
    /// [`ReadError::WrongProgram`], or sqlite3's.
    pub async fn expect_program(&self, expected: Program) -> Result<(), ReadError> {
        match self.program().await? {
            Some(found) if found == expected => Ok(()),
            found => Err(ReadError::WrongProgram { expected, found }),
        }
    }

    /// Upstream's schema version: the newest applied migration
    /// (`VersionInfo`), if the table is there.
    pub async fn schema_version(&self) -> Result<Option<i64>, ReadError> {
        if self.columns("VersionInfo").await?.is_empty() {
            return Ok(None);
        }
        let rows = self
            .query("SELECT max(Version) AS version FROM VersionInfo")
            .await?;
        Ok(rows
            .first()
            .and_then(|row| row.get("version"))
            .and_then(Value::as_i64))
    }
}

/// `text` as an SQL string literal.
fn quote_literal(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// Whether a `major.minor[.patch]` version is at least `minimum`.
fn version_at_least(version: &str, minimum: (u32, u32)) -> bool {
    let mut parts = version.split('.').map(|part| part.parse::<u32>().ok());
    match (parts.next().flatten(), parts.next().flatten()) {
        (Some(major), Some(minor)) => (major, minor) >= minimum,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sqlite_installed() -> bool {
        std::process::Command::new("sqlite3")
            .arg("-version")
            .output()
            .is_ok()
    }

    /// A small database made by the `sqlite3` program itself.
    fn database(sql: &str) -> (tempfile::TempDir, PathBuf) {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("sonarr's db.db");
        let status = std::process::Command::new("sqlite3")
            .arg(&path)
            .arg(sql)
            .status()
            .unwrap();
        assert!(
            status.success(),
            "sqlite3 builds the test database: {status}"
        );
        (folder, path)
    }

    #[test]
    fn versions_compare_by_major_then_minor() {
        assert!(version_at_least("3.45.1", (3, 33)), "3.45 is at least 3.33");
        assert!(
            version_at_least("3.33.0", (3, 33)),
            "3.33.0 is at least 3.33"
        );
        assert!(!version_at_least("3.32.3", (3, 33)), "3.32 is below 3.33");
        assert!(
            version_at_least("4.0", (3, 33)),
            "a newer major version is at least 3.33"
        );
        assert!(!version_at_least("", (3, 33)), "no version is never enough");
    }

    #[test]
    fn literals_double_their_quotes() {
        assert_eq!(quote_literal("Series"), "'Series'");
        assert_eq!(quote_literal("a'b"), "'a''b'");
    }

    #[tokio::test]
    async fn rows_come_back_as_json_objects() {
        if !sqlite_installed() {
            return;
        }
        let (_folder, path) = database(
            "CREATE TABLE Series (Id INTEGER PRIMARY KEY, Title TEXT, Monitored INTEGER, Tags TEXT);
             INSERT INTO Series VALUES (1, 'Kim Possible', 1, '[2,3]'), (2, 'Other''s Show', 0, NULL);
             CREATE TABLE VersionInfo (Version INTEGER);
             INSERT INTO VersionInfo VALUES (214), (241);",
        );
        let database = UpstreamDatabase::open(&path, "sqlite3").await.unwrap();
        let rows = database
            .query("SELECT * FROM Series ORDER BY Id")
            .await
            .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["Title"], "Kim Possible");
        assert_eq!(rows[0]["Monitored"], 1);
        assert_eq!(rows[0]["Tags"], "[2,3]", "JSON columns are text");
        assert_eq!(rows[1]["Title"], "Other's Show");
        assert_eq!(rows[1]["Tags"], Value::Null);
        assert!(
            database
                .query("SELECT * FROM Series WHERE Id = 9")
                .await
                .unwrap()
                .is_empty(),
            "a query matching no row returns none"
        );
        assert_eq!(
            database.columns("Series").await.unwrap(),
            ["Id", "Title", "Monitored", "Tags"]
        );
        assert!(
            database.columns("NoSuchTable").await.unwrap().is_empty(),
            "a table that doesn't exist has no columns"
        );
        assert_eq!(database.schema_version().await.unwrap(), Some(241));
    }

    #[tokio::test]
    async fn the_database_is_never_written() {
        if !sqlite_installed() {
            return;
        }
        let (_folder, path) = database("CREATE TABLE Tags (Id INTEGER, Label TEXT);");
        let database = UpstreamDatabase::open(&path, "sqlite3").await.unwrap();
        let error = database
            .query("INSERT INTO Tags VALUES (1, 'x')")
            .await
            .unwrap_err();
        assert!(matches!(error, ReadError::Query(_)), "{error}");
        assert!(
            database
                .query("SELECT * FROM Tags")
                .await
                .unwrap()
                .is_empty(),
            "the refused insert left the table empty"
        );
    }

    #[tokio::test]
    async fn missing_files_and_programs_say_what_to_do() {
        let folder = tempfile::tempdir().unwrap();
        let missing = folder.path().join("sonarr.db");
        assert!(
            matches!(
                UpstreamDatabase::open(&missing, "sqlite3").await,
                Err(ReadError::NoDatabase(_))
            ),
            "a database file that doesn't exist says so"
        );
        std::fs::write(&missing, b"").unwrap();
        let error = UpstreamDatabase::open(&missing, "no-such-sqlite3-program")
            .await
            .unwrap_err();
        assert!(
            matches!(error, ReadError::NoSqlite { .. }),
            "a missing sqlite3 program says so: {error}"
        );
        assert!(
            error.to_string().contains("install sqlite3 3.33"),
            "{error}"
        );
    }
}
