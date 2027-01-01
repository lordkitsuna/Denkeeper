//! Transmission against a fake RPC server, with the cases of upstream's
//! `TransmissionFixture` (`NzbDrone.Core.Test/Download/DownloadClientTests`).

use std::time::Duration;

use denkeeper_download::AddRequest;
use denkeeper_download::DownloadClient;
use denkeeper_download::DownloadItemStatus;
use denkeeper_download::DownloadSource;
use denkeeper_download::RemoveData;
use denkeeper_download::SeedGoal;
use denkeeper_fakes::transmission::Fake;
use denkeeper_fakes::transmission::FakeTransmission;
use serde_json::Map;
use serde_json::Value;
use serde_json::json;

const TITLE: &str = "Droned.S01E01.Pilot.1080p.WEB-DL-DRONE";

/// A fake Transmission and settings pointing at it, as upstream's fixture:
/// category blank, version 4.0.6, download dir `C:/Downloads/Finished/transmission`.
struct Setup {
    fake: FakeTransmission,
    settings: Map<String, Value>,
    remove_completed: bool,
}

impl Setup {
    async fn new() -> Self {
        let fake = FakeTransmission::start().await;
        let settings = fake.settings();
        Self {
            fake,
            settings,
            remove_completed: true,
        }
    }

    fn client(&self) -> DownloadClient {
        DownloadClient::new("Transmission", &self.settings, self.remove_completed).expect("client")
    }

    fn with_fake(&self, change: impl FnOnce(&mut Fake)) {
        self.fake.with(change);
    }

    fn torrents(&self, torrents: Vec<Value>) {
        self.with_fake(|fake| fake.torrents = torrents);
    }

    fn calls(&self, method: &str) -> Vec<Value> {
        self.fake.calls(method)
    }

    fn tv_category(&mut self) {
        self.settings
            .insert("tvCategory".to_owned(), json!("sonarr"));
    }

    fn tv_directory(&mut self) {
        self.settings.insert(
            "tvDirectory".to_owned(),
            json!("C:/Downloads/Finished/sonarr"),
        );
    }

    fn version(&self, version: &str) {
        self.with_fake(|fake| fake.version = version.to_owned());
    }

    fn global_seed_limits(&self, ratio: Option<f64>, idle: Option<i64>) {
        self.with_fake(|fake| {
            fake.config
                .insert("seedRatioLimited".to_owned(), json!(ratio.is_some()));
            if let Some(ratio) = ratio {
                fake.config
                    .insert("seedRatioLimit".to_owned(), json!(ratio));
            }
            fake.config.insert(
                "idle-seeding-limit-enabled".to_owned(),
                json!(idle.is_some()),
            );
            if let Some(idle) = idle {
                fake.config
                    .insert("idle-seeding-limit".to_owned(), json!(idle));
            }
        });
    }
}

fn torrent(status: i64, is_finished: bool, left: i64, total: i64) -> Value {
    json!({
        "hashString": "HASH",
        "isFinished": is_finished,
        "status": status,
        "name": TITLE,
        "totalSize": total,
        "leftUntilDone": left,
        "downloadDir": "somepath",
        "labels": [],
        "eta": -1,
    })
}

fn queued() -> Value {
    torrent(3, false, 1000, 1000)
}

fn downloading() -> Value {
    torrent(4, false, 100, 1000)
}

fn failed() -> Value {
    let mut torrent = torrent(0, false, 100, 1000);
    torrent["errorString"] = json!("Error");
    torrent
}

/// Upstream's `PrepareClientToReturnCompletedItem`.
struct Completed {
    stopped: bool,
    ratio: f64,
    seeding_minutes: i64,
    ratio_limit: Option<f64>,
    idle_limit: Option<i64>,
}

impl Default for Completed {
    fn default() -> Self {
        Self {
            stopped: false,
            ratio: 0.9,
            seeding_minutes: 60,
            ratio_limit: None,
            idle_limit: None,
        }
    }
}

fn completed(options: &Completed) -> Value {
    let mut torrent = torrent(if options.stopped { 0 } else { 6 }, true, 0, 1000);
    torrent["downloadedEver"] = json!(1000);
    torrent["uploadedEver"] = json!((1000.0 * options.ratio) as i64);
    torrent["secondsSeeding"] = json!(options.seeding_minutes * 60);
    if let Some(limit) = options.ratio_limit {
        torrent["seedRatioMode"] = json!(1);
        torrent["seedRatioLimit"] = json!(limit);
    }
    if let Some(limit) = options.idle_limit {
        torrent["seedIdleMode"] = json!(1);
        torrent["seedIdleLimit"] = json!(limit);
    }
    torrent
}

