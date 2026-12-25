# Using hn-code

How to drive sessions from the `hn-code` CLI, the inline TUI and `hn-code-gui`. `hn-code --help` and `hn-code <command> --help` list every flag and its limits.

## Config directory and `client.db`

The CLI and `hn-code-gui` share one config directory: `--config-dir` or `HN_CODE_CONFIG_DIR`, else `$XDG_CONFIG_HOME/hn-code`, `~/.config/hn-code`, or `%APPDATA%\hn-code` on Windows. It holds:

- `client.db`: the master registry, the durable outbox of unconfirmed changes, and the offline cache of session lists and transcripts. Both clients may have it open at once.
- `keys/`: this device's key for each master. Keys never enter `client.db`.

A `client.db` that SQLite cannot read, or whose schema this build does not know, is replaced by a fresh one. The registered masters are kept when they can still be read; unconfirmed changes and the cache are dropped. A file of another database kind is a local store failure and is left alone.

To delete the shared client database explicitly, close both clients and run `hn-code --reset-db` (or `hn-code-gui --reset-db`). This deletes `client.db` and its SQLite sidecars, then exits without connecting. It permanently forgets registered masters, unconfirmed changes and cached sessions, with no confirmation prompt. Keys and GUI preferences remain; pair again on the next launch. The usual config-directory selection applies, and a missing database is harmless. Reset refuses while another hn-code client holds the database open.

To reset the master's catalog, stop the master and run `hn-code-master --reset-db`, optionally with `--data-dir <dir>`. It deletes `master.db` and its SQLite sidecars, then exits. Devices, projects, profiles and the session index are lost. Keys, configuration and session files remain; startup may quarantine retained sessions whose projects are no longer registered. Reset uses the data-directory lock and refuses while the master is running.

## Global options

