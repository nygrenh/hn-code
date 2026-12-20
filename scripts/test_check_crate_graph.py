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


BASE = package("hn-code-id-base", "crates/foundation/base/id-base")
SESSION = package("hn-code-session", "crates/domain/session", "hn-code-id-base")
MASTER = package("hn-code-master", "crates/binaries/master", "hn-code-session")


def dev(name: str) -> dict[str, Any]:
    return {"name": name, "kind": "dev"}


class CrateGraphTests(unittest.TestCase):
    def test_dev_dependency_on_adapter_is_allowed(self) -> None:
        store = package("hn-code-session-sqlite", "crates/storage/session-sqlite")
        adapter = package("hn-code-blobs-fs", "crates/blobs/blobs-fs")
        app = package("hn-code-session-runtime", "crates/application/session-runtime")
        app["dependencies"] = [dev("hn-code-session-sqlite"), dev("hn-code-blobs-fs")]
        self.assertEqual(check(store, adapter, app), [])

    def test_normal_dependency_next_to_dev_dependency_is_still_checked(self) -> None:
        store = package("hn-code-session-sqlite", "crates/storage/session-sqlite")
        app = package("hn-code-session-runtime", "crates/application/session-runtime")
        app["dependencies"] = [dev("hn-code-session-sqlite"), {"name": "hn-code-session-sqlite", "kind": None}]
        self.assertEqual(len(check(store, app)), 1)

    def test_conforming_graph_has_no_violations(self) -> None:
        protocol = package("hn-code-protocol", "crates/protocol/protocol", "hn-code-id-base", "serde")
        self.assertEqual(check(BASE, SESSION, MASTER, protocol), [])

    def test_protocol_depending_on_domain_is_rejected(self) -> None:
        protocol = package("hn-code-protocol", "crates/protocol/protocol", "hn-code-session")
        self.assertEqual(len(check(BASE, SESSION, protocol)), 1)

    def test_codec_depending_on_storage_is_rejected(self) -> None:
        store = package("hn-code-session-sqlite", "crates/storage/session-sqlite")
        codec = package("hn-code-codec-json", "crates/protocol/codec-json", "hn-code-session-sqlite")
        self.assertEqual(len(check(store, codec)), 1)

    def test_depending_on_binary_crate_is_rejected(self) -> None:
        user = package("hn-code-agent", "crates/agent/agent", "hn-code-master")
        self.assertIn("binary", check(BASE, SESSION, MASTER, user)[0])

    def test_binary_depending_on_sqlx_is_rejected(self) -> None:
        master = package("hn-code-master", "crates/binaries/master", "sqlx")
        self.assertIn("sqlx", check(master)[0])

    def test_process_base_is_not_treated_as_a_binary(self) -> None:
        process = package("hn-code-process-base", "crates/binaries/base/process-base", "sqlx")
        user = package("hn-code-agent", "crates/agent/agent", "hn-code-process-base")
        self.assertEqual(check(process, user), [])

    def test_domain_may_only_use_event_records_from_protocol(self) -> None:
        records = package("hn-code-event-records", "crates/protocol/event-records")
        protocol = package("hn-code-protocol", "crates/protocol/protocol")
        log = package("hn-code-event-log", "crates/domain/event-log", "hn-code-event-records")
        self.assertEqual(check(records, log), [])
        bad = package("hn-code-event-log", "crates/domain/event-log", "hn-code-protocol")
        self.assertEqual(len(check(protocol, bad)), 1)

    def test_script_frames_and_adapter_have_private_consumers(self) -> None:
        frames = package("hn-code-agent-frame-protocol", "crates/agent/frame-protocol")
        adapter = package("hn-code-agent-script", "crates/agent/agent-script", frames["name"])
        helper = package("hn-code-script-host", "crates/binaries/script-host", frames["name"])
        master = package("hn-code-master", "crates/binaries/master", adapter["name"])
        self.assertEqual(check(frames, adapter, helper, master), [])
        engine = package("hn-code-turn-engine", "crates/application/turn-engine", frames["name"], adapter["name"])
        self.assertEqual(len(check(frames, adapter, engine)), 2)
        bad = package("hn-code-master", "crates/binaries/master", helper["name"])
        self.assertIn("binary", check(frames, helper, bad)[0])

    def test_application_depending_on_adapter_is_rejected(self) -> None:
        adapter = package("hn-code-folder-git", "crates/workspace/folder-git")
        app = package("hn-code-session-runtime", "crates/application/session-runtime", "hn-code-folder-git")
        self.assertEqual(len(check(adapter, app)), 1)

    def test_client_state_depending_on_tokio_is_rejected(self) -> None:
        state = package("hn-code-client-state", "crates/client/client-state", "tokio")
        self.assertIn("sans-I/O", check(state)[0])

    def test_core_depending_on_client_crate_is_rejected(self) -> None:
        state = package("hn-code-client-state", "crates/client/client-state")
        app = package("hn-code-master-runtime", "crates/application/master-runtime", "hn-code-client-state")
        cache = package("hn-code-client-cache-sqlite", "crates/storage/client-cache-sqlite", "hn-code-client-state")
        self.assertEqual(len(check(state, app)), 1)
        self.assertEqual(check(state, cache), [])

    def test_client_cache_depending_on_application_or_core_storage_is_rejected(self) -> None:
        app = package("hn-code-master-runtime", "crates/application/master-runtime")
        session_db = package("hn-code-session-sqlite", "crates/storage/session-sqlite")
        master_db = package("hn-code-master-sqlite", "crates/storage/master-sqlite")
        for target in (app, session_db, master_db):
            cache = package("hn-code-client-cache-sqlite", "crates/storage/client-cache-sqlite", target["name"])
            self.assertEqual(len(check(target, cache)), 1, target["name"])

    def test_client_depending_on_application_or_core_storage_is_rejected(self) -> None:
        app = package("hn-code-master-runtime", "crates/application/master-runtime")
        session_db = package("hn-code-session-sqlite", "crates/storage/session-sqlite")
        master_db = package("hn-code-master-sqlite", "crates/storage/master-sqlite")
        for target in (app, session_db, master_db):
            runtime = package("hn-code-client-runtime", "crates/client/client-runtime", target["name"])
            self.assertEqual(len(check(target, runtime)), 1, target["name"])

    def test_gui_depending_on_application_or_core_storage_is_rejected(self) -> None:
        app = package("hn-code-master-runtime", "crates/application/master-runtime")
        session_db = package("hn-code-session-sqlite", "crates/storage/session-sqlite")
        for target in (app, session_db):
            gui = package("hn-code-gui", "crates/binaries/gui", target["name"])
            self.assertIn("client crates", check(target, gui)[0], target["name"])

    def test_gui_may_compose_client_crates(self) -> None:
        runtime = package("hn-code-client-runtime", "crates/client/client-runtime")
        state = package("hn-code-client-state", "crates/client/client-state")
        gui = package("hn-code-gui", "crates/binaries/gui", "hn-code-client-runtime", "hn-code-client-state")
        self.assertEqual(check(runtime, state, gui), [])

    def test_application_depending_on_tools_workspace_is_rejected(self) -> None:
        tools = package("hn-code-tools-workspace", "crates/agent/tools-workspace")
        app = package("hn-code-turn-engine", "crates/application/turn-engine", "hn-code-tools-workspace")
        master = package("hn-code-master", "crates/binaries/master", "hn-code-tools-workspace")
        self.assertEqual(len(check(tools, app)), 1)
        self.assertEqual(check(tools, master), [])

    def test_new_domain_and_storage_crates_conform(self) -> None:
        queue = package("hn-code-work-queue", "crates/domain/work-queue", "hn-code-id-base")
        catalog = package("hn-code-catalog", "crates/domain/catalog", "hn-code-id-base")
        base = package("hn-code-storage-base", "crates/storage/base/storage-base")
        master_db = package("hn-code-master-sqlite", "crates/storage/master-sqlite", "hn-code-catalog", "hn-code-storage-base")
        session_db = package("hn-code-session-sqlite", "crates/storage/session-sqlite", "hn-code-session", "hn-code-work-queue")
        session = package("hn-code-session", "crates/domain/session", "hn-code-work-queue")
        self.assertEqual(check(BASE, queue, catalog, base, master_db, session_db, session), [])

    def test_client_state_forbidden_dependencies_are_rejected(self) -> None:
        for name in ("hn-code-crypto", "hn-code-key-store", "hn-code-secure-channel", "hn-code-transport-client", "hn-code-transport-base"):
            state = package("hn-code-client-state", "crates/client/client-state", name)
            self.assertIn("sans-I/O", check(state)[0], name)

    def test_wire_to_domain_conversion_is_confined(self) -> None:
        protocol = package("hn-code-protocol", "crates/protocol/protocol")
        for path, name in (
            ("application/master-endpoint", "hn-code-master-endpoint"),
            ("client/client-state", "hn-code-client-state"),
        ):
            ok = package(name, f"crates/{path}", "hn-code-protocol", "hn-code-session")
            self.assertEqual(check(protocol, SESSION, BASE, ok), [], name)
        bad = package("hn-code-master-runtime", "crates/application/master-runtime", "hn-code-protocol", "hn-code-catalog")
        self.assertIn("wire-to-domain", check(protocol, bad)[0])

    def test_application_may_use_protocol_without_domain_types(self) -> None:
        protocol = package("hn-code-protocol", "crates/protocol/protocol")
        app = package("hn-code-master-endpoint", "crates/application/master-endpoint", "hn-code-protocol")
        self.assertEqual(check(protocol, app), [])

    def test_application_depending_on_storage_adapter_is_rejected(self) -> None:
        for target in ("hn-code-session-sqlite", "hn-code-master-sqlite"):
            store = package(target, f"crates/storage/{target[4:]}")
            app = package("hn-code-master-runtime", "crates/application/master-runtime", target)
            self.assertEqual(len(check(store, app)), 1, target)

    def test_master_binary_must_not_use_wire_codec_or_sqlx(self) -> None:
        for dep in ("sqlx", "hn-code-protocol", "hn-code-codec-json", "hn-code-codec-postcard"):
            master = package("hn-code-master", "crates/binaries/master", dep)
            self.assertEqual(len(check(master, package(dep, "crates/protocol/x"))), 1, dep)

    def test_master_binary_may_compose_runtime_and_adapters(self) -> None:
        endpoint = package("hn-code-master-endpoint", "crates/application/master-endpoint")
        db = package("hn-code-master-sqlite", "crates/storage/master-sqlite")
        master = package("hn-code-master", "crates/binaries/master", "hn-code-master-endpoint", "hn-code-master-sqlite")
        self.assertEqual(check(endpoint, db, master), [])

    def test_non_member_packages_are_ignored(self) -> None:
        metadata = {
            "workspace_root": ROOT,
            "workspace_members": [],
            "packages": [package("hn-code-protocol", "crates/protocol/protocol", "hn-code-session"), SESSION],
        }
        self.assertEqual(violations(load_crates(metadata)), [])


if __name__ == "__main__":
    unittest.main()
