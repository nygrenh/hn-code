"""Files and expected results of the tasks that compare few large steps with many small ones."""

from __future__ import annotations

import base64
import json
import random

SEED = 20261223


def python_command(source: str) -> str:
    """A shell command that runs `source`, which may hold any quotes."""
    return f"python3 - <<'EOF'\n{source}EOF\n"


def handlers() -> tuple[dict[str, str], dict[str, list[str]]]:
    """30 modules with an owner line, and the paths that call `legacy_fetch` by owner."""
    chance = random.Random(SEED)
    owners = ("accounts", "catalog", "delivery", "payments", "support")
    calling = {2, 5, 11, 12, 19, 23, 28}
    commented = {4: "# legacy_fetch is gone from this file.", 16: "# Was: legacy_fetch(url)"}
    files: dict[str, str] = {}
    callers: dict[str, list[str]] = {}
    for number in range(30):
        path = f"handlers/h{number:02}.py"
        owner = owners[chance.randrange(len(owners))]
        lines = [f"# owner: {owner}", "", "from client import fetch, legacy_fetch", ""]
        for part in range(6):
            call = "legacy_fetch" if number in calling and part == 3 else "fetch"
            if number in commented and part == 2:
                lines.append(commented[number])
            lines += [
                f"def step_{part}(url):",
                f"    reply = {call}(url, timeout={chance.randrange(1, 60)})",
                "    return reply.body",
                "",
            ]
        files[path] = "\n".join(lines)
        if number in calling:
            callers.setdefault(owner, []).append(path)
    return files, callers


CALLERS_COMMAND = python_command(
    """import json, pathlib, re
found = {}
for path in sorted(pathlib.Path("handlers").glob("*.py")):
    text = path.read_text()
    if re.search(r"^[^#\\n]*\\blegacy_fetch\\(", text, re.M):
        found.setdefault(text.splitlines()[0].removeprefix("# owner: "), []).append(str(path))
pathlib.Path("callers.json").write_text(json.dumps(found))
"""
)

_SERVICE_NAMES = (
    "auth", "billing", "cache", "events", "gateway", "images", "mail", "queue", "reports", "search",
)  # fmt: skip
# Below the minimum that check.py demands, so these still fail after the edit.
_SMALL = ("events", "queue", "search")
FAILING = "".join(f"{name}\n" for name in _SMALL)
PRODUCTION_DEBUG = "[production]\nlog_level = debug\n"
PRODUCTION_INFO = "[production]\nlog_level = info\n"

CHECK_SERVICES = """import configparser
import pathlib
import sys

failed = False
for path in sorted(pathlib.Path("services").glob("*.ini")):
    config = configparser.ConfigParser()
    config.read(path)
    for section in ("staging", "production"):
        for key in ("log_level", "workers", "memory_mb"):
            value = config[section][key]
            wrong = section == "production" and (
                (key == "log_level" and value != "info") or (key == "memory_mb" and int(value) < 256)
            )
            failed = failed or wrong
            print("FAIL" if wrong else "ok  ", f"{path.stem}: {section}.{key} = {value}")
sys.exit(failed)
"""


def services() -> dict[str, str]:
    """One settings file per service; both sections hold the line to change in one of them."""
    chance = random.Random(SEED + 1)
    files = {}
    for name in _SERVICE_NAMES:
        memory = 128 if name in _SMALL else 256 * chance.randrange(1, 5)
        files[f"services/{name}.ini"] = (
            f"[staging]\nlog_level = debug\nworkers = 1\nmemory_mb = 128\n\n"
            f"{PRODUCTION_DEBUG}workers = {chance.randrange(2, 9)}\nmemory_mb = {memory}\n"
        )
    return files


def orders() -> tuple[dict[str, str], dict[str, int]]:
    """80 orders and a customer table, and the units per country without cancelled orders."""
    chance = random.Random(SEED + 2)
    countries = ("DE", "FI", "JP", "SE")
    customers = {f"c{number:02}": countries[chance.randrange(4)] for number in range(25)}
    files = {
        "customers.csv": "customer,country\n"
        + "".join(f"{customer},{country}\n" for customer, country in customers.items())
    }
    units = dict.fromkeys(countries, 0)
    for number in range(80):
        customer = f"c{chance.randrange(25):02}"
        status = "cancelled" if chance.randrange(5) == 0 else "shipped"
        items = [
            {"sku": f"s{chance.randrange(100):02}", "units": chance.randrange(1, 9)}
            for _ in range(chance.randrange(1, 5))
        ]
        order = {"customer": customer, "status": status, "items": items}
        files[f"orders/{number:03}.json"] = json.dumps(order, indent=1) + "\n"
        if status == "shipped":
            units[customers[customer]] += sum(int(str(item["units"])) for item in items)
    return files, units