| option                     | variable             | meaning                                                          |
| -------------------------- | -------------------- | ---------------------------------------------------------------- |
| `--master <master>`        | `HN_CODE_MASTER`     | the master to use; needed when several are registered            |
| `--json`                   |                      | machine-readable output (NDJSON for `follow`)                    |
| `--config-dir <dir>`       | `HN_CODE_CONFIG_DIR` | the config directory                                             |
| `--reset-db`               |                      | delete the shared client database and exit                       |
| `--timeout <s>`            | `HN_CODE_TIMEOUT`    | seconds to wait for the master and each request                  |
| `--idempotency-key <uuid>` |                      | see [Retrying a change safely](#retrying-a-change-safely)        |
| `--rebase`                 |                      | re-issue a queue edit that lost a revision race                  |
| `-v`                       | `HN_CODE_LOG`        | more log output on stderr; `HN_CODE_LOG` takes a filter and wins |

Commands that take `--session` also read `HN_CODE_SESSION`.

A failed local write (cache, outbox, registry) does not stop a command: it prints `hn-code: warning: …` on stderr, or a `{"warning": {"kind": "local_store", "operation": …}}` line with `--json`. The inline TUI shows it as a notice.

## Masters

```text
hn-code setup [--data-dir <dir>]
hn-code setup --non-interactive [flags]                       # scripted, see below
hn-code masters add [--label <label>] [--device-name <name>]    # invite URI on stdin
hn-code masters add --master-key <hex> --endpoint <url>... --invite-id <id>   # code on stdin
hn-code masters ls
hn-code masters set <master> --auto-connect on|off
hn-code masters rm <master> [--revoke]
```

### Setup wizards

`hn-code setup` is the first-run wizard. A bare `hn-code` opens it when no master is
registered, and offers it when the registered master still lacks a model, a
project or a session. It needs an interactive terminal and refuses `--json`.

The wizards are full-screen. A header shows the title and "Step N of M";
Enter continues, Esc goes back, Ctrl-C asks before cancelling, and a wrong
answer shows an inline message without losing what you typed. `hn-code setup` walks
through these steps, skipping those already done:

1. **Server**: use the one on this computer (started in the background if it is
   stopped) or connect to another with a connection link.
2. **Device**: the name this computer shows in the server's device list.
3. **Model**: provider, model (searchable catalogue for OpenRouter or live
   discovery for a local model server), API key, reasoning where supported,
   optional reported context, fallbacks, then a review.
4. **Project**: a Git repository on the server's computer.
5. **Session**: mode, title and the model to use. It ends by opening the chat.

The same flows run on their own as `hn-code profiles setup`, `hn-code projects setup`,
`hn-code sessions setup`, `hn-code policy setup` and `hn-code invites setup`; each adds the
earlier steps only when something is missing.

### Scripted setup

`hn-code setup --non-interactive` does the same from flags, prints what it created
or reused, and changes nothing that already exists, so it is safe to rerun.
With `--json` it prints `{"master", "device", "profile", "project", "session"}`,
each `{"id", "name", "created"}` (the device is a name). Anything created before a
failure stays; a rerun continues. Every flag except `--data-dir` needs
`--non-interactive`.

| flag                                   | meaning                                                                                           |
| -------------------------------------- | ------------------------------------------------------------------------------------------------- |
| `--data-dir <dir>`                     | the local master's data directory (`HN_CODE_DATA_DIR`); default as for `hn-code master`           |
| `--local-master`                       | use the server on this computer, starting it if needed; conflicts with `--master-link-stdin`      |
| `--master-link-stdin`                  | read a connection link from stdin (first line) and pair with that server                          |
| `--device-name <name>`                 | this device's name (`HN_CODE_DEVICE_NAME`); default the host name                                 |
| `--provider openai\|openrouter\|local` | provider of the profile to create; default `openrouter`; `local` uses OpenAI-compatible discovery |
| `--model <id>`                         | creates a profile; local discovery may select it when exactly one model is listed                 |
| `--base-url <url>`                     | OpenAI-compatible endpoint for `openai` or `local`; local defaults to the NInfer preset           |
| `--use-reported-context`               | save the selected local model's reported context window                                           |
| `--profile-name <name>`                | profile name, default the model id's last segment; an existing profile of that name is reused     |
| `--api-key-stdin`                      | read the API key from stdin (after the link line, if both are read)                               |
| `--no-api-key`                         | create the profile without a key; conflicts with `--api-key-stdin`                                |
| `--reasoning <level>`                  | `default`, `off`, `minimal`, `low`, `medium`, `high`, `xhigh` or `max`                            |
| `--fallback <model>`                   | OpenRouter fallback model; repeatable                                                             |
| `--project-path <path>`                | repository to register; an existing project of that path is reused                                |
| `--project-name <name>`                | project name, default the folder name                                                             |
| `--session-title <title>`              | session title; an existing session of that title is reused                                        |
| `--mode ask\|plan\|agent`              | session mode, default `agent`                                                                     |

With `--model`, a key is required unless `--no-api-key` is given or an
OpenAI-compatible endpoint is supplied. Local setup discovers models before
saving; without `--model`, it selects a model only when the server lists exactly
one. With multiple models, pass an id from the reported list. The local endpoint
defaults to `http://127.0.0.1:30000/v1` (NInfer); change it with `--base-url`.
The endpoint is used from the hn-code server's computer and discovery accepts
HTTP(S) root or `/v1` URLs on literal loopback IPv4 or IPv6 addresses. Some local
servers require an API key; provide it with `--api-key-stdin`.
Before a local profile is used to create a session, setup checks the saved
profile and its stored credential against the endpoint.
With no server registered, `--local-master` or
`--master-link-stdin` is required; with several registered, choose one with
`--master`. Without `--project-path` or `--model`, a lone existing project or
profile is used. Example, a local OpenAI-compatible server:

```text
echo local | hn-code setup --non-interactive --local-master \
    --provider local --model qwen \
    --api-key-stdin --project-path "$PWD"
```

### Pairing

Local setup finds `hn-code-master` beside the client executable or on `PATH`.
`hn-code-script-host` must be installed beside `hn-code-master`, from the same build;
without it turns fail as soon as the model runs a script. Its
data directory is `--data-dir`, then `HN_CODE_DATA_DIR`, then the master's default
(see [Local master](#local-master)). A master already running there is reused;
otherwise a background master starts and survives client exit. Startup has a
deadline and writes diagnostics to `logs/master.log` in the data directory. The
first background start picks a free loopback port and stores it in
`master.toml`; explicit listener and advertised endpoint settings still apply.
Pairing failure can leave the started master running, ready for a new invite.

Pairing a master that is already registered (same master id) is a re-pair: the
stored address, label and credential are replaced once the master answers, the
cache is kept, and a failed pairing changes nothing. Use it to point a registered master at a new address.

`masters add` reads the `hn-code://pair?…` URI from stdin without echo, so the code never appears in the shell history. With `--master-key` it reads only the code and takes the master's key, endpoints and invite id from the flags. `--device-name` (or `HN_CODE_DEVICE_NAME`) names this device on the master.

`<master>` is a label or a prefix of the master's id; `--master` selects one the same way for every other command and is needed when several are registered. With `--master`, and for `masters rm`, only that master is connected.

- `masters ls` reads `client.db` without connecting: label, id, `active` or `revoked`, the last time a connection was ready, and auto-connect.
- `masters set --auto-connect off` stops commands from connecting the master on start; a command that needs it still connects it.
- `masters rm` forgets the master locally: its registry entry, cached data, stored outbox and this device's key. The master keeps the device until it is revoked there. `--revoke` revokes this device on the master first; when that fails nothing is forgotten.

## Local master

```text
hn-code master start  [--data-dir <dir>] [--invite]
hn-code master stop   [--data-dir <dir>]
hn-code master status [--data-dir <dir>]
```

These control the `hn-code-master` process on this machine; they never connect to
it as a client. `hn-code-master` is found beside the `hn-code` executable, then on
`PATH`; when it is missing the command says to install it there (exit 3).

The data directory is `--data-dir`, then `HN_CODE_DATA_DIR`, then the master's own
default (`$XDG_DATA_HOME/hn-code/master`, else `~/.local/share/hn-code/master`).

- `start` starts the master in the background and prints its address and log
  file. A master that already runs is reported, not restarted. The first start
  picks a free loopback port and later starts reuse it. `--invite` also prints
  a single-use pairing link; without it no link is shown.
- `stop` asks the master to drain and waits until it has exited. A master that
  is not running is not an error. A master whose data directory was moved,
  deleted or replaced stops by itself (`hn-code-master` exits with 5).
- `status` prints running or stopped and, when running, the process id,
  address, version, data directory and log file, plus the label of a registered
  master that points at it.

With `--json` each prints one object with `state` (`running`, `stopped` or
`not_running`); a running master adds `pid`, `address`, `version`, `log`,
`data_dir` and `registered_as`, and `start` adds `started` and, with
`--invite`, `invite`.

## Devices and invites

```text
hn-code devices ls
hn-code devices rename <device> <name>
hn-code devices revoke <device>
hn-code invites create [--label <label>] [--ttl <seconds>]
hn-code invites setup
hn-code invites ls
hn-code invites revoke <invite>
```

`<device>` is a device name or a prefix of its id. `devices ls` includes revoked devices and marks this one. The master refuses to revoke its last active device (exit 12, `last_device`).

`invites create` prints the single-use `hn-code://pair?…` URI on stdout, which another device pipes into `hn-code masters add`. The URI holds the pairing code: it is printed once and never logged or stored. `invites ls` never shows codes. With `--idempotency-key`, a rerun prints the same invite while it is open; once it was used, expired or revoked the rerun exits 12 (`invite_consumed`).

Run `hn-code --master <master> invites create` on any connected client to get a
connection URL for the setup wizard on another device. The URL includes the
master's identity and a temporary pairing credential; an endpoint address
alone is insufficient.

`invites setup` guides you through selecting a master, naming the new device's
invite and choosing its lifetime, then prints the link; redeem it with `hn-code setup`
on the other device. The printed link is a temporary
credential and follows the same single-use rules as `invites create`.

## Projects

```text
hn-code projects add <name> <absolute repo path>
hn-code projects setup
hn-code projects ls [--archived]
hn-code projects rename <project> <name>
hn-code projects archive <project>
hn-code projects unarchive <project>
```

`<project>` is a project id. `rename` reads the project's revision and renames against it; an edit made meanwhile by another client exits 12; rerun to rename the current revision. `archive` exits 12 (`active_sessions`) while any of the project's sessions is not archived. Archived projects are listed only with `--archived`. `unarchive` reads the project's revision and unarchives against it; it exits 12 when the project changed meanwhile or is not archived; rerun.

`projects setup` is the project wizard: name and absolute path first (checked
for being a Git repository), then a model and session when none exist yet. Paths
refer to the master's machine, including when the client runs elsewhere.
Project registration and session creation are separate operations: if
registration succeeds and session creation fails or is cancelled, the project
stays registered and the wizard offers a retry, or `sessions setup` continues
from it. `projects add` also takes a relative path and resolves it on this
machine.

### Command environment

Commands run with the master's own environment. A project with a Nix flake can capture its dev shell instead, so that `run_command` finds the tools the flake pins. Nothing is captured or used without your approval of exactly what you reviewed. The master needs Nix, on Linux or macOS.

```text
hn-code projects env show <project> [--rules]
hn-code projects env configure <project> [--shell <name>] [--input <path>]... [--no-inputs]
hn-code projects env inspect <project>
hn-code projects env capture <project> <source> [--no-wait]
hn-code projects env cancel <project>
hn-code projects env activate <project> <environment> [--accept-stale]
hn-code projects env clear <project>
```

1. `configure` names the dev shell (`default` at first) and the files and folders it reads besides `flake.nix` and `flake.lock`, which always belong to the inputs. The inputs must be committed, and `flake.lock` must pin every flake input.
2. `inspect` lists the commit, the files and the variables a capture may set, and prints the source identity. It runs none of the project's code.
3. `capture` takes that source identity, then evaluates and builds the dev shell on the master, which runs the project's Nix code and may download. It waits for the end; interrupting it leaves the capture running, and `cancel` stops it. A source that changed since `inspect` is refused.
4. `activate` takes the environment identity `show` prints. From then on commands use it. `PATH` comes from the dev shell alone, so a program that is missing there, such as `git`, is not found.

When an input changes, committed or not, the environment is stale and commands are refused until you capture and activate again. `activate --accept-stale` keeps using the old capture. `clear` goes back to the master's own environment.

A command rule of `approve --remember` or `policy set --allow` holds only in the environment it was made in, and the default that lets new sessions run commands holds only in the master's own. `show --rules` lists the rules of recent sessions that do not apply now. Scripts' helper processes and `hn-code exec` always use the master's own environment.

`--json` prints the state with `status`, `source` (`current`, `changed` or `unknown`) and `environment`. Rows of `projects ls` and `approvals` name an environment too. Values of variables are never shown.

## Model profiles

```text
hn-code profiles setup
hn-code profiles add <name> --provider openai|openrouter --model <model> [--base-url <url>]
                 [<parameter flags>] [<routing flags>] [--no-secret]
hn-code profiles update <profile> [--set-key] [--name <name>] [--model <model>]
                 [--base-url <url>|--clear-base-url]
                 [<parameter flags>] [--clear-routing] [<routing flags>]
hn-code profiles ls
hn-code profiles check <profile> [--json]
```

`profiles setup` is the model wizard: provider, key, model (OpenRouter models
come from the master's searchable catalogue with tools, reasoning, context and
price; local models are discovered from the editable endpoint and a single
reported model is preselected; a model id can also be typed), reasoning when the model supports it,
fallbacks and routing for OpenRouter, then a review. The key is hidden while
typing and travels through the normal encrypted profile mutation. Use
`--master` when more than one master is registered. It refuses nonterminal input
and `--json`; use `profiles add` or `hn-code setup --non-interactive` for scripts.

Local discovery uses the endpoint as seen from the hn-code server. The default
NInfer preset is `http://127.0.0.1:30000/v1`; the address is editable. Discovery
accepts HTTP(S) root or `/v1` URLs on literal loopback IPv4 or IPv6 addresses.
If the server needs authentication, entering or correcting the key retries the
model list without clearing other setup answers. Reported context is displayed
for selection and saved only after opting in.

`profiles add` reads the API key from stdin without echo; `--no-secret` stores none, for a provider that needs none. The key is stored in the master's key store and never shown again. `openai` covers any OpenAI-compatible chat-completions endpoint given by `--base-url`; `openrouter` talks to OpenRouter, with its default endpoint unless `--base-url` overrides it.

`profiles check <profile>` asks the paired master to list models through that
saved profile. It reports the typed check status and whether the configured
model id appears exactly in the returned list. A completed check, including a
typed unavailable or unsupported status, exits successfully; connection and
protocol errors use the regular command error exit. `--json` prints one object
with `profile_id`, `profile_revision`, `profile`, `configured_model`, `configured_model_available`
(`true`, `false`, or `null` when the result cannot be compared), `status`,
`status_code`, and `models` (`id` plus optional `context_window_tokens`).

`profiles update` takes a profile id and edits the profile against its current revision; flags left out keep their value, and an edit made meanwhile by another client exits 12. `--set-key` replaces the API key, read from stdin without echo, alone or with other flags; the old key is kept when the edit fails. The provider kind cannot change.

Parameter flags, for both commands:

- `--context-window <tokens>` (saved as set by you; a size from the catalogue or a server is cleared when `profiles update` changes the model or address without this flag), `--max-output-tokens <n>`, `--temperature-milli <n>` (temperature × 1000).
- Without `--max-output-tokens`, a reply may use the room left in the context window. A server on this computer or a private network is told that room when the context window is known, since some servers otherwise apply a small default of their own. Hosted services are sent no limit and use the model's own.
- `--reasoning default|off|minimal|low|medium|high|xhigh|max`: `default` leaves the choice to the provider, `off` asks for no reasoning, the rest are efforts. The selected endpoint may reject an effort it does not support.
- `--reasoning-budget <tokens>`: a reasoning token budget instead of an effort; conflicts with `--reasoning`.
- `--hide-reasoning` asks the provider to reason without returning the text; `--show-reasoning` returns it again (the default).

Routing flags apply only to `openrouter` profiles and are refused for `openai`. A list flag is repeatable, keeps the order given, and replaces the stored list; on `update`, `--clear-routing` resets every routing setting before the flags apply.

- `--fallback <model>`: fallback models, tried in order after `--model`.
- `--provider-order <slug>`, `--only <slug>`, `--ignore <slug>`: preferred, allowed and excluded upstream providers. A slug may not be both allowed and ignored.
- `--no-fallbacks`: do not fall back to other upstream providers.
- `--require-parameters`: only upstream providers that support every request parameter.
- `--deny-data-collection`, `--zdr`: exclude providers that store or train on prompts; only zero-data-retention endpoints.
- `--quantization int4|int8|fp4|fp6|fp8|fp16|bf16|fp32|unknown`: allowed quantizations.
- `--sort price|throughput|latency` and `--sort-partition model|none` (needs `--sort`).
- `--max-prompt-price <usd>`, `--max-completion-price <usd>`: the most to pay per million tokens, as a decimal such as `0.15`.

`profiles ls` prints `id  name  kind/model  (key set|no key)`, plus the fallbacks of an OpenRouter profile. With `--json`, `ls`, `add` and `update` print each profile as `{"id", "name", "provider_kind", "model", "base_url", "context_window_tokens", "context_window_source", "max_output_tokens", "temperature_milli", "reasoning", "reasoning_budget_tokens", "reasoning_visibility", "openrouter", "has_secret", "revision"}`. `context_window_source` says where the window size came from: `user`, `catalogue` or `server`; both window fields are `null` when the size is unknown. `reasoning` is `default`, `off`, an effort or `budget`; `reasoning_visibility` is `shown` or `hidden`. `openrouter` is `null` for other kinds, else the routing settings: `fallback_models`, `order`, `only`, `ignore`, `allow_fallbacks`, `require_parameters`, `data_collection`, `zdr`, `quantizations`, `sort`, `sort_partition`, `max_prompt_usd_per_mtok`, `max_completion_usd_per_mtok`, `min_throughput_tps`, `max_latency_ms` (unset settings are `null` or empty).

## Model servers

```text
hn-code servers ls
hn-code servers set <address> [--requests-at-once <n> | --no-limit] [--order to-end|take-turns] [--first-token <seconds>]
```

Every profile sends its requests to a model server. All sessions and profiles that use the same server wait in one queue, also for summaries and titles. A server on your own computer or network gets one request at a time until you change it; a hosted service has no limit here.

- `--requests-at-once`: how many requests the server gets at the same time. `--no-limit` removes the limit.
- `--order to-end`: one response finishes before the next starts. While a tool runs long, the next response goes ahead and finishes first. `take-turns`: a response goes to the back of the queue after each step.
- `--first-token`: how long a started request may take to the first word. Time in the queue does not count.

`<address>` may be the profile's whole base URL. A new limit or order holds at once and never interrupts a running request; the time limit holds from the next response. With `--json` a server is `server`, `requests_at_once` (`null` for no limit), `order` (`to_end` or `take_turns`), `first_token_secs` and `profiles`.

## Models

```text
hn-code models ls [--provider openai|openrouter] [--query <text>] [--tools] [--reasoning]
              [--refresh] [--limit <n>]
```

`models ls` lists a provider's model catalogue as cached by the master (`openrouter` by default; a kind without a catalogue is refused). `--query` keeps models whose id or name contains the text, case-insensitively; `--tools` and `--reasoning` keep models that support tool calls or reasoning. `--refresh` asks the master to fetch the catalogue again first; the master rate-limits fetches and serves its last snapshot, marked stale, when a fetch fails. `--limit` caps the models listed; the CLI reads as many pages as that takes.

The text output is `id  <n>k ctx  in $<price>  out $<price>` per million tokens (`dynamic` when the router decides the price). With `--json` it prints `{"models": […], "total", "generation", "fetched_at", "freshness"}` with `freshness` `fresh` or `stale`; each model has `id`, `name`, `context_length`, `max_completion_tokens`, `prompt_usd_per_mtok`, `completion_usd_per_mtok`, `cache_read_usd_per_mtok`, `params`, `reasoning` (`{"mandatory", "efforts", "budget"}` or `null`), `input` and `expires_on`. Prices are exact decimal strings in USD per million tokens, `"0"` when free and `"dynamic"` when the router decides.

## Sessions

```text
hn-code sessions ls [--project <id>] [--archived] [--limit <n>]
hn-code sessions new [--project <id>] [--title <title>] [--mode ask|plan|agent] [--profile <id>]
hn-code sessions setup
hn-code sessions show <session>
hn-code sessions context <session>
hn-code sessions summarise <session> [--focus <text>]
hn-code sessions summary <session>
hn-code sessions undo-summary <session>
hn-code sessions redo-summary <session>
hn-code sessions summary-choice show <session>
hn-code sessions summary-choice answer <session> old|new|instead [--choice <id>]
hn-code sessions files <session> [<path>]
hn-code sessions rename <session> <title>
hn-code sessions archive <session>
hn-code sessions unarchive <session>
hn-code sessions delete <session> --yes
hn-code sessions search <words> [--project <id>] [--archived] [--limit <n>]
hn-code title generate <session>
```

With several masters registered and no `--master`, `sessions ls` lists every master, grouped by master and then by project; `--json` prints `{"masters": [{"id", "label", "source", "projects": [{"id", "name", "sessions": […]}]}]}`, and a master that cannot be listed carries an `error` instead.

`sessions setup` chooses a registered project and model profile, then a
mode and optional title, adding a missing model or project first. Ask and Plan
use read-only tools; Agent can edit files and run commands under session
approval rules. The wizard prints the created session and how to open it. It
does not send a model request.

When a master cannot be reached, `sessions ls` lists the sessions cached in `client.db`. The text output says so on stderr (`<label> is offline; showing cached sessions`, or `offline, cached` in the group header), and JSON carries `"source": "cache"` instead of `"source": "master"`. Commands that change something or read beyond the cached list still need the master. When a connection attempt fails and no cached list can stand in, the command exits 4 at once instead of waiting for `--timeout`.

`context` prints how much of the model's space the conversation uses: the share, what uses it, what is left and what is kept for the reply. A number that rests on an estimate says "about". Without a known window size there is no share. With `--json` it prints `{"context": …}` with `used_tokens`, `exact`, `window` (`tokens`, `source`, `used_percent`; `null` when unknown), `level` (`plenty`, `near`, `due`, `full` or `unknown`), `input_limit_tokens` (the most a request may use), `reply_reserve_tokens`, `cached_tokens`, `parts`, `summary_at_tokens` (from how many used tokens the model summarises by itself) and `summary_hold`; `context` is `null` until the master has measured it. When little space is left, the model summarises the older messages before its next response, also in the middle of a long one. After `undo-summary` it waits with that until the space is full, and after a failed one until some more space is used; `summary_hold` is then `{"after": "undone"|"failed", "until_tokens"}`, otherwise `null`. No message is ever left out without a summary.

`summarise` lets the session's model summarise the older messages, and from then on it reads the summary instead of them. The history stays. `--focus` says what the summary should pay attention to. The command waits until the summary is written; Ctrl-C ends the wait, not the summary, which `hn-code stop` ends. It exits 8 when none could be written, 9 when it was stopped and 10 when it was interrupted; nothing is removed then. It exits 5 with the reason when there is nothing to summarise. `summary` prints the summary, who wrote it and which messages the model still reads word for word. `undo-summary` lets the model read the older messages again, and `redo-summary` takes that back, until the next message is sent. With `--json`, `summarise` prints `{"run", "root", "session_cost_usd", "replayed"}` and `summary` prints `{"root": …}` with the `text`; `root` is `null` when there is none.

When you switch to a model that cannot read the whole conversation, the conversation must be summarised before your next message is sent, and hn-code asks which of the two models writes the summary. The message waits until you answer. `summary-choice show` prints the question: both sizes, and for each model where it sends the conversation, in how many parts, and the most it can cost, or why it cannot be used. `summary-choice answer` takes `old` for the previous model or `new` for the new one. `instead` lets the previous model answer the waiting message, so nothing is summarised: only this message changes, and it keeps its other settings. It exits 5 when a request for a summary waits instead of a message. `--choice` answers only that question. `queue cancel` removes the waiting message instead, which withdraws the question. The first answer from any client wins: a later one exits 12 and names the device that answered. A model that cannot be used exits 5 with the reason. With `--json`, `show` prints `{"choice": …}`, which is `null` when nothing is asked. It has the `state` (`waiting`, `answered` or `withdrawn`), `item`, `conversation_tokens`, `limit_tokens`, and `old` and `new`, whose `now` says what choosing them means; its `charge` is `up_to` with the most it can cost in `max_cost_usd`, `none` for a model on your own computer or network, or `unknown` when the price is not known. `answer` prints `{"choice", "answer", "replayed"}`, where `answer` is `old`, `new` or `instead`.

`hn-code send --wait` and `sessions summarise` cannot go on without the answer. They print the question and exit 14; the message keeps waiting. With `--json`, the question is in `summary_choice`.

`files` reads the session's scratch folder, where the model's scripts keep temporary files. Without a path, or with the path of a folder, it lists all entries: name, kind, size and time of the last change. With the path of a file it writes the file to stdout:

- When stdout is not a terminal, the bytes go out exactly as they are: `hn-code sessions files <session> chart.png > chart.png`.
- On a terminal, control characters are written out, such as `\u{1b}`. A file that is not text is refused with its size.

A file always comes from one version of it. If it keeps changing while it is read, the command says so and exits 5. The whole file is held in memory until it is complete. With `--json` a folder is `{"folder": {"path", "entries": [{"name", "path", "exact_name", "kind", "link", "size", "modified_at"}]}}`, where `path` is `null` for a name that no request can express, and a file is `{"file": {"path", "size", "text"}}`, where `text` is `null` when the file is not text. Nothing changes or deletes scratch files.

`delete` removes the session and its history, leaves the project folder alone, and needs `--yes`. `title generate` queues an automatic title in the background lane.

## Sending and stopping

```text
hn-code send --session <id> [--steer] [--profile <id>] [--mode <mode>] [--wait] [<text>|-]
hn-code stop --session <id> [--all]
```

`send` queues a turn; the text comes from stdin when omitted or `-`. `--steer` delivers it into the running turn at its next tool round instead, or runs it as a normal turn if none is running. A running script ends at its next call to make room for it. `--profile` and `--mode` apply to this turn only. `--wait` waits for the turn, prints it, and sets the exit code from its outcome.

`stop` stops the running turn; queued items behind it still run. `--all` also cancels everything queued.

## Queue

```text
hn-code queue <session> [--follow] [--finished <n>]
hn-code queue move <session> <item> --head|--tail|--before <item>|--after <item> [--revision <n>]
hn-code queue edit <session> <item> [<text>|-] [--revision <n>]
hn-code queue steer <session> <item> [--off] [--revision <n>]
hn-code queue cancel <session> <item> [--revision <n>]
```

`queue <session>` lists the queue; `--follow` keeps printing it as it changes. Edits are made against the item's revision, read from the master unless `--revision` gives it. An edit that loses a race against another client exits 12; the global `--rebase` re-issues it against the current revision instead, a few times at most. `--follow` also shows this client's unconfirmed changes as `pending` rows (JSON `provisional`); one held only in memory, such as a message too large for the stored outbox, is marked `[not saved]` (`"saved": false`) and is lost if `hn-code` exits before the master confirms it.

## History, branches and policy

```text
hn-code regenerate <session> [--turn <turn>] [--profile <id>] [--mode <mode>] [--wait]
hn-code edit-resend <session> <turn> [<text>|-] [--profile <id>] [--mode <mode>] [--wait]
hn-code retry <session> <item> [--profile <id>] [--mode <mode>]
hn-code branch list <session>
hn-code branch switch <session> <turn> [--exact]
hn-code policy show <session>
hn-code policy setup [<session>]
hn-code policy set <session> [--mode <mode>] [--profile <id>|--clear-profile]
               [--approval-timeout <s>|--no-approval-timeout]
               [--allow TOOL:EFFECT[:MATCHER]]... [--remove-rule <rule id>]...
```

- `regenerate` runs a turn again (the active branch's last turn by default) as a new branch with the same message; `edit-resend` does so with a new message.
- `retry` retries a failed, interrupted or stopped item, with the original profile and mode unless overridden.
- `branch list` prints the turn tree with sibling positions and the active path; `branch switch` activates the branch through a turn, at its newest leaf unless `--exact`.
- `policy set` is queued in the turn lane, so later sends see it. Rule ids for `--remove-rule` come from `policy show`.

`policy setup` chooses a session when none is supplied and guides changes to
its default model, mode and approval timeout. Keep an existing setting or
review a replacement before queueing the change. Approval timeouts can be kept,
set to a supported duration or made unlimited; the current timeout is not
reported by the session-detail API. Existing allow-rules are preserved. A
successful submission means the change is queued behind current session work.

All setup wizards require an interactive terminal and refuse `--json`; use the
plain commands or `hn-code setup --non-interactive` in scripts.

## Following a session

```text
hn-code follow --session <id> [--replay-only | --stream]
```

`follow` prints the transcript as it commits. `--stream` also prints live records once each, in arrival order: text deltas, tool and workspace-action output (`output`, UTF-8 text with byte offsets), tool-argument text (`tool_args_delta`) and gaps; it implies NDJSON.

With `--json`, each finished turn prints a `turn_finished` record with its `outcome`, `failure_class`, `cut`, `message`, `provider_detail` (the provider's own error text, untrusted and only for quoting) and `rounds`, and its usage summed over the rounds: `input_tokens`, `output_tokens`, `reasoning_tokens`, `cache_read_tokens`, `cache_write_tokens`, `cost_usd` (what the provider billed, an exact USD decimal string, `null` when unreported), `upstream_cost_usd` (what the upstream provider charged, when a router reports it) and `served_model` (set only when the model that served the last round differs from the requested one, for example an OpenRouter fallback). `session_cost_usd` is what the whole session cost when the record was printed, summaries and all branches included. The inline TUI shows the same usage as a dim line under the finished turn, with the session's cost at the end.

A summary prints a `summary` record at the place from where the model reads it. Its `root` has the `text`, `kept_messages`, the `run` that wrote it and `standing` (`in_use`, `replaced` or `undone`). A summary that was not written prints `summary_failed` with its `run`, whose `problem` says why. The `cause` of a run is `command` when somebody asked for it, `automatic` when little space was left, or `overflow` when the model refused the conversation as too long.

The question which model writes a summary prints a `summary_choice` record when it is asked and again when it is answered or withdrawn. Its `choice` is what `sessions summary-choice show` prints, with `now` always `null`.

A turn whose last reply was cut off has the outcome `cut_off` and a `cut` object; `cut` is `null` for every other outcome. Its `reason` is `output_limit` or `content_filter`. For an output limit it also has `output_tokens`, `reasoning_tokens`, `limit` (`profile`, `context_window`, `provider` or `unknown`: whose limit it was) and `limit_tokens` (`null` when not known). What the reply wrote is kept, nothing is retried, and the next message continues the conversation.

A script is one `tool_call` record of `run_script`; its `children` count the calls it made and how they ended. An `approval_requested` record of such a call names the `script` and the source line.

## Retrying a change safely

`--idempotency-key <uuid-v4>` names the one change a mutating command sends. Rerunning the same command with the same key is safe: the master applies it once and replays the original result, so the rerun exits and prints like the first run, with `"replayed": true` in JSON. The same key with a different change exits 12. Queue edits need `--revision` so that a rerun sends the same change. Commands that send no change refuse the flag.

## Modes and tools

A session has a mode; `hn-code send --mode` overrides it for one turn.

| mode    | calls a script may make                                                                 |
| ------- | --------------------------------------------------------------------------------------- |
| `ask`   | read-only tools: `read_file`, `search`, `find_files`                                    |
| `plan`  | read-only tools: `read_file`, `search`, `find_files`                                    |
| `agent` | all built-in tools; edits and commands gated by the session's allow-rules and approvals |

The model works by running Python scripts (`run_script`) that call these tools; each call is checked, approved and recorded by itself. `run_script` has no permission of its own, and no rule can be made for it. See [Scripts](architecture.md#scripts).

Built-in workspace tools (`hn-code-tools-workspace`):

- `read_file`: read a UTF-8 text file in the project folder (`read_workspace`).
- `search`: search the project folder's text files line by line (`read_workspace`). `path` limits it to one folder or file. It returns up to 200 matches; `max_matches` allows up to 5000, and `count_only` counts all matches, in total and per file, without their text.
- `find_files`: list the project folder's files, optionally by glob or below one folder (`read_workspace`). It returns up to 5000 files by path; `sort` set to `size` returns the largest first, so the limit leaves out only the smallest.
- `edit`: replace text that occurs exactly once in a file (`write_workspace`). When the text is not there, the error shows the most similar place and the first difference, and nothing is changed.
- `write`: create a file or replace its whole contents (`write_workspace`). An approval holds for the change it shows: when the file changed since then, or since the script last read it, nothing is written.
- `run_command`: run a shell command with `/bin/sh -c` in the project folder; per-call `timeout` in seconds; an optional `cwd` starts it in a subfolder or in the session's scratch folder instead (`run_process`, `write_workspace`). `HN_CODE_SCRATCH` holds the path of that folder, which lasts as long as the session and is deleted with it.

Paths are relative to the project folder. An absolute path inside it is turned into the relative one before rules, approvals and clients see it; one outside it is refused. The same holds for `cwd`, which must be an existing folder; one in the scratch folder stays absolute. It only sets where a command starts: the command can still go elsewhere.

`search` and `find_files` leave out what git ignores unless the call sets `include_ignored`. They follow the `.gitignore` files inside the project folder and its `.git/info/exclude`, and nothing outside it: not your global git ignore file, not the `.gitignore` files above a project that is a subfolder of its repository, and not `info/exclude` in a linked worktree. A file that git tracks although a pattern ignores it is left out too. Naming an ignored folder as the `path` of `search` or `find_files` includes it, a file named as the `path` of `search` is always searched, whatever git ignores and `path_glob` says, and `read_file` reads ignored files as usual.

Reads are always allowed. In `agent` mode editing and running commands need a matching session allow-rule or an approval, unless the [saved defaults](#defaults-for-new-sessions) already allow them for new sessions; `ask` and `plan` allow neither. A rule for `run_process` also covers the writes of the same command. **Commands are not sandboxed**: a command can do anything your account can, including outside the project folder. There is no network tool, so there is no network permission. A rule that could never apply (a read rule, or one for an effect no tool declares) is refused instead of stored.

## Plans

In `plan` mode the model can hand in a plan, which waits for your answer.

```text
hn-code plans show --session <session> [<plan>]
hn-code plans accept --session <session> <plan> --start here|fresh [--note <text>]
hn-code plans reject --session <session> <plan>
```

`show` prints the newest plan of the conversation, or the one you name: its id, where it stands and its text. With `--json` it prints `{"plan": …}` with `id`, `version`, `title`, `body`, `state` (`proposed`, `accepted`, `rejected` or `superseded`; `null` for a plan of another branch), `can_answer_now`, `replaced_by`, `decision` and `carried_out_by`.

`accept` starts the work and switches the session to `agent` mode. `--start` is required: `here` continues in the same conversation, `fresh` gives the model the plan alone, while your history stays visible. `--note` adds something for the model. `reject` puts the plan aside; it can still be accepted. To change a plan, send a message that says what should change.

The first answer from any client wins. An answer that cannot be taken now exits 12 and says why: the plan was answered on another device, a newer version exists, the conversation moved on, a response is running, or a message is queued.

`follow --json` prints a `plan` record after the turn that proposed it, and `turn_started` names in `plan` the plan that a turn carries out.

## Defaults for new sessions

```text
hn-code defaults show
hn-code defaults set [--mode ask|plan|agent] [--profile <name|id> | --clear-profile] [--edit ask|allow] [--commands ask|allow]
```

The master stores these once, so every device shares them. A new master starts with `agent` mode, editing allowed and commands allowed, which is: read, edit and run commands without asking. `show` prints the mode, model, and whether editing and commands ask or are allowed; with `--json` it prints `mode`, `default_profile`, `default_profile_name`, `reads`, `edit`, `run_commands` and `commands_sandboxed` (always `false`). `set` replaces the saved values with the current ones plus your flags and needs at least one. The GUI's defaults screen edits the same values. A session created without an explicit mode or profile (for example `hn-code sessions new`) takes the defaults in the same operation that creates it, rules included. Existing sessions keep their own policy.

## The project folder

Sessions work directly in the project folder: what they edit is edited in your checkout, and committing is up to you. When a turn finishes it reports which files changed while it ran. `hn-code sessions ls` marks a session when another one is at work in the same folder.

## Approvals

When a tool call needs approval, the turn waits until someone answers. The first answer wins, from any client.

```text
hn-code approvals [--session <id> [--recent] [--before <seq>]] [--full] [--limit <n>]
hn-code approve <session> <approval> [--remember TOOL:EFFECT[:MATCHER]]
hn-code deny <session> <approval> [--reason <text>]
```

`hn-code approvals` lists pending approvals of every session, or of one session with `--session`; `--recent` adds recently resolved ones, and `--before` continues a long listing. Large arguments are listed as a preview; `--full` reads them completely and also prints the diff of each proposed change. With `--json`, `proposed_diff` holds the changed files and line counts, and with `--full` its `text`; it is `null` when the call has no stored diff. `--remember` approves and adds a session allow-rule:

- `TOOL`: a tool name or `*`.
- `EFFECT`: `write_workspace` or `run_process`.
- `MATCHER`: `*` (any arguments, the default), `argv=WORD…` (commands whose argv starts with these space-separated words) or `glob=PATTERN` (paths matching a glob).

An `argv` rule holds in every subfolder a command may start in, unless the program is itself a relative path such as `./build.sh`: that is another file in another folder, so with a `cwd` it needs its own approval or a `*` rule.

A command that names the session's scratch folder always asks, unless a `*` rule allows it: scripts can write there without asking, so `argv=python3` does not cover a file from it. This covers `cwd`, the program and its arguments, also in the form `--option=path` and through links. It guards against mistakes and is no sandbox: a program can still load scratch files that its command line does not name.

For example `hn-code approve <session> <approval> --remember 'run_command:run_process:argv=cargo test'`. In a project with a [command environment](#command-environment), a `run_process` rule holds only there. The rule counts from then on, also for the later calls of the same script; calls that already wait still need their own answer. The deny reason is shown to the model.

The calls inside a script ask one by one, and several can wait at once. A denial ends the script; what it did before stays done.

`approve` and `deny` exit with code 11 (`approval_resolved`) when the approval was already answered; the message says how and by whom.

## Scripts and their calls

```text
hn-code scripts --session <id> [--turn <id>] [--full] [--after <seq>]
hn-code calls --session <id> <script> [--from <n>]
```

- `scripts` lists the scripts a turn ran, oldest first: those of the active branch's latest turn, or of `--turn`. `--full` prints each complete source, and `--after` continues a long listing.
- `calls` lists the calls one script made, in order. `<script>` is the tool call id `scripts` prints, and `--from` starts at a later call.

## Workspace actions

These run on the session's workspace lane, queued behind other work. They are not mode-gated.

```text
hn-code exec <session> [--cwd <dir>] [--timeout-s <seconds>] [--wait] -- <argv>...
```

- `exec` runs `argv` directly (no shell) in the project folder; `--cwd` is relative to it and must stay inside it. `--timeout-s` kills the command after that many seconds.
- `--wait` waits for the action, prints its output, and sets the exit code from its outcome.

## Exit codes

| code | meaning                                                                                                                                 |
| ---- | --------------------------------------------------------------------------------------------------------------------------------------- |
| 0    | success; with `--wait`, the turn or workspace action succeeded                                                                          |
| 1    | internal failure (runtime, terminal, protocol)                                                                                          |
| 2    | usage error: bad arguments or no master/session to act on                                                                               |
| 3    | local configuration or store failure (`client.db`, key store)                                                                           |
| 4    | the master could not be reached, or refuses this device                                                                                 |
| 5    | the master rejected the request                                                                                                         |
| 6    | pairing failed                                                                                                                          |
| 7    | the deadline passed; a change may or may not have been applied                                                                          |
| 8    | `--wait`: the turn or workspace action failed; `projects env capture`: the capture failed; `sessions summarise`: no summary was written |
| 9    | `--wait`: the turn or workspace action was stopped; `projects env capture`: it was cancelled                                            |
| 10   | `--wait`: the turn or workspace action was interrupted; `projects env capture`: the master stopped                                      |
| 11   | `approve`/`deny`: the approval was already resolved                                                                                     |
| 12   | conflict: nothing changed (see below)                                                                                                   |
| 13   | `--wait`: the turn's last reply was cut off, by an output limit or the content filter                                                   |
| 14   | a question waits for your answer: which model writes the summary (`sessions summary-choice`)                                            |
| 130  | interrupted by Ctrl-C                                                                                                                   |

Exit 12 covers every refused precondition and lost race:

- a queue edit against a stale item revision (rerun, or pass `--rebase`);
- `projects rename` or `projects unarchive` after another client changed the project (rerun);
- `--idempotency-key` already used for a different change;
- `devices revoke` or `masters rm --revoke` of the master's last active device (`last_device`);
- `invites create` rerun with the key of an invite that was used, expired or revoked (`invite_consumed`);
- `projects env` changes against an older revision, a capture while another runs, or an environment that is stale or not kept;
- an answer to a plan that was already answered, was replaced or cannot start now;
- an answer to `summary-choice` that came too late: it was already answered, or the question was withdrawn;
- any other precondition the master refused, such as archiving a busy session.

With `--json`, failures print `{"error": {"kind", "message", "exit_code"}}` on stderr; exit 12 has kind `conflict`.

## Inline TUI

`hn-code` with no command opens the inline TUI on the latest session (or `--session <id>`). Finished history goes to the terminal's scrollback; only the live region at the bottom is redrawn. When stdout is not a terminal, or with `--plain`, it prints the transcript as plain text instead. `--reflow` (`HN_CODE_REFLOW_ON_RESIZE`) reprints the transcript at the new width on resize.

| keys                | action                                                                      |
| ------------------- | --------------------------------------------------------------------------- |
| Enter               | queue the input as the next turn                                            |
| Alt-Enter           | steer the input into the running turn                                       |
| Shift-Enter, Ctrl-J | new line                                                                    |
| Esc                 | stop the running turn                                                       |
| Ctrl-C              | clear the input, or quit when it is empty                                   |
| Ctrl-D              | quit on empty input                                                         |
| Ctrl-Z              | suspend                                                                     |
| Ctrl-R              | regenerate the last turn                                                    |
| Alt-E               | load the last turn's message; Enter resends it as a new branch              |
| Alt-←, Alt-→        | switch the newest fork of the active branch to the previous or next sibling |
| Ctrl-O              | move the keys to the queue panel and back                                   |
| Ctrl-T              | open or close the calls panel of the newest script                          |
| Tab                 | while a plan waits: move the keys to its question and back                  |

In the queue panel, `↑`/`k` and `↓`/`j` select an item, `K`/`J` move it up or down, `s` toggles steer, `c` or Delete cancels it, and Esc leaves the panel. When a change loses a race against another client, `r` rebases it on the current item and `d` discards it.

The composer also takes `/stop`, `/quit` (or `/exit`), `/mode ask|plan|agent|default` and `/model <profile name or id>|default`; `/mode` and `/model` apply to the next turn only. `/plan` is short for `/mode plan`. `/context` prints how much of the model's space is used and by what; the status line shows it as `space 41%`, and as `space 80% ! summaries paused` when little is left and automatic summaries wait after an undo.

`/summarise` lets the model summarise the older messages and read the summary instead of them; words after it say what the summary should pay attention to. While it is written or waits for the model the status line says so, and Esc or `/stop` stops it. When the model writes one by itself in the middle of a response, that also stops the response. A marker in the scrollback then says from where the model reads the summary. `/summary` prints the text and what the model still reads word for word. `/summary undo` lets the model read the older messages again, and `/summary redo` takes that back, until the next message is sent.

`/files` lists the session's scratch folder, and `/files <path>` lists a folder in it or prints a file. A long folder or file is printed in parts: the last line says how much was shown, and `/more` prints the next part. They print into the scrollback, so the terminal's own scrolling and search work on them. When a plan names a file as `$HN_CODE_SCRATCH/<path>` or by its absolute path, the line below the plan gives the command that opens it.

While an approval waits, a prompt takes the composer's place. The keys of this prompt, of the question about a summary and of a queue conflict count only after you have pressed nothing for a second since it appeared; what you type before that stays in your message.

The keys of an approval:

- `a` or `y`: approve. Neither these nor `r` work while the proposed change is still being read.
- `r`: approve and remember the suggested allow-rule shown in the hint (only when one is offered).
- `x`: deny every waiting call of the same script (only when a script asks).
- Tab: show the next waiting approval.
- `↑`, `↓`, Space, Home and End: move through a diff that does not fit.
- `d` or `n`: deny; type a reason for the model, then Enter to deny or Esc to go back.
- Esc outside the reason editor stops the running turn.

A plan is printed in full to the scrollback, and a question above the message field says that it waits. What you type is a message that changes the plan. Tab moves the keys to the question:

- `h`: start here, in this conversation.
- `f`: start fresh, with the plan alone in the model's space.
- `n`: not this plan. It is put aside; `/plan answer` asks again.
- `a`: add or edit a note for the model; Enter or Esc keeps it and goes back.
- Tab or Esc goes back to the message field, and so does any other letter. Enter answers nothing.

When the conversation does not fit the new model, the question which model writes the summary takes the composer's place. It says where each model sends the conversation and what that can cost:

- `o`: the previous model writes it.
- `n`: the new model writes it.
- `k`: use the previous model for this message instead, without a summary. The session keeps the new model. There is no such key when a summary you asked for waits.
- `d`: remove the waiting message, or the request for a summary.
- `r`: check again, when a model cannot be used or the answers could not be read.

A model that cannot be used has no key. When another device answers first, a line says which one and what it chose.

The terminal bell rings when a session awaits approval, when a plan or the question about a summary waits and when a turn finishes or fails. `--no-bell` or `HN_CODE_NO_BELL` turns it off.

## GUI

`hn-code-gui` is the desktop client; see [Using the hn-code GUI](gui.md). It runs the client runtime over the same config directory and `client.db` as the CLI, so masters paired with `hn-code masters add` appear in its sidebar. A master that cannot be reached but has cached sessions shows `offline, cached`, and its sessions stay listed. On a computer with no model it opens Setup, which starts the local master and creates a model, project and session in one screen; the CLI equivalent is `hn-code setup`. `hn-code-gui --demo` shows built-in sample sessions, and `--gallery` shows the UI components; `--config-dir` sets the config directory. On Linux the Nix dev shell puts the windowing and graphics libraries on `LD_LIBRARY_PATH`, so `cargo run -p hn-code-gui -- --demo` opens a window from it.
