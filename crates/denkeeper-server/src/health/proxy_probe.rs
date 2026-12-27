//! What upstream's `ProxyCheck` asks of the proxy the general settings
//! name: does its host resolve, and does it answer. Upstream then sends a
//! request through it to its own services (`services.sonarr.tv/v1/ping`).
//! Denkeeper never calls Sonarr's services (D13) and calls no one else
//! only to test, so the probe stops at the proxy: it resolves the host and
//! opens a connection to it. An answer is kept for five minutes per
//! settings, so dashboards polling `/health` don't open a connection on
//! every poll; a change to the settings is probed at the next report.

use std::net::SocketAddr;
use std::sync::RwLock;
use std::time::{Duration, Instant};

use denkeeper_http::ProxySettings;
use tokio::net;
use tokio::net::TcpStream;
use tokio::time;

/// How long an answer stands for the same settings.
const KEPT_FOR: Duration = Duration::from_secs(5 * 60);
/// How long the lookup, and each connection attempt, may take.
const TIMEOUT: Duration = Duration::from_secs(5);

/// Why the proxy can't be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProxyProblem {
    /// Its host resolves to no address (upstream's `ProxyResolveIp`).
    Unresolved { host: String },
    /// None of its addresses took a connection (upstream's
    /// `ProxyFailed`). `address` is the proxy's URL without credentials.
    Unreachable { address: String },
}

/// One probe's answer.
struct Probed {
    settings: ProxySettings,
    at: Instant,
    problem: Option<ProxyProblem>,
}

/// The answers, at most one per settings; one older than [`KEPT_FOR`] is
/// ignored, and dropped at the next probe. A cache: a restart rebuilds it.
static PROBED: RwLock<Vec<Probed>> = RwLock::new(Vec::new());

/// What is wrong with the proxy `settings` describe, if anything: the
/// kept answer when there is one, else a new probe (which waits up to
/// [`TIMEOUT`] for the lookup and for each address).
pub async fn proxy_problem(settings: &ProxySettings) -> Option<ProxyProblem> {
    if let Some(answer) = kept(settings) {
        return answer;
    }
    let problem = probe(settings).await;
    keep(settings, problem.clone());
    problem
}

fn kept(settings: &ProxySettings) -> Option<Option<ProxyProblem>> {
    let probed = PROBED.read().ok()?;
    probed
        .iter()
        .find(|answer| answer.settings == *settings && answer.at.elapsed() < KEPT_FOR)
        .map(|answer| answer.problem.clone())
}

/// Keeps `problem` as the answer for `settings`, dropping stale answers.
/// A poisoned lock keeps nothing: the next report probes again.
fn keep(settings: &ProxySettings, problem: Option<ProxyProblem>) {
    if let Ok(mut probed) = PROBED.write() {
        probed.retain(|answer| answer.settings != *settings && answer.at.elapsed() < KEPT_FOR);
        probed.push(Probed {
            settings: settings.clone(),
            at: Instant::now(),
            problem,
        });
    }
}

/// Resolves the proxy's host and connects to its addresses in turn; the
/// first that answers passes. Settings that make no URL (a host with
/// spaces, say) don't resolve.
async fn probe(settings: &ProxySettings) -> Option<ProxyProblem> {
    let unresolved = || ProxyProblem::Unresolved {
        host: settings.host.clone(),
    };
    let Some(url) = settings.url() else {
        return Some(unresolved());
    };
    let Some(host) = url.host_str() else {
        return Some(unresolved());
    };
    let target = format!("{host}:{}", settings.port);
    let lookup = time::timeout(TIMEOUT, net::lookup_host(target.as_str())).await;
    let addresses: Vec<SocketAddr> = match lookup {
        Ok(Ok(found)) => found.collect(),
        Ok(Err(error)) => {
            tracing::debug!(%error, host, "proxy host doesn't resolve");
            Vec::new()
        }
        Err(_) => {
            tracing::debug!(host, "proxy host lookup timed out");
            Vec::new()
        }
    };
    if addresses.is_empty() {
        return Some(unresolved());
    }
    for address in addresses {
        let connected = time::timeout(TIMEOUT, TcpStream::connect(address)).await;
        if matches!(connected, Ok(Ok(_))) {
            return None;
        }
        tracing::debug!(%address, "proxy doesn't answer");
    }
    Some(ProxyProblem::Unreachable {
        address: format!("{}://{target}", url.scheme()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use denkeeper_http::ProxyKind;
    use tokio::net::TcpListener;

    fn settings(port: u16) -> ProxySettings {
        ProxySettings {
            kind: ProxyKind::Http,
            host: "127.0.0.1".to_owned(),
            port,
            username: "me".to_owned(),
            password: "secret".to_owned(),
            bypass_filter: String::new(),
            bypass_local_addresses: true,
        }
    }

    /// A local port nothing listens on.
    async fn closed_port() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        listener.local_addr().unwrap().port()
    }

    #[tokio::test]
    async fn a_proxy_that_answers_passes() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let problem = probe(&settings(port)).await;
        assert_eq!(problem, None, "it took the connection");
    }

    #[tokio::test]
    async fn a_proxy_that_refuses_fails_without_its_credentials() {
        let port = closed_port().await;
        let problem = probe(&settings(port)).await;
        assert_eq!(
            problem,
            Some(ProxyProblem::Unreachable {
                address: format!("http://127.0.0.1:{port}"),
            }),
            "nothing listens there"
        );
    }

    #[tokio::test]
    async fn a_host_that_makes_no_address_doesnt_resolve() {
        let mut spaced = settings(3128);
        spaced.host = "no such host".to_owned();
        assert_eq!(
            probe(&spaced).await,
            Some(ProxyProblem::Unresolved {
                host: "no such host".to_owned(),
            }),
            "no lookup is made for a host that isn't a name"
        );
    }

    #[tokio::test]
    async fn answers_are_kept_per_settings() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut answering = settings(port);
        answering.username = "kept".to_owned();
        assert_eq!(proxy_problem(&answering).await, None, "it answers");
        drop(listener);
        assert_eq!(
            proxy_problem(&answering).await,
            None,
            "the same settings keep their answer"
        );
        let mut changed = answering;
        changed.username = "changed".to_owned();
        assert!(
            matches!(
                proxy_problem(&changed).await,
                Some(ProxyProblem::Unreachable { .. })
            ),
            "new settings are probed"
        );
    }
}