#[tokio::test]
async fn items_have_upstream_statuses() {
    let setup = Setup::new().await;
    let client = setup.client();
    let cases = [
        (queued(), DownloadItemStatus::Queued),
        (downloading(), DownloadItemStatus::Downloading),
        (failed(), DownloadItemStatus::Warning),
        (
            completed(&Completed::default()),
            DownloadItemStatus::Completed,
        ),
        (torrent(4, false, 100, 0), DownloadItemStatus::Queued),
    ];
    for (torrent, expected) in cases {
        setup.torrents(vec![torrent.clone()]);
        let items = client.items().await.expect("items");
        assert_eq!(items.len(), 1, "{torrent}");
        assert_eq!(items[0].status, expected, "{torrent}");
        assert_eq!(items[0].download_id, "HASH", "{torrent}");
        assert_eq!(items[0].title, TITLE, "{torrent}");
        assert_eq!(
            items[0].output_path,
            format!("somepath/{TITLE}"),
            "{torrent}"
        );
    }
    setup.torrents(vec![failed()]);
    let items = client.items().await.expect("items");
    assert_eq!(
        items[0].message.as_deref(),
        Some("Transmission is reporting an error: Error"),
        "upstream's DownloadClientItemErrorMessage"
    );
    setup.torrents(vec![completed(&Completed::default())]);
    let items = client.items().await.expect("items");
    assert!(
        !items[0].can_be_removed && !items[0].can_move_files,
        "{:?}",
        items[0]
    );
    assert_eq!(
        setup.fake.state.lock().expect("fake").handshakes,
        1,
        "the session id is reused"
    );
}

#[tokio::test]
async fn status_depends_on_progress_and_torrent_state() {
    let setup = Setup::new().await;
    let client = setup.client();
    // (left until done, finished, torrent status, expected)
    let cases = [
        (1000, false, 0, DownloadItemStatus::Downloading),
        (1000, false, 1, DownloadItemStatus::Downloading),
        (1000, false, 2, DownloadItemStatus::Downloading),
        (1000, false, 3, DownloadItemStatus::Queued),
        (1000, false, 4, DownloadItemStatus::Downloading),
        (1000, false, 5, DownloadItemStatus::Downloading),
        (1000, false, 6, DownloadItemStatus::Downloading),
        (100, false, 3, DownloadItemStatus::Queued),
        (100, false, 4, DownloadItemStatus::Downloading),
        (100, false, 6, DownloadItemStatus::Downloading),
        (0, true, 0, DownloadItemStatus::Completed),
        (0, true, 1, DownloadItemStatus::Downloading),
        (0, true, 2, DownloadItemStatus::Downloading),
        (0, true, 3, DownloadItemStatus::Completed),
        (0, true, 5, DownloadItemStatus::Completed),
        (0, true, 6, DownloadItemStatus::Completed),
    ];
    for (left, finished, status, expected) in cases {
        setup.torrents(vec![torrent(status, finished, left, 1000)]);
        let items = client.items().await.expect("items");
        assert_eq!(
            items[0].status, expected,
            "left {left}, finished {finished}, status {status}"
        );
        assert!(
            !items[0].can_be_removed,
            "ratio not reached: status {status}"
        );
    }
}

/// D192: stopped and checking torrents with data left stay downloading,
/// as upstream reports them, but are on hold, so the stalled check leaves
/// them alone (`addPaused` grabs among them).
#[tokio::test]
async fn stopped_and_checking_torrents_are_on_hold() {
    let setup = Setup::new().await;
    let client = setup.client();
    // (left until done, torrent status, on hold)
    let cases = [
        (1000, 0, true),
        (1000, 1, true),
        (1000, 2, true),
        (1000, 3, false),
        (1000, 4, false),
        (0, 0, false),
        (0, 2, false),
        (0, 6, false),
    ];
    for (left, status, expected) in cases {
        setup.torrents(vec![torrent(status, left == 0, left, 1000)]);
        let items = client.items().await.expect("items");
        assert_eq!(
            items[0].on_hold, expected,
            "left {left}, status {status}: {:?}",
            items[0]
        );
    }
}

