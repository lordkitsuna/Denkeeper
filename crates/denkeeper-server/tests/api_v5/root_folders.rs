//! Root folders.

use axum::http::StatusCode;
use denkeeper_db::library;
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::SPEC;
use crate::common::{app, first_validation_failure, library_with_show, send};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn root_folders_add_list_get_and_delete(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let show = library_with_show(&pool).await;
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().to_str().unwrap().to_owned();
    std::fs::create_dir_all(disk.path().join("a/Possible Agents")).unwrap();
    std::fs::create_dir(disk.path().join("Unknown Show")).unwrap();
    sqlx::query("UPDATE series SET path = $1 WHERE id = $2")
        .bind(format!("{root}/a/Possible Agents"))
        .bind(show.series)
        .execute(&pool)
        .await
        .unwrap();
    let app = app(pool.clone());

    // Case-insensitive body, trailing slash cleaned.
    let posted = send(
        &app,
        "POST",
        "/api/v5/rootfolder",
        Some(json!({"PATH": format!("{root}/")})),
    )
    .await;
    assert_eq!(posted.status, StatusCode::CREATED, "{}", posted.body);
    spec.check("post", "/api/v5/rootfolder", posted.status, &posted.body);
    let id = posted.body["id"].as_i64().unwrap();
    assert_eq!(
        posted.location.as_deref(),
        Some(format!("/api/v5/rootfolder/{id}").as_str())
    );
    assert_eq!(posted.body["path"], root.as_str());
    assert_eq!(posted.body["accessible"], true);
    assert_eq!(posted.body["isEmpty"], false);
    assert!(
        posted.body["freeSpace"].as_i64().unwrap() > 0,
        "the root folder reports its free space: {}",
        posted.body
    );
    let unmapped: Vec<&str> = posted.body["unmappedFolders"]
        .as_array()
        .unwrap()
        .iter()
        .map(|folder| folder["name"].as_str().unwrap())
        .collect();
    assert_eq!(unmapped, vec!["a", "Unknown Show"], "sorted ignoring case");
    assert_eq!(
        posted.body["unmappedFolders"][1]["path"],
        format!("{root}/Unknown Show")
    );
    assert_eq!(
        posted.body["unmappedFolders"][1]["relativePath"],
        "Unknown Show"
    );

    // Free space moves between calls; everything else must match.
    let without_space = |folder: &Value| {
        let mut folder = folder.clone();
        let object = folder.as_object_mut().unwrap();
        object.remove("freeSpace");
        object.remove("totalSpace");
        folder
    };
    let list = send(&app, "GET", "/api/v5/rootfolder", None).await;
    spec.check("get", "/api/v5/rootfolder", list.status, &list.body);
    assert_eq!(list.body.as_array().map(Vec::len), Some(1));
    assert_eq!(without_space(&list.body[0]), without_space(&posted.body));
    let one = send(
        &app,
        "GET",
        &format!("/api/v5/rootfolder/{id}?timeout=false"),
        None,
    )
    .await;
    spec.check("get", "/api/v5/rootfolder/{id}", one.status, &one.body);
    assert_eq!(without_space(&one.body), without_space(&posted.body));

    let series = send(
        &app,
        "GET",
        &format!("/api/v5/series/{}", show.series),
        None,
    )
    .await;
    assert_eq!(
        series.body["rootFolderPath"],
        root.as_str(),
        "the root folder holding the series"
    );

    let deleted = send(&app, "DELETE", &format!("/api/v5/rootfolder/{id}"), None).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    spec.check(
        "delete",
        "/api/v5/rootfolder/{id}",
        deleted.status,
        &deleted.body,
    );
    let missing = send(&app, "GET", &format!("/api/v5/rootfolder/{id}"), None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    spec.check(
        "get",
        "/api/v5/rootfolder/{id}",
        missing.status,
        &missing.body,
    );
    let series = send(
        &app,
        "GET",
        &format!("/api/v5/series/{}", show.series),
        None,
    )
    .await;
    assert_eq!(
        series.status,
        StatusCode::OK,
        "series survive their root folder"
    );
    assert_eq!(
        series.body["rootFolderPath"],
        format!("{root}/a"),
        "without a root folder, the series folder's parent"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn root_folder_paths_are_validated_in_upstream_order(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().to_str().unwrap().to_owned();
    let app = app(pool.clone());
    let failure = |path: Value| {
        let app = app.clone();
        async move {
            let reply = send(
                &app,
                "POST",
                "/api/v5/rootfolder",
                Some(json!({"path": path})),
            )
            .await;
            assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{}", reply.body);
            reply.body
        }
    };

    for (path, code, message) in [
        (
            json!("relative/tv"),
            "PathValidator",
            "Invalid Path: 'relative/tv'".to_owned(),
        ),
        (json!(null), "PathValidator", "Invalid Path: ''".to_owned()),
        (
            json!(format!("{root}/../x")),
            "PathValidator",
            format!("Invalid Path: '{root}/../x'"),
        ),
        (
            json!(format!("{root}/nope")),
            "PathExistsValidator",
            format!("Path '{root}/nope' does not exist"),
        ),
        (
            json!("/usr/bin"),
            "SystemFolderValidator",
            "Path '/usr/bin' is set to system folder /usr/bin".to_owned(),
        ),
    ] {
        let body = failure(path).await;
        let first = first_validation_failure(spec, &body);
        assert_eq!(first["propertyName"], "Path");
        assert_eq!(first["errorCode"], code, "{body}");
        assert_eq!(first["errorMessage"], message.as_str());
    }

    let added = send(
        &app,
        "POST",
        "/api/v5/rootfolder",
        Some(json!({"path": root})),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED);
    let again = failure(json!(format!("{root}//"))).await;
    let first = first_validation_failure(spec, &again);
    assert_eq!(first["errorCode"], "RootFolderValidator");
    assert_eq!(
        first["errorMessage"],
        format!("Path '{root}' is already configured as a root folder")
    );

    // A root folder that went away is listed as inaccessible, not an error.
    library::insert_root_folder(&pool, &format!("{root}/gone"))
        .await
        .unwrap();
    let list = send(&app, "GET", "/api/v5/rootfolder", None).await;
    assert_eq!(list.status, StatusCode::OK);
    spec.check("get", "/api/v5/rootfolder", list.status, &list.body);
    let gone = list
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|folder| folder["path"] == format!("{root}/gone"))
        .unwrap();
    assert_eq!(gone["accessible"], false);
    assert!(gone.get("freeSpace").is_none(), "{gone}");
    assert_eq!(gone["unmappedFolders"], json!([]));
}
