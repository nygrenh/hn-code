# Using the hn-code GUI

`hn-code-gui` is the desktop client. It runs the same client runtime as the `hn-code` CLI over the same config directory (see [Using hn-code](cli.md#config-directory-and-clientdb)), so masters, cached sessions and unsent changes are shared between the two.

```text
hn-code-gui [--demo | --gallery] [--config-dir <dir>]
hn-code-gui --reset-db [--config-dir <dir>]
```

- `--demo` shows built-in sample sessions and sends nothing.
- `--gallery` shows every UI component in every state, the design reference.
- `--config-dir` sets the config directory; otherwise `HN_CODE_CONFIG_DIR`, then the platform default, as for the CLI.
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

With no master paired, `hn-code-gui` shows a full-window **Set up hn-code** flow with a
progress header instead of the normal window:

1. **Connect a master**: choose a server on this computer (**Start master and
   connect**; it runs in the background and keeps running after the GUI closes)
   or **Connect** to another with a connection link. Local startup finds
   `hn-code-master` beside the GUI executable or on `PATH`; its startup log is
   `logs/master.log` in the master's data directory.
2. **Device name**: how this computer appears in the master's device list; it
   can be renamed later in **Masters**.
3. **Add a model**: opens the model profile flow below.
4. **Add a project**: a Git repository on the master's computer.
5. **Start a session**: ends with **You are ready to chat** and **Open chat**.

Progress is derived from what the master already has, so closing hn-code mid-way
resumes at the first missing step on the next launch. The GUI has no stop button for the background master; stop it with `hn-code master stop`. **Skip for now** leaves
the flow once a master is paired. Demo mode never shows it.

### Setup checklist

**Setup** in the sidebar (labelled **Setup · finish** while something is
missing) and in the command palette lists the five steps with done, to do or
unknown marks. **Continue setup** returns to the guided flow; **Close** hides
the list.

To pair a new master, choose **Add master…** and paste a connection link (`hn-code://pair?…`) from `hn-code-master invite` on the master's machine, or from another paired device. A label and this device's name are optional. **Pair** connects and registers the master once it accepts; the pasted link is cleared from the form as soon as it is submitted and is never stored. A link works once. Pairing a master that is already registered replaces its stored address and credential and keeps its cache.

For a selected master the pane offers:

- **Connect now** / **Disconnect**.
- **Connect when hn-code starts**: auto-connect; the change applies at the next start.
- **Remove…**: forgets the master here, with its device key, cached sessions and unsent changes. Optionally revoke this device on the master first (the master must be connected); if the revoke fails nothing is forgotten.
- **Devices**: every device paired with the master. Rename one, or revoke it; a revoked device disconnects at once. The master refuses to revoke its last active device.
- **Connection links**: enter a label and lifetime, choose **Review connection link**, then **Create connection link**. The new link is hidden until **Show link** and can be copied into setup on another device; it is dropped when the pane closes. Open invites can be revoked.

**Connect another device** in the sidebar or command palette opens a two-step
flow: name the new device (optional) and how long the link works, then review
and **Create link**. The link is hidden until **Show link**; **Copy link** puts
it on the clipboard. The page then waits for the new device to connect and
shows when it has. On the new device, choose **Connect** in first-launch setup
or run `hn-code setup`. The link works once and expires; it is a temporary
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

Above the composer, the mode and model pickers override the session's mode and model profile for the next turns, from the lists the master reports. When those lists cannot be read, the GUI says so once and asks again when the master reconnects or when you choose refresh in **Model profiles**. **The GUI keeps an override until you change it back**, so every following turn uses it; the CLI's `hn-code send --mode` and `--profile` apply to one turn only.

Under a finished turn, a footer shows the model, the active time and the token usage (input, output, reasoning and cache reads), followed by the billed cost when the provider reported it; an unknown cost is left out rather than shown as zero. When routing served the turn with another model, such as an OpenRouter fallback, a **served by** chip names it. A turn that did not complete shows its outcome and reason instead of the model and time.

On a finished turn you can **regenerate** it, or **edit** its message and resend it; both create a sibling branch. Where a turn has siblings, arrows step between them, which switches the session's active branch.

## Queue

The queue pane shows the active session's lanes: queued and running work, and recently finished items. For a selected item:

- **Move up** / **Move down** within its lane.
- **Steer running turn** / **Send as next turn**: delivers a queued message into the running turn, or as its own turn.
- **Edit**: replaces a queued message's text. The editor first loads the whole message from the master (a row shows only its start); **Save** stays disabled until it is loaded, and if it cannot be read the editor says so and nothing can be saved. A long message is read in chunks of the size the connection negotiated, so **Edit** is disabled until the master is connected. Under the editor, the item's execution attempts (number, start, finish and state) and its retries are listed.
- **Cancel** a queued item; **Retry** a failed, interrupted or stopped one.

A change still on its way shows `sending` or `saving…`. One marked **not saved** is held in memory only (for example a long message that is uploaded first): it is lost if hn-code exits before the master confirms it.

Every edit is checked against the item's revision, the one the editor loaded. When someone else changed the item first, the pane says so and offers **Rebase** (apply your change to the newer item) or **Discard**.

## Model profiles

**Model profiles** in the command palette lists each master's model profiles (name, provider and model, and whether an API key is stored), with a refresh button per master. For a saved OpenAI-compatible profile, **Check models** asks that master to list models using the stored profile and shows the typed outcome, exact configured-id match, and returned ids with context sizes when available. **Add a model profile** opens the wizard on its own page; **Edit** and **Replace key** on a listed profile open the edit flow and the key form. During first launch, **Add a model** in setup opens the same wizard, and once the model exists, **Set up first session** continues to the project wizard.

### Adding a profile

A header shows the steps and your place; **Back**, **Cancel** and the primary button are always at the bottom, Enter continues and Esc goes back. Each step checks its own input and shows the problem next to the field without clearing anything. Steps that do not apply are left out:

1. **Provider**: the master that stores the profile (asked only when several are paired), then **OpenRouter (recommended)**, **OpenAI-compatible**, or **Local model server**. The local choice uses the OpenAI-compatible API and starts with NInfer at `http://127.0.0.1:30000/v1`.
2. **Connection**: the API key and address. OpenRouter needs a key; compatible servers may leave it empty. For a local server, the address must be reachable from the master machine; loopback means the master's own machine, not this GUI's machine. After entering the address, **Find models** checks the server before saving and lets you choose a returned model. A server that asks for a key keeps the other form inputs when you enter it and retry. The key field is masked; it goes only to the master, is never shown again or logged, and is cleared from the form on submit whether or not the master accepts it.
3. **Model**: for OpenRouter, a searchable catalogue of the master's cached copy: id, name, context window, prices per million tokens and a retirement date if announced. Only models that support tools are listed unless you tick **Also show models that cannot use tools**; **Show more** loads the next page, and the refresh button asks the master to fetch the catalogue again (an older copy is marked as possibly outdated; with no copy the list says it is unavailable). Picking a model fills in its context window and longest answer, shown under **Token limits (optional)**; change them only if needed. For a local model, the discovered context size is displayed but only copied into the editable limits when you opt in to using the reported size. **Use a model id that is not listed** takes an id by hand. For an OpenAI-compatible server you type the model name it expects.
4. **Reasoning**, only when the model can reason (or that is unknown): **Let the provider decide**, **Do not think** (explicitly requests no reasoning), **Think a set amount** (an effort level; availability depends on the selected model and endpoint, which may reject unsupported levels), or on OpenRouter **Limit the thinking** with a token budget. OpenRouter can also hide the thinking text while the model still thinks.
5. **Routing and fallbacks**, OpenRouter only and optional: let OpenRouter choose, cheapest, fastest writing or quickest to start first; a switch for providers that do not store or train on prompts; and the fallback models tried in order when the main model is unavailable. **Advanced routing** adds preferred, allowed and ignored providers (a provider cannot be both allowed and ignored), whether other providers may be tried, zero data retention only, requiring support for every setting, allowed precision such as `fp8`, whether ordering applies within the model's providers or across all, and caps on prompt and answer price (dollars per million tokens), minimum speed and longest delay.
6. **Name**: a short name, 1 to 64 characters, suggested from the model; you pick the profile by it when starting a session.
7. **Review**: every choice, with the key shown only as stored securely on the master.

**Create profile** then runs as phases shown on screen: create the profile, then store the API key on the master. A local server is checked again automatically after these writes finish. If the chosen id is absent and the server reports one model, **Use _model-id_** updates the saved profile and checks it again. An authentication failure offers **Replace key** while keeping the profile settings. After the saved check, **Use in a session** enters the session flow with that exact profile selected. If a phase fails the page says why in plain words and offers **Back to the wizard** with the draft intact or a retry of just the failed phase. The done screen offers **Use it in a project**.

### Editing a profile

**Edit** loads a profile into the same wizard without the provider step; the master and provider stay fixed. **Save changes** sends only the fields that differ and says **Nothing changed** when nothing does. Each edit is checked against the profile's revision: if another client changed it first, the wizard says so and keeps your changes; refresh the list and edit again. The done screen reads **Saved** with the profile's name.

**Replace key** on a listed profile asks for a new key. It needs the master connected; the key is masked, sent once and cleared from the form on every submit, and the form reports whether the key was replaced. The old key is never wiped by an edit.

## Transcript

Messages and answers are shown as Markdown: headings, lists, quotes, tables, rules, links and code. HTML is shown as written and images are not loaded. A code block has a **Copy** button for its whole text and scrolls sideways; a command's output shows its first lines until you **Expand** it. Only `http` and `https` links open, on click, in your browser; a link whose text hides its destination is followed by the host name. Very long text is cut on screen with a note, and **Copy** still has all of it.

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