#[tokio::test]
async fn items_outside_the_category_or_directory_are_left_out() {
    let mut setup = Setup::new().await;
    setup.tv_category();
    let mut in_category = downloading();
    in_category["downloadDir"] = json!("C:/Downloads/Finished/transmission/sonarr");
    setup.torrents(vec![in_category, queued()]);
    let items = setup.client().items().await.expect("items");
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(
        items[0].status,
        DownloadItemStatus::Downloading,
        "{items:?}"
    );

    let mut labelled = queued();
    labelled["labels"] = json!(["Sonarr"]);
    let mut other_label = downloading();
    other_label["labels"] = json!(["movies"]);
    other_label["downloadDir"] = json!("/x/sonarr");
    setup.torrents(vec![labelled, other_label]);
    let items = setup.client().items().await.expect("items");
    assert_eq!(
        items.len(),
        1,
        "labels decide when a torrent has any: {items:?}"
    );
    assert_eq!(items[0].status, DownloadItemStatus::Queued, "{items:?}");

    let mut setup = Setup::new().await;
    setup.tv_directory();
    let mut in_directory = downloading();
    in_directory["downloadDir"] = json!("C:/Downloads/Finished/sonarr/subdir");
    setup.torrents(vec![in_directory, queued()]);
    let items = setup.client().items().await.expect("items");
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(
        items[0].status,
        DownloadItemStatus::Downloading,
        "{items:?}"
    );
}

#[tokio::test]
async fn eta_follows_upstream() {
    let setup = Setup::new().await;
    let client = setup.client();
    for eta in [-1_i64, -2] {
        let mut torrent = completed(&Completed::default());
        torrent["eta"] = json!(eta);
        setup.torrents(vec![torrent]);
        assert_eq!(
            client.items().await.expect("items")[0].remaining_time,
            None,
            "eta {eta}"
        );
    }
    let mut torrent = downloading();
    torrent["eta"] = json!(2_147_483_648_i64);
    setup.torrents(vec![torrent]);
    assert_eq!(
        client.items().await.expect("items")[0].remaining_time,
        Some(Duration::from_secs(2_147_483_648)),
        "past int.MaxValue, still seconds"
    );
    let mut torrent = downloading();
    torrent["eta"] = json!(2_147_483_648_000_i64);
    setup.torrents(vec![torrent]);
    assert_eq!(
        client.items().await.expect("items")[0].remaining_time,
        Some(Duration::from_millis(2_147_483_648_000)),
        "too large for seconds: milliseconds"
    );
}

#[tokio::test]
async fn removal_follows_seed_limits() {
    // (global ratio, global idle, completed options, can be removed, can move files)
    let cases = [
        (
            Some(1.0),
            None,
            Completed {
                ratio: 1.0,
                ..Completed::default()
            },
            false,
            false,
        ),
        (
            None,
            None,
            Completed {
                stopped: true,
                ratio: 1.0,
                ..Completed::default()
            },
            false,
            false,
        ),
        (
            Some(1.0),
            None,
            Completed {
                stopped: true,
                ratio: 1.0,
                ..Completed::default()
            },
            true,
            true,
        ),
        (
            Some(2.0),
            None,
            Completed {
                stopped: true,
                ratio: 1.0,
                ratio_limit: Some(0.8),
                ..Completed::default()
            },
            true,
            true,
        ),
        (
            Some(0.2),
            None,
            Completed {
                stopped: true,
                ratio: 0.5,
                ratio_limit: Some(0.8),
                ..Completed::default()
            },
            false,
            false,
        ),
        (
            None,
            Some(20),
            Completed {
                ratio: 2.0,
                seeding_minutes: 30,
                ..Completed::default()
            },
            false,
            false,
        ),
        (
            None,
            Some(20),
            Completed {
                stopped: true,
                ratio: 2.0,
                seeding_minutes: 20,
                ..Completed::default()
            },
            true,
            true,
        ),
        (
            None,
            Some(40),
            Completed {
                stopped: true,
                ratio: 2.0,
                seeding_minutes: 20,
                idle_limit: Some(10),
                ..Completed::default()
            },
            true,
            true,
        ),
        (
            None,
            Some(40),
            Completed {
                ratio: 2.0,
                seeding_minutes: 20,
                idle_limit: Some(10),
                ..Completed::default()
            },
            true,
            false,
        ),
        (
            None,
            Some(20),
            Completed {
                stopped: true,
                ratio: 2.0,
                seeding_minutes: 30,
                idle_limit: Some(40),
                ..Completed::default()
            },
            false,
            false,
        ),
        (
            Some(2.0),
            Some(20),
            Completed {
                ratio: 1.0,
                seeding_minutes: 30,
                ..Completed::default()
            },
            false,
            false,
        ),
        (
            Some(2.0),
            Some(20),
            Completed {
                stopped: true,
                ratio: 1.0,
                seeding_minutes: 30,
                ..Completed::default()
            },
            true,
            true,
        ),
    ];
    for (index, (ratio, idle, options, removable, movable)) in cases.into_iter().enumerate() {
        let setup = Setup::new().await;
        setup.global_seed_limits(ratio, idle);
        setup.torrents(vec![completed(&options)]);
        let item = setup.client().items().await.expect("items").remove(0);
        assert_eq!(item.can_be_removed, removable, "case {index}: {item:?}");
        assert_eq!(item.can_move_files, movable, "case {index}: {item:?}");
    }
}

