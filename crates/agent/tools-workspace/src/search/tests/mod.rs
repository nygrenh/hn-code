#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use folder::{FileLimits, LocalWorkspaceHandle, WorkspacePath};

use super::{
    DEFAULT_MATCHES, MAX_MATCHES, SCHEMA,
    scan::{Keep, Search, compile},
};
use crate::{bounded::Stop, walk::walk};

#[test]
fn the_schema_names_the_match_bounds() {
    let expected = format!(r#""minimum":1,"maximum":{MAX_MATCHES},"default":{DEFAULT_MATCHES}"#);
    assert!(SCHEMA.contains(&expected), "{SCHEMA}");
}

/// A count cut by the deadline says so and never looks like a total.
#[test]
fn a_count_stopped_by_the_deadline_is_truncated() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/search");
    let workspace = LocalWorkspaceHandle::open(&root, FileLimits::DEFAULT).unwrap();
    let listing = walk(&workspace, &WorkspacePath::root(), false).unwrap();
    let matcher = compile("search", true).unwrap();
    let search = Search {
        workspace: &workspace,
        matcher: &matcher,
        keep: Keep::Count,
        stop: &Stop::expired(),
    };
    let file = WorkspacePath::new("mod.rs").unwrap();
    for (found, advice) in [
        (search.walked(&listing, None), "set path to a subfolder"),
        (search.named(&file), "search again"),
    ] {
        let found = found.unwrap();
        assert_eq!((found.total(), found.reason()), (None, Some("stopped")));
        assert!(found.header().contains("stopped early"));
        assert!(found.header().ends_with(advice), "{}", found.header());
    }
}
