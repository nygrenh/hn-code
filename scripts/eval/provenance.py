"""What an evaluation ran on, so a result can be reproduced or compared."""

from __future__ import annotations

import hashlib
import json
import os
import platform
import subprocess
import urllib.error
import urllib.request
from pathlib import Path

from scripts.eval.tasks import fixtures_digest

REPO = Path(__file__).resolve().parents[2]
BINARIES = ("hn-code-master", "hn-code", "hn-code-script-host")


def sha256(path: Path) -> str:
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def harness() -> dict[str, object]:
    lock = REPO / "flake.lock"
    nixpkgs = json.loads(lock.read_text())["nodes"]["nixpkgs"]["locked"]["rev"]
    return {
        "revision": _output("git", "rev-parse", "HEAD"),
        "modified": bool(_output("git", "status", "--porcelain")),
        "flake_lock_sha256": sha256(lock),
        "nixpkgs_revision": nixpkgs,
        "fixtures_sha256": fixtures_digest(),
        "python": platform.python_version(),
        "system": f"{platform.system()} {platform.release()} {platform.machine()}",
        "cpus": os.cpu_count(),
    }


def arm(bin_dir: Path) -> dict[str, object]:
    """`revision` is the file scripts/eval/build_arm.sh leaves beside `bin`, or else null."""
    revision = bin_dir.parent / "revision"
    return {
        "path": str(bin_dir.resolve()),
        "revision": revision.read_text().strip() if revision.exists() else None,
        "version": _output(str(bin_dir / "hn-code-master"), "--version"),
        "sha256": {
            name: sha256(bin_dir / name) for name in BINARIES if (bin_dir / name).exists()
        },
    }


def weights(gguf: Path) -> dict[str, object]:
    return {"file": gguf.name, "bytes": gguf.stat().st_size, "sha256": sha256(gguf)}


def server(base_url: str) -> dict[str, object] | None:
    """What a llama.cpp server says about itself; None for other endpoints."""
    url = base_url.rstrip("/").removesuffix("/v1") + "/props"
    try:
        with urllib.request.urlopen(url, timeout=10) as response:
            props = json.loads(response.read(1 << 20))
    except urllib.error.HTTPError as error:
        error.close()
        return None
    except (OSError, ValueError):
        return None
    if not isinstance(props, dict):
        return None
    settings = props.get("default_generation_settings")
    return {
        "build": props.get("build_info"),
        "model_path": props.get("model_path"),
        "context": settings.get("n_ctx") if isinstance(settings, dict) else None,
        "chat_template_sha256": hashlib.sha256(
            str(props.get("chat_template")).encode()
        ).hexdigest(),
    }


def llama_version() -> str | None:
    return _output("llama-server", "--version")


def _output(*command: str) -> str | None:
    try:
        result = subprocess.run(
            command, cwd=REPO, capture_output=True, text=True, timeout=30, check=True
        )
    except (OSError, subprocess.SubprocessError):
        return None
    # llama-server prints its version on stderr.
    return (result.stdout or result.stderr).strip()