/// D261: the seed goal is reported whatever Remove Completed says (the
/// poll asks that setting itself, and a later removal needs the goal);
/// files are moved only under it, as upstream's.
#[tokio::test]
async fn with_removal_off_the_goal_shows_and_files_stay() {
    let mut setup = Setup::new().await;
    setup.remove_completed = false;
    setup.global_seed_limits(Some(1.0), None);
    setup.torrents(vec![completed(&Completed {
        stopped: true,
        ratio: 1.0,
        ..Completed::default()
    })]);
    let item = setup.client().items().await.expect("items").remove(0);
    assert!(item.can_be_removed, "the goal is met: {item:?}");
    assert!(
        !item.can_move_files,
        "files stay without Remove Completed: {item:?}"
    );
}

fn add_request() -> AddRequest {
    AddRequest {
        hash: "CBC2F069FE8BB2F544EAE707D75BCD3DE9DCF951".to_owned(),
        source: DownloadSource::TorrentFile(vec![1, 2, 3]),
        recent: true,
        seed: SeedGoal::default(),
        file_name: "release.torrent".to_owned(),
        series_tag_labels: Vec::new(),
    }
}

#[tokio::test]
async fn add_picks_the_directory_as_upstream() {
    // (version, category, directory, expected download-dir)
    let cases = [
        ("4.0.6", false, false, None),
        ("4.0.6", false, true, Some("C:/Downloads/Finished/sonarr")),
        ("4.0.6", true, false, None),
        ("4.0.6", true, true, Some("C:/Downloads/Finished/sonarr")),
        (
            "3.0.6",
            true,
            false,
            Some("C:/Downloads/Finished/transmission/sonarr"),
        ),
    ];
    for (version, category, directory, expected) in cases {
        let mut setup = Setup::new().await;
        setup.version(version);
        if category {
            setup.tv_category();
        }
        if directory {
            setup.tv_directory();
        }
        let id = setup.client().add(&add_request()).await.expect("added");
        assert_eq!(
            id, "CBC2F069FE8BB2F544EAE707D75BCD3DE9DCF951",
            "the hash is the id, upper case as items report it"
        );
        let added = setup.calls("torrent-add");
        assert_eq!(added.len(), 1, "{added:?}");
        assert_eq!(
            added[0].get("download-dir").and_then(Value::as_str),
            expected,
            "version {version}, category {category}, directory {directory}"
        );
        assert_eq!(added[0]["metainfo"], json!("AQID"), "file sent as base64");
        if category {
            assert_eq!(added[0]["labels"], json!(["sonarr"]), "category label");
        }
    }

    let mut setup = Setup::new().await;
    setup.version("3.0.6");
    setup.tv_category();
    setup.with_fake(|fake| {
        fake.config.insert(
            "download-dir".to_owned(),
            json!("C:/Downloads/Finished/transmission/"),
        );
    });
    setup.client().add(&add_request()).await.expect("added");
    assert_eq!(
        setup.calls("torrent-add")[0]["download-dir"],
        json!("C:/Downloads/Finished/transmission/sonarr"),
        "no double slashes"
    );
}

