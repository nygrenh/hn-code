#!/usr/bin/env python3
"""Enforce hn-code's crate dependency direction (S3-1 §4.2, AGENTS A-3) via cargo metadata."""

from __future__ import annotations

import json
import subprocess
import sys
from dataclasses import dataclass
from pathlib import PurePosixPath
from typing import Any

# Protocol-category crates domain crates may depend on (canonical event bytes).
DOMAIN_ALLOWED_PROTOCOL = frozenset({"hn-code-event-records"})
# Concrete adapters only binaries may compose.
ADAPTERS = frozenset(
    {
        "hn-code-agent-openai",
        "hn-code-agent-script",
        "hn-code-agent-openrouter",
        "hn-code-blobs-fs",
        "hn-code-env-nix",
        "hn-code-exec-local",
        "hn-code-folder-git",
        "hn-code-tools-workspace",
    }
)
# Direct dependencies hn-code-client-state must not have (sans-I/O).
CLIENT_STATE_FORBIDDEN = frozenset(
    {
        "tokio",
        "hn-code-crypto",
        "hn-code-crypto-base",
        "hn-code-key-store",
        "hn-code-secure-channel",
        "hn-code-transport-base",
        "hn-code-transport-client",
        "hn-code-transport-server",
    }
)
# Domain crates whose wire conversion lives only in WIRE_CONVERSION_CRATES.
DOMAIN_TYPE_CRATES = frozenset({"hn-code-session", "hn-code-catalog", "hn-code-work-queue"})
# The only crates that may combine protocol DTOs with domain types.
WIRE_CONVERSION_CRATES = frozenset({"hn-code-master-endpoint", "hn-code-client-state"})
# Wire and codec crates the master binary must leave to master-endpoint.
MASTER_BINARY_FORBIDDEN = frozenset({"sqlx", "hn-code-protocol", "hn-code-codec-json", "hn-code-codec-postcard"})
# Client binaries that follow the client-crate dependency rules.
CLIENT_BINARIES = frozenset({"hn-code-gui"})
# Core-side storage adapters client crates must not use.
CORE_STORAGE = frozenset({"hn-code-session-sqlite", "hn-code-master-sqlite"})
# Storage adapters whose port lives in client-state.
CLIENT_PORT_STORAGE = frozenset({"hn-code-client-cache-sqlite"})


@dataclass(frozen=True)
class Crate:
    name: str
    category: str
    is_base: bool
    deps: frozenset[str]

    @property
    def is_binary(self) -> bool:
        return self.category == "binaries" and not self.is_base


def classify(manifest: str, root: str) -> tuple[str, bool]:
    """Return (category, is_base) from `crates/<cat>/[base/]<crate>/Cargo.toml`."""
    parts = PurePosixPath(manifest).relative_to(root).parts
    if len(parts) < 3 or parts[0] != "crates":
        return ("other", False)
    return (parts[1], parts[2] == "base")


def load_crates(metadata: dict[str, Any]) -> dict[str, Crate]:
    root = metadata["workspace_root"]
    members = set(metadata["workspace_members"])
    crates: dict[str, Crate] = {}
    for package in metadata["packages"]:
        if package["id"] not in members:
            continue
        category, is_base = classify(package["manifest_path"], root)
        # Tests may use concrete adapters, so dev-dependencies are exempt from every rule.
        deps = frozenset(
            dep["name"] for dep in package["dependencies"] if dep.get("kind") != "dev"
        )
        crates[package["name"]] = Crate(package["name"], category, is_base, deps)
    return crates


def violations(crates: dict[str, Crate]) -> list[str]:
    found: list[str] = []
    for crate in sorted(crates.values(), key=lambda c: c.name):
        for dep_name in sorted(crate.deps):
            dep = crates.get(dep_name)
            reason = _violation(crate, dep_name, dep)
            if reason is not None:
                found.append(f"{crate.name} -> {dep_name}: {reason}")
    return found


def _violation(crate: Crate, dep_name: str, dep: Crate | None) -> str | None:
    if (
        crate.name not in WIRE_CONVERSION_CRATES
        and dep_name == "hn-code-protocol"
        and crate.deps & DOMAIN_TYPE_CRATES
    ):
        return "wire-to-domain conversion lives only in master-endpoint and client-state"
    if dep_name == "hn-code-agent-frame-protocol" and crate.name not in {"hn-code-agent-script", "hn-code-script-host"}:
        return "script frames are private to the script adapter and helper"
    if dep_name == "hn-code-agent-script" and crate.name != "hn-code-master":
        return "only the master composes the script adapter"
    if crate.is_binary and dep_name == "sqlx":
        return "binaries must not depend on sqlx directly"
    if crate.name == "hn-code-master" and dep_name in MASTER_BINARY_FORBIDDEN:
        return "the master binary only composes; wire, codec and sqlx use belong in library crates"
    if crate.name == "hn-code-client-state" and dep_name in CLIENT_STATE_FORBIDDEN:
        return "client-state is sans-I/O"
    if dep is None:
        return None
    if dep.is_binary:
        return "no crate may depend on a binary crate"
    if crate.category == "protocol" and dep.category in {"domain", "application", "storage", "client", "binaries"} and not dep.is_base:
        return "protocol crates must not depend on domain, application, storage, client or binary crates"
    if crate.category == "domain" and dep.category == "protocol" and dep.name not in DOMAIN_ALLOWED_PROTOCOL:
        return "domain crates may only use the event-records protocol crate"
    if crate.category == "application" and (dep.name in ADAPTERS or (dep.category == "storage" and not dep.is_base)):
        return "application crates must not depend on concrete adapters"
    if (crate.category == "client" or crate.name in CLIENT_BINARIES) and (
        dep.category == "application" or dep.name in CORE_STORAGE
    ):
        return "client crates must not depend on application crates or core storage adapters"
    if crate.category == "storage" and dep.category == "application":
        return "storage adapters must not depend on application crates"
    if crate.name in CLIENT_PORT_STORAGE and dep.name in CORE_STORAGE:
        return "the client cache adapter must not depend on core storage adapters"
    if dep.category == "client" and crate.category not in {"client", "binaries"} and crate.name not in CLIENT_PORT_STORAGE:
        return "core crates must not depend on client crates"
    return None


def main() -> int:
    output = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--no-deps", "--locked"],
        check=True,
        capture_output=True,
        text=True,
    ).stdout
    found = violations(load_crates(json.loads(output)))
    for line in found:
        print(f"crate graph violation: {line}", file=sys.stderr)
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())
