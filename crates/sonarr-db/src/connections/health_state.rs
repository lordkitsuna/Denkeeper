//! The health issues last announced (migration 29, D37).

use sqlx::PgConnection;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnnouncedIssue {
    pub source: String,
    pub kind: String,
    pub message: String,
    pub wiki_url: Option<String>,
}

/// The issues as last announced, locked until the transaction ends so two
/// checks can't announce the same change.
pub async fn announced_issues(
    connection: &mut PgConnection,
) -> Result<Vec<AnnouncedIssue>, sqlx::Error> {
    sqlx::query!("LOCK TABLE health_notified IN SHARE ROW EXCLUSIVE MODE")
        .execute(&mut *connection)
        .await?;
    sqlx::query_as!(
        AnnouncedIssue,
        "SELECT source, kind, message, wiki_url FROM health_notified ORDER BY source"
    )
    .fetch_all(connection)
    .await
}

/// Replaces the announced issues with `issues`.
pub async fn set_announced_issues(
    connection: &mut PgConnection,
    issues: &[AnnouncedIssue],
) -> Result<(), sqlx::Error> {
    sqlx::query!("DELETE FROM health_notified")
        .execute(&mut *connection)
        .await?;
    for issue in issues {
        sqlx::query!(
            "INSERT INTO health_notified (source, kind, message, wiki_url) VALUES ($1, $2, $3, $4)",
            issue.source,
            issue.kind,
            issue.message,
            issue.wiki_url
        )
        .execute(&mut *connection)
        .await?;
    }
    Ok(())
}