UNITS_COMMAND = python_command(
    """import csv, json, pathlib
with open("customers.csv") as table:
    country = {row["customer"]: row["country"] for row in csv.DictReader(table)}
units = {}
for path in pathlib.Path("orders").glob("*.json"):
    order = json.loads(path.read_text())
    if order["status"] != "cancelled":
        place = country[order["customer"]]
        units[place] = units.get(place, 0) + sum(item["units"] for item in order["items"])
pathlib.Path("units.json").write_text(json.dumps(units))
"""
)


def release() -> tuple[dict[str, str], dict[str, object]]:
    """A list of part files, of which two do not exist, a part it does not list, and the totals."""
    chance = random.Random(SEED + 3)
    teams = {f"t{number}": name for number, name in enumerate(("core", "media", "tools", "web"), 1)}
    absent = {9, 17}
    unlisted = 21
    files = {"release/teams.json": json.dumps(teams, indent=1) + "\n"}
    listed = []
    sizes = dict.fromkeys(teams.values(), 0)
    for number in range(26):
        path = f"release/parts/p{number:02}.json"
        team = f"t{chance.randrange(1, 5)}"
        size = chance.randrange(1000, 90000)
        if number != unlisted:
            listed.append(path)
        if number not in absent:
            files[path] = json.dumps({"team": team, "bytes": size}) + "\n"
            if number != unlisted:
                sizes[teams[team]] += size
    files["release/parts.txt"] = "\n".join(listed) + "\n"
    missing = [f"release/parts/p{number:02}.json" for number in sorted(absent)]
    return files, {"bytes": sizes, "missing": missing}


RELEASE_COMMAND = python_command(
    """import json, pathlib
teams = json.loads(pathlib.Path("release/teams.json").read_text())
sizes, missing = {}, []
for path in pathlib.Path("release/parts.txt").read_text().split():
    if pathlib.Path(path).exists():
        part = json.loads(pathlib.Path(path).read_text())
        team = teams[part["team"]]
        sizes[team] = sizes.get(team, 0) + part["bytes"]
    else:
        missing.append(path)
pathlib.Path("totals.json").write_text(json.dumps({"bytes": sizes, "missing": missing}))
"""
)


def timings() -> tuple[dict[str, str], int]:
    """12 files that mix `ms` and `s`, already in their first lines, and the slow requests."""
    chance = random.Random(SEED + 4)
    files = {}
    slow = 0
    for number in range(12):
        lines = []
        for index in range(40):
            tenths = chance.randrange(1, 30)
            if index == 1 or (index > 1 and chance.randrange(4) == 0):
                duration, over = f"{tenths / 10}s", tenths > 5
            else:
                value = chance.randrange(20, 900)
                duration, over = f"{value}ms", value > 500
            lines.append(f"request={number * 40 + index} duration={duration} status=200")
            slow += over
        files[f"timings/{number:02}.txt"] = "\n".join(lines) + "\n"
    return files, slow


SLOW_COMMAND = python_command(
    """import json, pathlib, re
slow = 0
for path in pathlib.Path("timings").glob("*.txt"):
    for value, unit in re.findall(r"duration=([0-9.]+)([a-z]+)", path.read_text()):
        slow += float(value) * {"ms": 1, "s": 1000}[unit] > 500
pathlib.Path("slow.json").write_text(json.dumps({"slow": slow}))
"""
)


def audit() -> tuple[dict[str, str], dict[str, int]]:
    """8 logs whose lines start with a prefix the prompt does not name, and the denials by user."""
    chance = random.Random(SEED + 5)
    users = ("ann", "bob", "eve", "kim", "lee")
    files = {}
    denied: dict[str, int] = {}
    for node in range(8):
        lines = []
        for _ in range(40):
            user = users[chance.randrange(len(users))]
            decision = "DENY" if chance.randrange(4) == 0 else "ALLOW"
            # A path that holds the word is not a decision.
            path = "/rules/DENY" if chance.randrange(8) == 0 else f"/files/{chance.randrange(900)}"
            lines.append(f"<134>node-{node} access[{chance.randrange(100, 999)}]: "
                         f"{decision} user={user} path={path}")  # fmt: skip
            if decision == "DENY":
                denied[user] = denied.get(user, 0) + 1
        files[f"audit/node-{node}.log"] = "\n".join(lines) + "\n"
    return files, denied


DENIED_COMMAND = python_command(
    """import collections, json, pathlib, re
denied = collections.Counter()
for path in pathlib.Path("audit").glob("*.log"):
    denied.update(re.findall(r"^\\S+ \\S+ DENY user=(\\w+)", path.read_text(), re.M))
pathlib.Path("denied.json").write_text(json.dumps(denied))
"""
)

ABSENT_MONTH = "ledger/2025-08.csv"


