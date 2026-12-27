//! Blocking work on tokio's blocking pool, awaited with a panic logged
//! instead of dropped.

/// Runs `work` on the blocking pool and waits for it: its value, or
/// `None` when it panicked (or the runtime shut down first), which is
/// logged at warn with `task` naming the work.
pub async fn run<F, T>(task: &'static str, work: F) -> Option<T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    match tokio::task::spawn_blocking(work).await {
        Ok(value) => Some(value),
        Err(error) => {
            tracing::warn!(task, %error, "blocking work did not finish");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn returns_the_value() {
        assert_eq!(run("adds", || 2 + 2).await, Some(4));
    }

    #[tokio::test]
    async fn a_panic_is_none() {
        let result = run("panics", || -> i32 { panic!("on purpose") }).await;
        assert!(result.is_none(), "a panic is no value, got {result:?}");
    }
}
