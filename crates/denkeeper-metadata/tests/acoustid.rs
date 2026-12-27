//! The AcoustID client against a fake lookup service.
#![allow(clippy::unwrap_used)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::State;
use axum::routing::post;
use denkeeper_metadata::acoustid::{AcoustIdClient, AcoustIdError, FingerprintQuery};
use serde_json::{Value, json};

#[derive(Default)]
struct Fake {
    bodies: Vec<String>,
    /// Answers, first to last; the last repeats.
    answers: Vec<Value>,
}

async fn lookup(State(fake): State<Arc<Mutex<Fake>>>, body: String) -> axum::Json<Value> {
    let mut fake = fake.lock().unwrap();
    fake.bodies.push(body);
    let answer = if fake.answers.len() > 1 {
        fake.answers.remove(0)
    } else {
        fake.answers[0].clone()
    };
    axum::Json(answer)
}

async fn start(answers: Vec<Value>) -> (AcoustIdClient, Arc<Mutex<Fake>>) {
    let state = Arc::new(Mutex::new(Fake {
        answers,
        ..Fake::default()
    }));
    let app = Router::new()
        .route("/v2/lookup", post(lookup))
        .with_state(Arc::clone(&state));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await });
    let client = AcoustIdClient::with_base_url(
        format!("http://127.0.0.1:{port}/v2"),
        "user-key",
        Duration::ZERO,
    )
    .unwrap();
    (client, state)
}

fn prints() -> Vec<FingerprintQuery> {
    vec![
        FingerprintQuery {
            duration: 200.4,
            fingerprint: "AQAAone".to_owned(),
        },
        FingerprintQuery {
            duration: 180.0,
            fingerprint: "AQAAtwo".to_owned(),
        },
    ]
}

#[tokio::test]
async fn recordings_over_the_threshold_come_back_per_file() {
    let (client, fake) = start(vec![json!({
        "status": "ok",
        "fingerprints": [
            {"index": 1, "results": [
                {"id": "a", "score": 0.9, "recordings": [{"id": "r1"}, {"id": "r2"}]},
                {"id": "b", "score": 0.6, "recordings": [{"id": "r2"}, {"id": "r3"}]},
                {"id": "c", "score": 0.4, "recordings": [{"id": "low"}]},
                {"id": "d", "score": 0.95}
            ]},
            {"index": 0, "results": []}
        ]
    })])
    .await;
    let found = client.lookup(&prints(), 0.5).await.unwrap();
    assert_eq!(
        found,
        [
            None,
            Some(vec!["r1".to_owned(), "r2".to_owned(), "r3".to_owned()])
        ]
    );
    let bodies = &fake.lock().unwrap().bodies;
    assert_eq!(
        bodies[0],
        "client=user-key&format=json&meta=recordingids&batch=1\
         &duration.0=200&fingerprint.0=AQAAone&duration.1=180&fingerprint.1=AQAAtwo"
    );
}

#[tokio::test]
async fn too_many_requests_is_retried_and_other_errors_are_refusals() {
    let busy = json!({"status": "error", "error": {"code": 14, "message": "rate limit"}});
    let ok = json!({"status": "ok", "fingerprints": [
        {"index": 0, "results": [{"id": "a", "score": 0.3, "recordings": [{"id": "low"}]}]}
    ]});
    let (client, fake) = start(vec![busy, ok]).await;
    assert_eq!(
        client.lookup(&prints(), 0.5).await.unwrap(),
        [Some(Vec::new()), None],
        "results under the threshold leave none, no results nothing"
    );
    assert_eq!(fake.lock().unwrap().bodies.len(), 2);

    let wrong_key = json!({"status": "error", "error": {"code": 4, "message": "invalid API key"}});
    let (client, _) = start(vec![wrong_key]).await;
    let error = client.lookup(&prints(), 0.5).await.unwrap_err();
    assert!(
        matches!(&error, AcoustIdError::Service { code: 4, .. }),
        "{error}"
    );
    assert!(
        !error.to_string().contains("user-key"),
        "the error hides the user's key: {error}"
    );

    let (client, fake) = start(vec![json!({})]).await;
    assert!(
        client.lookup(&[], 0.5).await.unwrap().is_empty(),
        "no fingerprints give no matches without a request"
    );
    assert!(fake.lock().unwrap().bodies.is_empty(), "nothing to look up");
}
