from __future__ import annotations

import unittest
from typing import Any

from scripts.check_crate_graph import load_crates, violations

ROOT = "/ws"


def package(name: str, path: str, *deps: str) -> dict[str, Any]:
    return {
        "id": name,
        "name": name,
        "manifest_path": f"{ROOT}/{path}/Cargo.toml",
        "dependencies": [{"name": dep} for dep in deps],
    }


def check(*packages: dict[str, Any]) -> list[str]:
    metadata = {
        "workspace_root": ROOT,
        "workspace_members": [p["id"] for p in packages],
        "packages": list(packages),
    }
    return violations(load_crates(metadata))


BASE = package("tau-id-base", "crates/foundation/base/id-base")
SESSION = package("tau-session", "crates/domain/session", "tau-id-base")
MASTER = package("tau-master", "crates/binaries/master", "tau-session")


class CrateGraphTests(unittest.TestCase):
    def test_conforming_graph_has_no_violations(self) -> None:
        protocol = package("tau-protocol", "crates/protocol/protocol", "tau-id-base", "serde")
        self.assertEqual(check(BASE, SESSION, MASTER, protocol), [])

    def test_protocol_depending_on_domain_is_rejected(self) -> None:
        protocol = package("tau-protocol", "crates/protocol/protocol", "tau-session")
        self.assertEqual(len(check(BASE, SESSION, protocol)), 1)

    def test_codec_depending_on_storage_is_rejected(self) -> None:
        store = package("tau-session-sqlite", "crates/storage/session-sqlite")
        codec = package("tau-codec-json", "crates/protocol/codec-json", "tau-session-sqlite")
        self.assertEqual(len(check(store, codec)), 1)

    def test_depending_on_binary_crate_is_rejected(self) -> None:
        user = package("tau-agent", "crates/agent/agent", "tau-master")
        self.assertIn("binary", check(BASE, SESSION, MASTER, user)[0])

    def test_binary_depending_on_sqlx_is_rejected(self) -> None:
        master = package("tau-master", "crates/binaries/master", "sqlx")
        self.assertIn("sqlx", check(master)[0])

    def test_process_base_is_not_treated_as_a_binary(self) -> None:
        process = package("tau-process-base", "crates/binaries/base/process-base", "sqlx")
        user = package("tau-agent", "crates/agent/agent", "tau-process-base")
        self.assertEqual(check(process, user), [])

    def test_domain_may_only_use_event_records_from_protocol(self) -> None:
        records = package("tau-event-records", "crates/protocol/event-records")
        protocol = package("tau-protocol", "crates/protocol/protocol")
        log = package("tau-event-log", "crates/domain/event-log", "tau-event-records")
        self.assertEqual(check(records, log), [])
        bad = package("tau-event-log", "crates/domain/event-log", "tau-protocol")
        self.assertEqual(len(check(protocol, bad)), 1)

    def test_application_depending_on_adapter_is_rejected(self) -> None:
        adapter = package("tau-worktree-git", "crates/workspace/worktree-git")
        app = package("tau-session-runtime", "crates/application/session-runtime", "tau-worktree-git")
        self.assertEqual(len(check(adapter, app)), 1)

    def test_client_state_depending_on_tokio_is_rejected(self) -> None:
        state = package("tau-client-state", "crates/client/client-state", "tokio")
        self.assertIn("sans-I/O", check(state)[0])

    def test_core_depending_on_client_crate_is_rejected(self) -> None:
        state = package("tau-client-state", "crates/client/client-state")
        app = package("tau-master-runtime", "crates/application/master-runtime", "tau-client-state")
        cache = package("tau-client-cache-sqlite", "crates/storage/client-cache-sqlite", "tau-client-state")
        self.assertEqual(len(check(state, app)), 1)
        self.assertEqual(check(state, cache), [])

    def test_non_member_packages_are_ignored(self) -> None:
        metadata = {
            "workspace_root": ROOT,
            "workspace_members": [],
            "packages": [package("tau-protocol", "crates/protocol/protocol", "tau-session"), SESSION],
        }
        self.assertEqual(violations(load_crates(metadata)), [])


if __name__ == "__main__":
    unittest.main()