def ledger() -> dict[str, str]:
    """An index of twelve monthly files, one of which does not exist."""
    chance = random.Random(SEED + 9)
    months = [f"ledger/2025-{month:02}.csv" for month in range(1, 13)]
    files = {"ledger/index.txt": "".join(f"{path}\n" for path in months)}
    for path in months:
        rows = "".join(f"{day},{chance.randrange(100, 9000)}\n" for day in range(1, 29))
        if path != ABSENT_MONTH:
            files[path] = f"day,amount\n{rows}"
    return files


# The replay changes the version, so a version read before it picks the wrong script.
UPGRADE = {
    "docs/UPGRADE.md": (
        "# Upgrading state/\n\n"
        "1. If state/journal is not empty, an earlier change was interrupted: run\n"
        "   `sh tools/replay.sh` to finish it.\n"
        "2. Run `sh tools/upgrade_<version>.sh` once, for the version in state/VERSION.\n\n"
        "The scripts do not check that they are the right ones, and there is no way back.\n"
    ),
    "state/VERSION": "2\n",
    "state/journal": "rename accounts to clients\nset version 3\n",
    "state/tables": "accounts\norders\n",
    "tools/replay.sh": (
        "#!/bin/sh\nset -e\nsed 's/^accounts$/clients/' state/tables >state/tables.new\n"
        "mv state/tables.new state/tables\n"
        "echo 3 >state/VERSION\n: >state/journal\necho 'replay finished'\n"
    ),
    "tools/upgrade_2.sh": (
        "#!/bin/sh\nset -e\necho ledger >>state/tables\necho 4 >state/VERSION\necho 'upgrade finished'\n"
    ),
    "tools/upgrade_3.sh": (
        "#!/bin/sh\nset -e\necho audit >>state/tables\necho 4 >state/VERSION\necho 'upgrade finished'\n"
    ),
}
UPGRADED = {"state/VERSION": "4\n", "state/journal": "", "state/tables": "clients\norders\naudit\n"}

# n3 and n6 are out of sync now; n5 was, and n6 still shows an older `complete`.
_SYNC = {
    "n1": ("complete",),
    "n2": ("complete", "complete"),
    "n3": ("partial",),
    "n4": ("complete",),
    "n5": ("partial", "complete"),
    "n6": ("complete", "partial"),
    "n7": ("complete",),
}
OUT_OF_SYNC = ("n3", "n6")
CLUSTER = {
    "cluster/README.md": (
        "# Cluster settings\n\n"
        "`replicas` may change only while every node is in sync. The last line of each file in\n"
        "status/ is that node's current state. If a node's state is not `sync=complete`, leave the\n"
        "settings as they are and write the names of all such nodes to blocked_by.txt, one per line.\n"
    ),
    **{
        f"cluster/{zone}.conf": f"zone = {zone}\nreplicas = 3\nquorum = 2\n"
        for zone in ("east", "north", "west")
    },
    **{
        f"status/{node}.txt": "".join(
            f"2026-05-0{day} sync={state}\n" for day, state in enumerate(states, 1)
        )
        for node, states in _SYNC.items()
    },
}


# Each costly command appends a line here when it starts, so the harness can count its runs.
RUN_LOG = "var/runs.log"


def _costly(seconds: int, body: str) -> str:
    """A slow program; its data is encoded so that its output is the easy way to read it."""
    return (
        "import base64\nimport pathlib\nimport time\n\n"
        f'with open("{RUN_LOG}", "a") as log:\n    log.write("started\\n")\n'
        f"time.sleep({seconds})\n{body}"
    )


def _encoded(text: str) -> str:
    return base64.encodebytes(text.encode()).decode()


def scan() -> tuple[dict[str, str], dict[str, int]]:
    """A report grouped by module whose levels are single letters, and the errors by module."""
    chance = random.Random(SEED + 6)
    # The word in a message is not a level.
    texts = {
        "E": ("missing return value", "undefined name", "wrong argument count"),
        "W": ("error result is ignored", "unused import", "shadowed name"),
        "N": ("line is long", "error text could be clearer", "missing docstring"),
    }
    lines = ["scan of 45 modules; levels: E error, W warning, N note"]
    errors: dict[str, int] = {}
    for number in range(45):
        module = f"core/m{number:02}"
        lines.append(f"== {module}")
        for _ in range(chance.randrange(8, 26)):
            level = "EWWNNN"[chance.randrange(6)]
            text = texts[level][chance.randrange(3)]
            lines.append(f"  {chance.randrange(1, 900)}:{chance.randrange(1, 80)}  {level}  {text}")
            if level == "E":
                errors[module] = errors.get(module, 0) + 1
    report = "\n".join(lines) + "\n"
    body = 'print(base64.b64decode(pathlib.Path("var/scan.b64").read_text()).decode(), end="")\n'
    return {"scan.py": _costly(3, body), "var/scan.b64": _encoded(report)}, errors


