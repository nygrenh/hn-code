# Using the Tau GUI

`tau-gui` is the desktop client. It runs the same client runtime as the `tau` CLI over the same config directory (see [Using Tau](cli.md#config-directory-and-clientdb)), so masters, cached sessions and unsent changes are shared between the two.

```text
tau-gui [--demo] [--config-dir <dir>]
tau-gui --reset-db [--config-dir <dir>]
```

- `--demo` shows built-in sample sessions and sends nothing.
- `--config-dir` sets the config directory; otherwise `TAU_CONFIG_DIR`, then the platform default, as for the CLI.
- `--reset-db` deletes the shared client database and its SQLite sidecars, then exits without opening a window. Close both clients first. This permanently removes saved master connections, pending commands and cached sessions without prompting; keys and `gui-state.json` remain. Pair again after resetting. A missing database is harmless, and an open database is refused. See [database resets](cli.md#config-directory-and-clientdb).

Layout, panes, saved layouts and settings are kept in `gui-state.json` in the config directory. A damaged file is not fatal: the GUI starts with defaults and shows a notice. On Linux, run it from the Nix dev shell, which provides the windowing and graphics libraries.

## Window

The sidebar lists sessions by master and project, with a search field and the masters list at the bottom. The rest of the window is a dock of panes:

- **Conversation**: the active session's transcript and the composer.
- **Queue**: the active session's work queue.
- **Changes**: diffs of the session's changes.
- **Activity**: notifications across every master.

Panes are moved by dragging their headers, resized by dragging the dividers, and maximised from their header. The command palette lists the panes, layouts and sessions; a layout can be saved under a name and applied later.

### Keyboard

`Ctrl` is `Cmd` on macOS.

| Keys                    | Action                            |
| ----------------------- | --------------------------------- |
| `Ctrl K`                | open or close the command palette |
| `Ctrl B`                | show or hide the sidebar          |
| `Ctrl T`                | switch between light and dark     |
| `Ctrl ,`                | open or close settings            |
| `Alt Shift` + arrow     | move the focused pane             |
| `Escape`                | close the topmost overlay         |
| `Enter` / `Shift Enter` | in the composer: send / new line  |

`Escape` closes one overlay per press, topmost first: the palette, then settings, then model profiles, then the projects dialog, then the masters pane.

## Masters and pairing

Open the masters pane from the sidebar's masters list. It shows every paired master with its connection state.

### First launch

With no master paired, `tau-gui` shows a full-window **Set up Tau** flow with a
progress header instead of the normal window:

1. **Connect a master**: choose a server on this computer (**Start master and
   connect**; it runs in the background and keeps running after the GUI closes)
   or **Connect** to another with a connection link. Local startup finds
   `tau-master` beside the GUI executable or on `PATH`; its startup log is
   `logs/master.log` in the master's data directory.
2. **Device name**: how this computer appears in the master's device list; it
   can be renamed later in **Masters**.
3. **Add a model**: opens the model profile flow below.
4. **Add a project**: a Git repository on the master's computer.
5. **Start a session**: ends with **You are ready to chat** and **Open chat**.

Progress is derived from what the master already has, so closing Tau mid-way
resumes at the first missing step on the next launch. The GUI has no stop button for the background master; stop it with `tau master stop`. **Skip for now** leaves
the flow once a master is paired. Demo mode never shows it.

### Setup checklist

**Setup** in the sidebar (labelled **Setup · finish** while something is
missing) and in the command palette lists the five steps with done, to do or
unknown marks. **Continue setup** returns to the guided flow; **Close** hides
the list.

To pair a new master, choose **Add master…** and paste a connection link (`tau://pair?…`) from `tau-master invite` on the master's machine, or from another paired device. A label and this device's name are optional. **Pair** connects and registers the master once it accepts; the pasted link is cleared from the form as soon as it is submitted and is never stored. A link works once. Pairing a master that is already registered replaces its stored address and credential and keeps its cache.

For a selected master the pane offers:

- **Connect now** / **Disconnect**.
- **Connect when Tau starts**: auto-connect; the change applies at the next start.
- **Remove…**: forgets the master here, with its device key, cached sessions and unsent changes. Optionally revoke this device on the master first (the master must be connected); if the revoke fails nothing is forgotten.
- **Devices**: every device paired with the master. Rename one, or revoke it; a revoked device disconnects at once. The master refuses to revoke its last active device.
- **Connection links**: enter a label and lifetime, choose **Review connection link**, then **Create connection link**. The new link is hidden until **Show link** and can be copied into setup on another device; it is dropped when the pane closes. Open invites can be revoked.

**Connect another device** in the sidebar or command palette opens a two-step
flow: name the new device (optional) and how long the link works, then review
and **Create link**. The link is hidden until **Show link**; **Copy link** puts
it on the clipboard. The page then waits for the new device to connect and
shows when it has. On the new device, choose **Connect** in first-launch setup
or run `tau setup`. The link works once and expires; it is a temporary
credential for one new device.

When a master no longer knows this device, the GUI says so and asks you to pair again from the masters pane.

## Projects and sessions

**Manage projects** in the sidebar opens the projects dialog: the registered projects of every master, and a form to register a repository with a master, a name, its absolute path on the master's machine and an optional default branch (empty means detect). Each project can be renamed, or archived once all its sessions are archived or deleted: while it has live sessions, **Archive** is disabled and says why. An archived project shows **Unarchive**, sent against the revision shown; if another client changed the project first, the dialog says so and you can try again once the list refreshes. A rename is refused when another client changed the project first.

**Project and first session** in the sidebar or command palette is a
step-by-step wizard: master, repository folder (checked for being a Git
repository), name and optional default branch, a model and mode, permissions
for Agent mode, then a review. The repository path belongs to the master's
machine. Every step keeps what you typed when a check fails. If the project is
registered but session creation fails, the project stays and the wizard retries
only the missing part. Closing mid-way asks whether to keep what was created or
remove it.

**New session** on a project, in the sidebar or in the command palette, is the
same wizard for an existing project. Ask and Plan use read-only tools; Agent
can make changes under the permission choice you make: ask first, read freely,
read and edit freely, or your own rules. Confirmation creates the session and
opens its conversation without sending a message to the model. When no model
exists the wizard offers to add one first and returns with the draft intact.

Each session row has a menu to rename, archive, unarchive or delete it;
deleting asks for confirmation and also removes the session's worktree, branch,
log and blobs on the master. **Show archived** lists archived sessions. The search
field filters the loaded sessions as you type; `Enter` searches every
connected master.

A master that cannot be reached shows its cached sessions and marks them `offline · cached`.

### Session settings

Open a session, then choose **Session settings** in the sidebar or command
palette. Change its default model, mode and approval timeout, or keep existing
settings. Review before choosing **Queue settings**. Existing tool allow-rules
are preserved, and the change waits behind work already in the session's turn
lane. The session-detail API does not report the current approval timeout;
blank keeps it, `unlimited` removes the deadline, and a supported duration
sets a new one. Composer overrides remain in effect until you change them.

### Composer and turns

The composer sends to the active session; a turn that cannot be sent puts its text back into an empty composer. While a turn runs, the stop button stops it.

Above the composer, the mode and model pickers override the session's mode and model profile for the next turns, from the lists the master reports. When those lists cannot be read, the GUI says so once and asks again when the master reconnects or when you choose refresh in **Model profiles**. **The GUI keeps an override until you change it back**, so every following turn uses it; the CLI's `tau send --mode` and `--profile` apply to one turn only.

Under a finished turn, a footer shows the model, the active time and the token usage (input, output, reasoning and cache reads), followed by the billed cost when the provider reported it; an unknown cost is left out rather than shown as zero. When routing served the turn with another model, such as an OpenRouter fallback, a **served by** chip names it. A turn that did not complete shows its outcome and reason instead of the model and time.

On a finished turn you can **regenerate** it, or **edit** its message and resend it; both create a sibling branch. Where a turn has siblings, arrows step between them, which switches the session's active branch.

## Queue

The queue pane shows the active session's lanes: queued and running work, and recently finished items. For a selected item:

- **Move up** / **Move down** within its lane.
- **Steer running turn** / **Send as next turn**: delivers a queued message into the running turn, or as its own turn.
- **Edit**: replaces a queued message's text. The editor first loads the whole message from the master (a row shows only its start); **Save** stays disabled until it is loaded, and if it cannot be read the editor says so and nothing can be saved. A long message is read in chunks of the size the connection negotiated, so **Edit** is disabled until the master is connected. Under the editor, the item's execution attempts (number, start, finish and state) and its retries are listed.
- **Cancel** a queued item; **Retry** a failed, interrupted or stopped one.

A change still on its way shows `sending` or `saving…`. One marked **not saved** is held in memory only (for example a long message that is uploaded first): it is lost if Tau exits before the master confirms it.

Every edit is checked against the item's revision, the one the editor loaded. When someone else changed the item first, the pane says so and offers **Rebase** (apply your change to the newer item) or **Discard**.

## Model profiles

**Model profiles** in the command palette lists each master's model profiles (name, provider and model, and whether an API key is stored), with a refresh button per master that lists its profiles and modes again. Under the list, a form adds a profile or edits a listed one.

### Adding a profile

New profiles use three steps: choose a master, provider and credentials; choose
a model and profile name; then review and create. **Back** keeps the draft for
corrections. The review shows the destination master and endpoint without
revealing the API key. **Advanced settings** opens limits, reasoning and
OpenRouter routing before creation. Editing an existing profile retains the
full edit form. During first launch, **Add a model** opens this flow; once the
model exists, **Set up first session** continues to the project wizard.

The review includes the reasoning choice. **Off** explicitly requests disabled
reasoning for OpenAI-compatible endpoints; higher efforts, token budgets and
hidden reasoning text are offered only where the provider supports them.

The form takes a master (when more than one is paired), a name, a provider, the model id, an optional base URL (blank means the provider default) and the API key. The provider picker offers the kinds the master reports and this build knows: **OpenAI-compatible** for any chat-completions endpoint, or **OpenRouter**. The key field is masked; the key is sent once with the profile and cleared from the form when you submit, whether or not the master accepts it, and is never shown again or logged. Leave it blank for a provider that needs none. A refused profile keeps the other fields for a fix and shows why.

**Replace key** on a listed profile replaces its stored API key. It needs the master connected; the new key is masked, sent once, and cleared from the form on every submit, whether or not the master accepts it.

### OpenRouter model catalogue

For OpenRouter, **Browse catalogue** under the model field lists the master's cached copy of OpenRouter's models. The list follows the model field once typing pauses, matching on that text. Each entry shows the model id and name, context window, prompt and completion price per million tokens, and a retirement date if one is announced. By default only models that support tools are listed; **Without tools too** lists every model. **More** loads the next page, and the refresh button asks the master to fetch the catalogue again. When that fetch fails the master's older copy is listed and marked as possibly outdated; when no copy can be read the list says the catalogue is unavailable.

Pressing an entry uses it as the model and prefills the context window and max output from the catalogue. **+ fallback** appends it to the routing section's fallback models instead.

### Limits and reasoning

**Limits** set the context window and max output in tokens; blank means the provider default. **Reasoning** is the provider default, off, an effort level, or (OpenRouter only) a token budget. OpenAI-compatible endpoints offer efforts up to `high`; OpenRouter offers higher ones too. OpenRouter profiles can also **hide reasoning text**: the model still reasons but its text is not returned. Changing the provider drops choices the new one does not take.

### Routing

OpenRouter profiles have a collapsible **Routing** section; every blank field or `default` choice leaves OpenRouter's own default:

- **Model fallbacks**: model ids tried in order when the model is unavailable; distinct and different from the model.
- **Providers**: a preferred order, an allow list and an ignore list of provider slugs (a slug cannot be both allowed and ignored); whether other providers may serve when the preferred ones cannot; whether providers that collect data may serve; requiring support for every request parameter; zero data retention only; and allowed quantizations (such as `fp8` or `bf16`).
- **Sort** by price, throughput or latency, optionally with a partition.
- **Caps**: maximum prompt and completion price in dollars per million tokens, minimum throughput in tokens per second, and maximum latency in milliseconds.

### Editing a profile

**Edit** on a listed profile loads it into the form; **Cancel** returns to adding. The master and provider are fixed while editing, and the key is changed only with **Replace key**. **Save** sends only the fields that differ from the profile as listed, and says so when nothing changed. Each edit is checked against the profile's revision: if another client changed it first, the form says so and keeps your changes; refresh the list and edit again. After a save the form shows the saved profile for further edits.

## Approvals

A tool call that needs approval shows a card inline in the transcript, with its effects. The badge in the top bar counts approvals waiting on any master.

- **Approve** once.
- **Approve & remember…** approves and adds a session allow-rule. The card suggests one (this command, this path, or this tool) that can be edited before confirming.
- **Deny…** asks for an optional reason, which is passed to the model.

The first answer from any client wins; a card answered elsewhere shows who resolved it.

## Notifications

Approvals waiting, turns finished and turns failed appear as toasts; clicking one opens its session. Only a few are shown at once, the oldest dropping first, and an approval's toast goes away once it is answered. The Activity pane lists notifications across masters.

While the window is unfocused, the GUI can also send desktop notifications. On Linux this uses `notify-send`; where it is missing, nothing is sent.

## Settings

Settings (`Ctrl ,`) apply immediately and are saved:

- **Theme**: system, light or dark; and an accent colour.
- **Font sizes** for the interface and for code.
- **Sidebar width**.
- **Reduce motion**: turns animations off.
- **Toasts** and **desktop notifications**, each on or off.
- **Reset to defaults**.