#[tokio::test]
async fn add_moves_to_top_for_first_priority() {
    let mut setup = Setup::new().await;
    setup
        .settings
        .insert("recentTvPriority".to_owned(), json!(1));
    let mut request = add_request();
    request.source =
        DownloadSource::Magnet("magnet:?xt=urn:btih:ZPBPA2P6ROZPKRHK44D5OW6NHXU5Z6KR".to_owned());
    setup.client().add(&request).await.expect("added");
    assert_eq!(
        setup.calls("torrent-add")[0]["filename"],
        json!(request_magnet(&request)),
        "magnet as filename"
    );
    assert_eq!(
        setup.calls("queue-move-top").len(),
        1,
        "recent priority is first"
    );

    request.recent = false;
    let setup2 = Setup::new().await;
    let mut client_settings = setup2.settings.clone();
    client_settings.insert("recentTvPriority".to_owned(), json!(1));
    DownloadClient::new("Transmission", &client_settings, true)
        .expect("client")
        .add(&request)
        .await
        .expect("added");
    assert!(
        setup2.calls("queue-move-top").is_empty(),
        "older priority is last"
    );
}

fn request_magnet(request: &AddRequest) -> String {
    match &request.source {
        DownloadSource::Magnet(url) => url.clone(),
        DownloadSource::TorrentFile(_) | DownloadSource::Nzb(_) => String::new(),
    }
}

#[tokio::test]
async fn remove_and_mark_imported() {
    let mut setup = Setup::new().await;
    setup.tv_category();
    setup
        .settings
        .insert("tvImportedCategory".to_owned(), json!("sonarr-imported"));
    let mut labelled = downloading();
    labelled["hashString"] = json!("abc");
    labelled["labels"] = json!(["sonarr", "keep"]);
    setup.torrents(vec![labelled]);
    let client = setup.client();
    assert!(
        client.items().await.expect("items")[0].has_post_import_category,
        "4.0 with a post-import category"
    );

    client.mark_imported("ABC").await.expect("marked");
    let set = setup.calls("torrent-set");
    assert_eq!(set.len(), 1, "{set:?}");
    assert_eq!(set[0]["ids"], json!(["abc"]), "lower-case hash");
    assert_eq!(
        set[0]["labels"],
        json!(["keep", "sonarr-imported"]),
        "category swapped for post-import"
    );

    client
        .remove("ABC", RemoveData::Delete)
        .await
        .expect("removed");
    assert_eq!(
        setup.calls("torrent-remove"),
        vec![json!({"ids": ["abc"], "delete-local-data": true})],
        "removed with its data"
    );
}

#[tokio::test]
async fn test_reports_upstream_failures() {
    let mut setup = Setup::new().await;
    for version in ["2.84 ()", "2.84+ ()", "2.84 (other info)", "2.84 (2.84)"] {
        setup.version(version);
        assert!(setup.client().test().await.is_empty(), "{version}");
    }

    setup.version("3.0.6");
    setup.tv_category();
    setup.tv_directory();
    let failures = setup.client().test().await;
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert_eq!(
        failures[0].message, "Cannot use Category and Directory",
        "{failures:?}"
    );

    setup.version("4.0.6");
    assert!(setup.client().test().await.is_empty(), "allowed on 4.0");

    setup.version("2.30");
    let failures = setup.client().test().await;
    assert_eq!(
        failures[0].message,
        "Transmission version should be at least 2.40. Version reported is 2.30",
        "{failures:?}"
    );

    setup.version("4.0.6");
    setup.with_fake(|fake| fake.credentials = Some(("admin".to_owned(), "pass".to_owned())));
    let failures = setup.client().test().await;
    assert_eq!(failures[0].property_name, "Username", "{failures:?}");
    assert_eq!(
        failures[0].message, "Authentication Failure",
        "{failures:?}"
    );
    setup.settings.insert("username".to_owned(), json!("admin"));
    setup.settings.insert("password".to_owned(), json!("pass"));
    assert!(setup.client().test().await.is_empty(), "right credentials");

    setup.settings.insert("port".to_owned(), json!(1));
    let failures = setup.client().test().await;
    assert_eq!(failures[0].property_name, "Host", "{failures:?}");
    assert_eq!(
        failures[0].message, "Unable to connect to Transmission",
        "{failures:?}"
    );
}