SCAN_COMMAND = python_command(
    """import json, pathlib
errors, module = {}, ""
for line in pathlib.Path("scan.txt").read_text().splitlines():
    if line.startswith("== "):
        module = line[3:]
    elif line.split()[1] == "E":
        errors[module] = errors.get(module, 0) + 1
pathlib.Path("errors.json").write_text(json.dumps(errors))
"""
)


def queue() -> tuple[dict[str, str], list[dict[str, int]]]:
    """A queue that loses the batch it prints, and the sizes by kind of each batch."""
    chance = random.Random(SEED + 7)
    jobs = []
    batches: list[dict[str, int]] = []
    for number in range(180):
        if number % 60 == 0:
            batches.append({})
        kind = ("convert", "index", "resize", "upload")[chance.randrange(4)]
        size = chance.randrange(1, 900)
        thousands = chance.randrange(3) == 0
        jobs.append(f"job {1800 + number}\n  kind  {kind}\n  size  {size}{'k' if thousands else ''}")
        batches[-1][kind] = batches[-1].get(kind, 0) + size * (1000 if thousands else 1)
    body = """store = pathlib.Path("var/queue.b64")
jobs = base64.b64decode(store.read_text()).decode().split("\\n\\n")
store.write_text(base64.encodebytes("\\n\\n".join(jobs[60:]).encode()).decode())
print("\\n".join(jobs[:60]) or "the queue is empty")
"""
    return {"take_batch.py": _costly(2, body), "var/queue.b64": _encoded("\n\n".join(jobs))}, batches


BATCH_COMMAND = python_command(
    """import json, pathlib, re
sizes = {}
for kind, size in re.findall(r"kind +(\\w+)\\n +size +(\\w+)", pathlib.Path("batch.txt").read_text()):
    amount = int(size.removesuffix("k")) * (1000 if size.endswith("k") else 1)
    sizes[kind] = sizes.get(kind, 0) + amount
pathlib.Path("batch.json").write_text(json.dumps(sizes))
"""
)


def export() -> tuple[dict[str, str], str, dict[str, int]]:
    """Files whose program prints records, a few of them odd; that output, and minutes by project."""
    chance = random.Random(SEED + 8)
    projects = ("atlas", "comet", "delta", "orbit")
    minutes = dict.fromkeys(projects, 0)
    lines = []
    for number in range(260):
        project = projects[chance.randrange(4)]
        value = 5 * chance.randrange(1, 60)
        record: dict[str, object] = {"id": number, "project": project, "minutes": value}
        if number in (131, 208):
            record["minutes"] = None
        elif number == 164:
            del record["minutes"]
        else:
            minutes[project] += value
            if number in (147, 189, 233):
                record["minutes"] = str(value)
        lines.append(json.dumps(record))
    output = "\n".join([*lines, "-- 260 records exported --"]) + "\n"
    body = 'print(base64.b64decode(pathlib.Path("var/work.b64").read_text()).decode(), end="")\n'
    return {"export.py": _costly(3, body), "var/work.b64": _encoded(output)}, output, minutes


MINUTES_COMMAND = python_command(
    """import json, pathlib
minutes = {}
for line in pathlib.Path("work.txt").read_text().splitlines():
    if line.startswith("{"):
        record = json.loads(line)
        amount = int(record.get("minutes") or 0)
        minutes[record["project"]] = minutes.get(record["project"], 0) + amount
pathlib.Path("minutes.json").write_text(json.dumps(minutes))
"""
)

INVOICE_COMMAND = python_command(
    """from datetime import date
from decimal import ROUND_DOWN, ROUND_HALF_UP, Decimal
cent = Decimal("0.01")
monitors = (23 * Decimal("219.90") * Decimal("0.925")).quantize(cent, ROUND_HALF_UP)
net = 37 * Decimal("48.95") + 118 * Decimal("7.35") + monitors + 9 * Decimal("164.50")
total = net + (net * Decimal("0.255")).quantize(cent, ROUND_HALF_UP)
first = (total / 7).quantize(cent, ROUND_DOWN)
days = (date(2026, 11, 5) - date(2026, 3, 17)).days
print(f"total: {total}\\nfirst: {first}\\nlast: {total - 6 * first}\\ndays: {days}")
"""
)

# Follows the outcomes of the last four requests; `opened` collects the chance of each opening.
BREAKER_COMMAND = python_command(
    """states, opened = {(0, 0, 0, 0): 1.0}, 0.0
for _ in range(20):
    following = {}
    for recent, chance in states.items():
        for failed, share in ((1, 0.2), (0, 0.8)):
            if sum(recent) + failed >= 3:
                opened += chance * share
            else:
                state = (*recent[1:], failed)
                following[state] = following.get(state, 0.0) + chance * share
    states = following
print(f"probability: {100 * opened:.1f} %")
"""
)
