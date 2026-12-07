//! Project rename and archive end to end: real `hn-code-master` and `hn-code` processes.

use crate::common::{Dirs, repo};
use crate::e2e::pair;

#[tokio::test(flavor = "multi_thread")]
async fn a_project_is_renamed_and_archived_once_its_session_is_archived() {
    let dirs = Dirs::new();
    let master = dirs.start_master("master").await;
    assert_eq!(pair(&dirs).await.code, 0, "{}", dirs.logs());

    let repo = repo(&dirs);
    let added = dirs
        .cli(
            &["--json", "projects", "add", "repo", repo.to_str().unwrap()],
            "",
        )
        .await
        .json();
    let project = added["project"]["id"].as_str().unwrap().to_owned();
    let revision = added["project"]["revision"].as_u64().unwrap();

    let renamed = dirs
        .cli(&["--json", "projects", "rename", &project, "renamed"], "")
        .await
        .json();
    assert_eq!(renamed["project"]["name"], "renamed");
    assert_eq!(renamed["project"]["revision"], revision + 1);

    let session = dirs
        .cli(&["--json", "sessions", "new", "--project", &project], "")
        .await
        .json();
    let session = session["session"]["id"].as_str().unwrap().to_owned();

    let refused = dirs
        .cli(&["--json", "projects", "archive", &project], "")
        .await;
    assert_eq!(refused.code, 12, "{refused:?}");

    let archived = dirs
        .cli(&["--json", "sessions", "archive", &session], "")
        .await;
    assert_eq!(archived.code, 0, "{archived:?}");
    let archived = dirs
        .cli(&["--json", "projects", "archive", &project], "")
        .await
        .json();
    assert_eq!(archived["project"]["archived"], true);
    assert_eq!(archived["project"]["name"], "renamed");

    let active = dirs.cli(&["--json", "projects", "ls"], "").await.json();
    assert!(
        active["projects"].as_array().unwrap().is_empty(),
        "{active}"
    );
    let all = dirs
        .cli(&["--json", "projects", "ls", "--archived"], "")
        .await
        .json();
    assert_eq!(all["projects"][0]["id"], project.as_str(), "{all}");

    let status = master.terminate().await;
    assert!(status.success(), "{status}: {}", dirs.logs());
}