#[tokio::test]
async fn add_sends_the_indexer_seed_goals() {
    let setup = Setup::new().await;
    setup.client().add(&add_request()).await.expect("added");
    assert!(
        setup.calls("torrent-set").is_empty(),
        "no goals, nothing sent"
    );
    let mut request = add_request();
    request.seed = SeedGoal {
        ratio: Some(1.5),
        idle_minutes: Some(120),
    };
    setup.client().add(&request).await.expect("added");
    let set = setup.calls("torrent-set");
    assert_eq!(set.len(), 1, "{set:?}");
    assert_eq!(
        set[0]["ids"],
        json!(["cbc2f069fe8bb2f544eae707d75bcd3de9dcf951"])
    );
    assert_eq!(set[0]["seedRatioLimit"], json!(1.5));
    assert_eq!(set[0]["seedRatioMode"], json!(1));
    assert_eq!(set[0]["seedIdleLimit"], json!(120));
    assert_eq!(set[0]["seedIdleMode"], json!(1));
}

#[tokio::test]
async fn folders_are_the_set_ones_and_the_incomplete_folder() {
    // Nothing set: Transmission's own folder holds everything, so no
    // folder counts as Denkeeper's.
    let setup = Setup::new().await;
    setup.torrents(vec![queued()]);
    let folders = setup.client().folders().await.expect("folders");
    assert_eq!(folders.completed, None);
    assert_eq!(folders.incomplete, None, "the incomplete folder is off");
    assert_eq!(folders.all_names, [TITLE]);

    let mut setup = Setup::new().await;
    setup.tv_directory();
    setup.with_fake(|fake| {
        fake.config.insert(
            "incomplete-dir".to_owned(),
            json!("C:/Downloads/Incomplete"),
        );
        fake.config
            .insert("incomplete-dir-enabled".to_owned(), json!(true));
    });
    let folders = setup.client().folders().await.expect("folders");
    assert_eq!(
        folders.completed.as_deref(),
        Some("C:/Downloads/Finished/sonarr")
    );
    assert_eq!(
        folders.incomplete.as_deref(),
        Some("C:/Downloads/Incomplete")
    );

    // A category is a subfolder before Transmission 4, a label after.
    let mut setup = Setup::new().await;
    setup.tv_category();
    setup.version("3.00");
    let folders = setup.client().folders().await.expect("folders");
    assert_eq!(
        folders.completed.as_deref(),
        Some("C:/Downloads/Finished/transmission/sonarr")
    );
    setup.version("4.0.6");
    let folders = setup.client().folders().await.expect("folders");
    assert_eq!(folders.completed, None);
}

#[tokio::test]
async fn items_say_when_they_were_added_and_how_long_they_seeded() {
    let setup = Setup::new().await;
    let mut done = completed(&Completed::default());
    done["addedDate"] = json!(1_700_000_000);
    setup.torrents(vec![done, queued()]);
    let items = setup.client().items().await.expect("items");
    assert_eq!(
        items[0].added,
        Some(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000))
    );
    assert_eq!(
        items[0].seeding_time,
        Some(std::time::Duration::from_secs(3600))
    );
    assert_eq!(items[1].added, None, "0 means unknown");
}

#[tokio::test]
async fn other_labels_in_the_folder_are_foreign() {
    let mut setup = Setup::new().await;
    setup.tv_category();
    setup.tv_directory();
    let mut ours = completed(&Completed::default());
    ours["downloadDir"] = json!("C:/Downloads/Finished/sonarr");
    ours["labels"] = json!(["sonarr"]);
    let mut theirs = completed(&Completed::default());
    theirs["hashString"] = json!("OTHER");
    theirs["name"] = json!("Some.Movie.2024");
    theirs["downloadDir"] = json!("C:/Downloads/Finished/sonarr");
    theirs["labels"] = json!(["radarr"]);
    let mut elsewhere = theirs.clone();
    elsewhere["hashString"] = json!("ELSEWHERE");
    elsewhere["downloadDir"] = json!("C:/Downloads/Finished/movies");
    setup.torrents(vec![ours, theirs, elsewhere]);
    let folders = setup.client().folders().await.expect("folders");
    assert_eq!(folders.foreign_in_completed, ["Some.Movie.2024"]);
}
