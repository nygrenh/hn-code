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


def dev(name: str) -> dict[str, Any]:
    return {"name": name, "kind": "dev"}


class CrateGraphTests(unittest.TestCase):
    def test_dev_dependency_on_adapter_is_allowed(self) -> None:
        store = package("tau-session-sqlite", "crates/storage/session-sqlite")
        adapter = package("tau-blobs-fs", "crates/blobs/blobs-fs")
        app = package("tau-session-runtime", "crates/application/session-runtime")
        app["dependencies"] = [dev("tau-session-sqlite"), dev("tau-blobs-fs")]
        self.assertEqual(check(store, adapter, app), [])

    def test_normal_dependency_next_to_dev_dependency_is_still_checked(self) -> None:
        store = package("tau-session-sqlite", "crates/storage/session-sqlite")
        app = package("tau-session-runtime", "crates/application/session-runtime")
        app["dependencies"] = [dev("tau-session-sqlite"), {"name": "tau-session-sqlite", "kind": None}]
        self.assertEqual(len(check(store, app)), 1)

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

    def test_client_cache_depending_on_application_or_core_storage_is_rejected(self) -> None:
        app = package("tau-master-runtime", "crates/application/master-runtime")
        session_db = package("tau-session-sqlite", "crates/storage/session-sqlite")
        master_db = package("tau-master-sqlite", "crates/storage/master-sqlite")
        for target in (app, session_db, master_db):
            cache = package("tau-client-cache-sqlite", "crates/storage/client-cache-sqlite", target["name"])
            self.assertEqual(len(check(target, cache)), 1, target["name"])

    def test_client_depending_on_application_or_core_storage_is_rejected(self) -> None:
        app = package("tau-master-runtime", "crates/application/master-runtime")
        session_db = package("tau-session-sqlite", "crates/storage/session-sqlite")
        master_db = package("tau-master-sqlite", "crates/storage/master-sqlite")
        for target in (app, session_db, master_db):
            runtime = package("tau-client-runtime", "crates/client/client-runtime", target["name"])
            self.assertEqual(len(check(target, runtime)), 1, target["name"])

    def test_gui_depending_on_application_or_core_storage_is_rejected(self) -> None:
        app = package("tau-master-runtime", "crates/application/master-runtime")
        session_db = package("tau-session-sqlite", "crates/storage/session-sqlite")
        for target in (app, session_db):
            gui = package("tau-gui", "crates/binaries/gui", target["name"])
            self.assertIn("client crates", check(target, gui)[0], target["name"])

    def test_gui_may_compose_client_crates(self) -> None:
        runtime = package("tau-client-runtime", "crates/client/client-runtime")
        state = package("tau-client-state", "crates/client/client-state")
        gui = package("tau-gui", "crates/binaries/gui", "tau-client-runtime", "tau-client-state")
        self.assertEqual(check(runtime, state, gui), [])

    def test_application_depending_on_tools_workspace_is_rejected(self) -> None:
        tools = package("tau-tools-workspace", "crates/agent/tools-workspace")
        app = package("tau-turn-engine", "crates/application/turn-engine", "tau-tools-workspace")
        master = package("tau-master", "crates/binaries/master", "tau-tools-workspace")
        self.assertEqual(len(check(tools, app)), 1)
        self.assertEqual(check(tools, master), [])

    def test_new_domain_and_storage_crates_conform(self) -> None:
        queue = package("tau-work-queue", "crates/domain/work-queue", "tau-id-base")
        catalog = package("tau-catalog", "crates/domain/catalog", "tau-id-base")
        base = package("tau-storage-base", "crates/storage/base/storage-base")
        master_db = package("tau-master-sqlite", "crates/storage/master-sqlite", "tau-catalog", "tau-storage-base")
        session_db = package("tau-session-sqlite", "crates/storage/session-sqlite", "tau-session", "tau-work-queue")
        session = package("tau-session", "crates/domain/session", "tau-work-queue")
        self.assertEqual(check(BASE, queue, catalog, base, master_db, session_db, session), [])

    def test_client_state_forbidden_dependencies_are_rejected(self) -> None:
        for name in ("tau-crypto", "tau-key-store", "tau-secure-channel", "tau-transport-client", "tau-transport-base"):
            state = package("tau-client-state", "crates/client/client-state", name)
            self.assertIn("sans-I/O", check(state)[0], name)

    def test_wire_to_domain_conversion_is_confined(self) -> None:
        protocol = package("tau-protocol", "crates/protocol/protocol")
        for path, name in (
            ("application/master-endpoint", "tau-master-endpoint"),
            ("client/client-state", "tau-client-state"),
        ):
            ok = package(name, f"crates/{path}", "tau-protocol", "tau-session")
            self.assertEqual(check(protocol, SESSION, BASE, ok), [], name)
        bad = package("tau-master-runtime", "crates/application/master-runtime", "tau-protocol", "tau-catalog")
        self.assertIn("wire-to-domain", check(protocol, bad)[0])

    def test_application_may_use_protocol_without_domain_types(self) -> None:
        protocol = package("tau-protocol", "crates/protocol/protocol")
        app = package("tau-master-endpoint", "crates/application/master-endpoint", "tau-protocol")
        self.assertEqual(check(protocol, app), [])

    def test_application_depending_on_storage_adapter_is_rejected(self) -> None:
        for target in ("tau-session-sqlite", "tau-master-sqlite"):
            store = package(target, f"crates/storage/{target[4:]}")
            app = package("tau-master-runtime", "crates/application/master-runtime", target)
            self.assertEqual(len(check(store, app)), 1, target)

    def test_master_binary_must_not_use_wire_codec_or_sqlx(self) -> None:
        for dep in ("sqlx", "tau-protocol", "tau-codec-json", "tau-codec-postcard"):
            master = package("tau-master", "crates/binaries/master", dep)
            self.assertEqual(len(check(master, package(dep, "crates/protocol/x"))), 1, dep)

    def test_master_binary_may_compose_runtime_and_adapters(self) -> None:
        endpoint = package("tau-master-endpoint", "crates/application/master-endpoint")
        db = package("tau-master-sqlite", "crates/storage/master-sqlite")
        master = package("tau-master", "crates/binaries/master", "tau-master-endpoint", "tau-master-sqlite")
        self.assertEqual(check(endpoint, db, master), [])

    def test_non_member_packages_are_ignored(self) -> None:
        metadata = {
            "workspace_root": ROOT,
            "workspace_members": [],
            "packages": [package("tau-protocol", "crates/protocol/protocol", "tau-session"), SESSION],
        }
        self.assertEqual(violations(load_crates(metadata)), [])


if __name__ == "__main__":
    unittest.main()
