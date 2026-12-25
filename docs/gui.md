# Using the hn-code GUI

`hn-code-gui` is the desktop client. It runs the same client runtime as the `hn-code` CLI over the same config directory (see [Using hn-code](cli.md#config-directory-and-clientdb)), so masters, cached sessions and unsent changes are shared between the two.

```text
hn-code-gui [--demo | --gallery] [--config-dir <dir>]
hn-code-gui --reset-db [--config-dir <dir>]
hn-code-gui --clear [--config-dir <dir>]
```

- `--demo` shows built-in sample sessions and sends nothing.
- `--gallery` shows every shared UI component in every state: the design reference (see [Design system](#design-system)).
- `--config-dir` sets the config directory; otherwise `HN_CODE_CONFIG_DIR`, then the platform default, as for the CLI.
- `--clear` is for developers, since schemas change without migrations: it stops the local master, moves its data directory and the config directory (shared with the CLI) to `<dir>.old`, replacing an older backup, then starts. It refuses while a client is open or a directory holds files hn-code did not create. Captured environments stop working in the backup: their links no longer keep the Nix store paths, which the next garbage collection may delete.
- `--reset-db` deletes the shared client database and its SQLite sidecars, then exits without opening a window. Close both clients first. This permanently removes saved master connections, pending commands and cached sessions without prompting; keys and `gui-state.json` remain. Pair again after resetting. A missing database is harmless, and an open database is refused. See [database resets](cli.md#config-directory-and-clientdb).

Layout, panes, saved layouts, settings and the composer's mode and model choices are kept in `gui-state.json` in the config directory. A damaged file is not fatal: the GUI starts with defaults and shows a notice. On Linux, run it from the Nix dev shell, which provides the windowing and graphics libraries.

## First launch: Setup

When nothing can run a session yet, Setup replaces the window. That is the case with no master paired, and with a connected master that has no model profile. It asks for two things and has one button:

- **Model.** The GUI starts the master of this computer on launch when none runs (it keeps running after the GUI closes; stop it with `hn-code master stop`) and pairs with it. It then asks that master to look for a model server on the usual local addresses. A server that answers is used as found: its models are listed, **Change model** picks another, and a server that wants an API key asks for it first. **Use something else** offers **OpenRouter** or **OpenAI or compatible** instead: an API key, a model id and, for a compatible server, an address. **Look again** repeats the search.
- **Project.** **Choose project** opens a folder browser (see [New session](#new-session)).
- **Start coding** saves the model profile, opens the project, points the saved defaults at the model, and starts the session, one step at a time. A step that fails says which and offers **Retry** for that step only. The button is disabled with the reason beside it until both parts are chosen.

While no master answers, Setup offers **Set up on this computer** or **Use another computer**; the second takes a connection link (see [Masters and pairing](#masters-and-pairing)). If commands would run without asking, Setup says so and offers **Change this** (see [Session defaults](#session-defaults)). Once a session has started, Setup does not come back. The master's startup log is `logs/master.log` in its data directory. Demo mode never shows Setup.

## Window

The sidebar has actions for **New session**, **Connect another device** and, with a session open, **Session settings**; then recent sessions, then sessions by project with a search field, and the masters list at the bottom. The rest of the window is a dock of panes:

- **Conversation**: the active session's transcript and the composer.
- **Queue**: the active session's work queue. It is closed by default; when it holds failed items a top-bar button, for example "1 queue problem", opens it.
- **Activity**: what needs you, across every master.
- **Changes**, **Editor** and **Terminal** are not built yet. They stay out of the Panes menu and the palette; saved layouts that mention them still load.

Panes are moved by dragging their headers, resized by dragging the dividers, and maximised from their header. The command palette lists the panes, layouts and sessions. Built-in layouts are **Focus conversation** and **Queue and activity**; **Save current layout** keeps the current arrangement under a name, and **Reset layout** restores the default.

### Keyboard

`Ctrl` is `Cmd` on macOS.

| Keys                    | Action                                    |
| ----------------------- | ----------------------------------------- |
| `Ctrl K`                | open or close the command palette         |
| `Ctrl B`                | show or hide the sidebar                  |
| `Ctrl T`                | switch between light and dark             |
| `Ctrl ,`                | open or close settings                    |
| `Ctrl .`                | stop the running work                     |
| `Ctrl J`                | go to the next approval, plan or question |
| `Alt Shift` + arrow     | move the focused pane                     |
| `Escape`                | close the topmost overlay                 |
| `Enter` / `Shift Enter` | in the composer: send / new line          |

### The prompt logo

The head of the sidebar is a small terminal prompt, `› hn-code`. It is still unless something happens:

- While any session works, a block cursor blinks at the end.
- A waiting approval asks on a new line (`run cargo? [y/N]`); the answer is echoed there. It only shows the question; answer on the approval card.
- A failed turn prints why. A failure you were not looking at also leaves `[1]` until you look at that session.
- The sign is a red `#` whenever edits and commands run without asking, in every mode. `--plan` and `--read-only` show those modes.
- A lost master turns it into a stopped shell.

Rarely, it does something on its own while the window is focused. With the sidebar closed it shrinks to the sign and cursor in the top bar. **Reduce motion** in Settings swaps frames without any animation. What it has already shown is kept in `gui-logo.json` in the client config directory, so rare things stay rare.

`--gallery` fires each event and forces each variant.

## Masters and pairing

Open the masters pane from **Manage** in the sidebar's masters list. It shows every paired master with its connection state.

To pair a master, choose **Add master…**, or in Setup **Use another computer**, and paste a connection link (`hn-code://pair?…`) from `hn-code-master invite` on the master's machine, or from another paired device. A label and this device's name are optional. The form can also start the master of this computer. The pasted link is cleared from the form as soon as it is submitted and is never stored. A link works once. Pairing a master that is already registered replaces its stored address and credential and keeps its cache.

For a selected master the pane offers:

- **Connect now** / **Disconnect**.
- **Connect when hn-code starts**: auto-connect; the change applies at the next start.
- For a master on this computer: **Start**, **Stop**, **Restart** and **Open log folder**.
- **Remove…**: forgets the master here, with its device key, cached sessions and unsent changes. Optionally revoke this device on the master first (the master must be connected); if the revoke fails nothing is forgotten.
- **Devices**: every device paired with the master. Rename one, or revoke it; a revoked device disconnects at once. The master refuses to revoke its last active device.
- **Connection links**: open links, which can be revoked, and **Create connection link** with a label and a lifetime.

**Connect another device** in the sidebar or command palette asks for the new device's name (optional) and how long the link works, then **Create link**. The link is hidden until **Show link**; **Copy link** puts it on the clipboard. The page then waits for the new device to connect and shows when it has. On the new device, choose **Use another computer** in Setup or **Add master…**, or run `hn-code setup`. The link works once and expires; it is a temporary credential for one new device.

When a master no longer knows this device, the GUI says so and asks you to pair again from the masters pane.

## Projects and sessions

### New session

**New session** in the sidebar or command palette opens one screen with a project, a summary of the saved defaults and **Start session**.

- **Project**: a registered project, or **Choose a folder** / **Another folder**, which opens the folder browser. The browser lists the master's folders when the master runs on this computer, and marks Git repositories with their branch or commit. For a master on another computer it cannot list folders: type the full path there. A folder that cannot be a project says why and what to do (not a Git repository, inside a repository, a file, unreadable, inside hn-code's own data). A new folder is registered as a project when the session starts.
- **Defaults**: the screen lists what the session may do without asking, with **Change this** to open [Session defaults](#session-defaults). A warning shows when commands run without asking.
- **Advanced**, shown when the master has more than one model profile: use another model than the saved default for this session.
- **Start session** creates the session in the project folder and opens its conversation without sending a message to the model. If a step fails, the screen says which and retries only that step.

The **+** on a project row starts a session in that project at once, with the saved defaults. **Manage projects** (the **+** in the **Projects** header) lists the registered projects of every master. **Add project** there opens New session. Each project can be renamed, or archived once all its sessions are archived or deleted: while it has live sessions, **Archive** is disabled and says why. An archived project shows **Unarchive**, sent against the revision shown; if another client changed the project first, the dialog says so and you can try again once the list refreshes. A rename is refused when another client changed the project first.

Sessions work directly in the project folder, your own checkout. Nothing is copied, branched or committed for you.

Each session row has a menu to rename, archive, unarchive or delete it; deleting asks for confirmation and removes the session's log and blobs on the master; the project folder stays. The eye button in the **Projects** header toggles **Show archived**. The search field filters the loaded sessions as you type; `Enter` searches every connected master. A master that cannot be reached shows its cached sessions and marks them `offline, cached`.

### Command environment

**Environment** on a project in **Manage projects** shows what the project's commands run with, and the project's row says when a capture runs, failed, waits or is in use. By default commands use the master's own environment; a project with a Nix flake can capture its dev shell instead.

- **Set up** / **Change inputs** names the dev shell and the files it reads besides `flake.nix` and `flake.lock`.
- **Capture…** first lists the commit, the files and the variables. **Capture** then runs the project's Nix code on the master, for exactly what was shown. A running capture can be cancelled, and it goes on when the page closes.
- **Review** on a finished capture lists what it holds and which command rules of the project's most recent sessions stop applying. **Use it for commands** makes commands use it.
- When an input changes, the page says that the environment is stale, and commands are refused until you capture again. **Use the old one anyway** keeps the old capture.
- **Clear** goes back to the master's own environment.

A failed capture shows its reason; so does a master without Nix or on a system without support. The page reads a running capture again at a slow interval, and stops when it closes or the master disconnects.

### Session defaults

**Session defaults** in the command palette, or **Change this** where a screen shows the defaults, opens the defaults every new session starts with:

- **How it works**: the mode. **Answer questions** and **Plan first** read the project and never edit files or run commands, whatever the permissions say. **Do the work** reads, edits files and runs commands.
- **Without asking**: whether editing files and running commands wait for an approval. Reading never asks. Allowing commands carries a warning that they are not sandboxed.
- **Model**: the model profile new sessions use.

A change saves at once. The defaults live on the master and are shared by every device; they apply to new sessions only, and existing sessions keep their own. A new master starts with `agent` mode and editing and commands allowed.

### Session settings

Open a session, then choose **Session settings** in the sidebar or command palette. Change its default model, mode and approval timeout, or its own allow-rules (a preset or your own rules; rules apply to this session only). The page opens with **Allowed without asking right now**, read from the session's live rules (reading, editing, running commands, and a note when narrower rules exist), so it matches what the session really does. Existing rules are kept unless you remove them (with a rule present, the first preset reads **Don't add anything**), a command rule made while the project uses a captured [command environment](#command-environment) holds only there, and rules that do not apply now say so. The change waits behind work already in the session's turn lane. The session-detail API does not report the current approval timeout; blank keeps it, `unlimited` removes the deadline, and a supported duration sets a new one.

### Scratch files

The model's scripts keep temporary files in the session's scratch folder. To look at them, choose **Scratch files** in the session's menu in the sidebar, in **Session settings**, in the command palette or on a plan. The dialog only reads; nothing in it changes or deletes a file.

- A folder lists names, sizes and times. Click a folder to open it and use the arrow beside the path to go back up. An entry that cannot be opened says why.
- A text file shows its lines with their numbers. A line that is too long for the window goes on in the next row, without a number of its own. Control characters are written out, such as `\u{1b}`.
- A long folder or file loads in parts. The bottom line says how much is shown, and **Show more** reads on. The dialog stops at a few megabytes and then names the CLI command that gets the whole file.
- A file that is not text only shows its size.

The dialog reads again when a script ends, and with **Refresh**. If a read fails, what was read before stays, with the reason and **Try again** above it.

### Composer and turns

The composer sends to the active session; a turn that cannot be sent puts its text back into an empty composer. While work runs, **Stop** (`Ctrl .`) stops it, and a message sent meanwhile is queued.

In the composer, a model chip and a mode chip (**How hn-code works**) override the session's mode and model for the next turns, from the lists the master reports. The mode list has one entry per mode; the session's own mode is simply the selected one. In **Do the work** mode a permission chip beside them says what the session may do without asking, for example **Edits and commands allowed** (amber when commands are allowed); it is read from the session's rules and opens Session settings. Messages waiting to be sent, whether queued behind a running turn or still being sent, appear as lines above the composer with their state, such as **Sends after the current response**, without opening the Queue. When those lists cannot be read, the GUI says so once and asks again when the master reconnects or when you choose refresh in **Model profiles**. The GUI keeps an override until you change it back, and remembers it across restarts on this device only; the CLI's `hn-code send --mode` and `--profile` apply to one turn only. A chip opens its choices just above itself. In a narrow pane the chips shrink to icons and the connection line is dropped; Send stays in place.

Beside the model chip, a small ring with a number says how much of the model's space the next message uses, for example **41%**. It gains a `!` when the space runs low and an `x` when it is full; when the size of the model's window is not known it shows the used tokens and no ring. Press it for the details: what uses the space, how much is left and what is kept for the reply. Numbers that rest on an estimate say "about", and one that a newer value is about to replace is dimmed and says **(updating)**.

When little space is left, the number has a `!` and the model summarises the older messages before its next response, also in the middle of a long one. You need not do anything. The details say after how many more tokens that happens. With an `x` even a summary would not free enough space: choose a model with more space, or start a new session.

Under a finished turn, a footer shows the model and the active time; its tooltip holds the token usage (input, output, reasoning and cache reads), followed by the billed cost when the provider reported it; an unknown cost is left out rather than shown as zero. On the newest turn it also holds the cost of the whole session, summaries and all branches included. When routing served the turn with another model, such as an OpenRouter fallback, a **served by** chip names it. A turn that did not complete also shows its outcome and reason. Hovering a turn, or tabbing to it, shows icons to copy the response and, on the last turn, to regenerate it; a message of yours shows icons to copy and edit it.

On a finished turn you can **regenerate** it, or **edit** its message and resend it; both create a sibling branch. Where a turn has siblings, arrows step between them, which switches the session's active branch.

## Queue

The queue pane shows the active session's work in three groups: **Now** (running), **Next** (queued) and **Done**. Finished internal work, such as titles, is left out. For an item:

- **Move up** / **Move down** within its lane.
- **Send during the response** / **Send after the response**: delivers a queued message into the running turn, or as its own turn.
- **Edit**: replaces a queued message's text. The editor first loads the whole message from the master (a row shows only its start); **Save** stays disabled until it is loaded, and if it cannot be read nothing can be saved. **Details** lists the item's execution attempts (number, start, finish and state) and its retries.
- **Cancel** a queued item; **Retry** a failed, interrupted, stopped or cut-off one.

A change still on its way shows `Waiting to send`, `Saving…` or `Waiting for confirmation`; one that lost a race says `Resolve the conflict to continue`.

Every edit is checked against the item's revision, the one the editor loaded. When someone else changed the item first, the pane says so and offers **Rebase** (apply your change to the newer item) or **Discard**.

## Model profiles

**Model profiles** in the command palette lists each master's model profiles (name, provider and model, and whether an API key is stored), with a refresh button per master. For a saved OpenAI-compatible profile, **Check models** asks that master to list models using the stored profile and shows the typed outcome, exact configured-id match, and returned ids with context sizes when available. **Add a model profile** opens the wizard on its own page; **Edit** and **Replace key** on a listed profile open the edit flow and the key form. Setup connects a first model without this wizard; the wizard is for everything else.

### Model servers

Below the profiles, **Model servers** lists each server they use, with its settings and its profiles. All sessions and profiles on one server wait in one queue. **Change** opens the settings:

- **Requests at once**: how many requests the server gets at the same time; empty means no limit.
- **Who goes next**: **Finish one response first**, or **Take turns** after each step. While a tool of a response runs long, the next response goes ahead and finishes first.
- **Longest wait for the first word**: the time limit of a started request. Time in the queue does not count.

A new limit or order holds at once; the time limit holds from the next response.

### Adding a profile

A header shows the steps and your place; **Back**, **Cancel** and the primary button are always at the bottom, Enter continues and Esc goes back. Each step checks its own input and shows the problem next to the field without clearing anything. Steps that do not apply are left out:

1. **Provider**: the master that stores the profile (asked only when several are paired), then **OpenRouter (recommended)**, **OpenAI-compatible**, or **Local model server**. The local choice uses the OpenAI-compatible API and starts with NInfer at `http://127.0.0.1:30000/v1`.
2. **Connection**: the API key and address. OpenRouter needs a key; compatible servers may leave it empty. For a local server, the address must be reachable from the master machine; loopback means the master's own machine, not this GUI's machine. After entering the address, **Find models** checks the server before saving and lets you choose a returned model. A server that asks for a key keeps the other form inputs when you enter it and retry. The key field is masked; it goes only to the master, is never shown again or logged, and is cleared from the form on submit whether or not the master accepts it.
3. **Model**: for OpenRouter, a searchable catalogue of the master's cached copy: id, name, context window, prices per million tokens and a retirement date if announced. Only models that support tools are listed unless you tick **Also show models that cannot use tools**; **Show more** loads the next page, and the refresh button asks the master to fetch the catalogue again (an older copy is marked as possibly outdated; with no copy the list says it is unavailable). Picking a model fills in its context window and longest answer, shown under **Token limits (optional)**; change them only if needed. Next to the context window the form and the review say where its size came from: set by you, from the model catalogue, or reported by the server. Changing the number makes it yours. A size you set stays when the model or address changes; a reported one is replaced by the new model's size, or cleared when that is unknown. For a local model, the discovered context size is displayed but only copied into the editable limits when you opt in to using the reported size. **Use a model id that is not listed** takes an id by hand. For an OpenAI-compatible server you type the model name it expects.
4. **Reasoning**, only when the model can reason (or that is unknown): **Let the provider decide**, **Do not think** (explicitly requests no reasoning), **Think a set amount** (an effort level; availability depends on the selected model and endpoint, which may reject unsupported levels), or on OpenRouter **Limit the thinking** with a token budget. OpenRouter can also hide the thinking text while the model still thinks.
5. **Routing and fallbacks**, OpenRouter only and optional: let OpenRouter choose, cheapest, fastest writing or quickest to start first; a switch for providers that do not store or train on prompts; and the fallback models tried in order when the main model is unavailable. **Advanced routing** adds preferred, allowed and ignored providers (a provider cannot be both allowed and ignored), whether other providers may be tried, zero data retention only, requiring support for every setting, allowed precision such as `fp8`, whether ordering applies within the model's providers or across all, and caps on prompt and answer price (dollars per million tokens), minimum speed and longest delay.
6. **Name**: a short name, 1 to 64 characters, suggested from the model; you pick the profile by it when starting a session.
7. **Review**: every choice, with the key shown only as stored securely on the master.

**Create profile** then runs as phases shown on screen: create the profile, then store the API key on the master. A local server is checked again automatically after these writes finish. If the chosen id is absent and the server reports one model, **Use _model-id_** updates the saved profile and checks it again. An authentication failure offers **Replace key** while keeping the profile settings. After the saved check, **Use in a session** closes the wizard; start a session from **New session**. If a phase fails the page says why in plain words and offers a retry of just the failed phase.

### Editing a profile

**Edit** loads a profile into the same wizard without the provider step; the master and provider stay fixed. Only the fields that differ are sent, and the wizard says **Nothing changed** when nothing does. Each edit is checked against the profile's revision: if another client changed it first, the wizard says so and keeps your changes; refresh the list and edit again.

**Replace key** on a listed profile asks for a new key. It needs the master connected; the key is masked, sent once and cleared from the form on every submit, and the form reports whether the key was replaced. The old key is never wiped by an edit.

## Transcript

Messages and answers are shown as Markdown: headings, lists, quotes, tables, strikethrough, rules, links and code. HTML is shown as written and images are not loaded. A code block has a language label, a **Copy** button for its whole text, and scrolls sideways; it has no syntax colours. Only `http` and `https` links open, on click, in your browser; a link whose text hides its destination is followed by the host name. Very long text is cut on screen with a note, and **Copy** still has all of it.

What the assistant does appears between its messages as short rows:

- A tool call is one row: a verb and its subject (`Read src/main.rs`, `Searched`, `Listed files`, `Edited`, `Wrote`, `Ran cargo test`, or `Used` for other tools). While it runs the verb is in the present tense and the last lines of output show. A finished edit shows how many lines it added and removed; a command shows **Done** or **Failed**.
- A script is one **Ran script** row named after its short description, or its first comment or statement when it has none. While it runs it shows how many calls have finished, the calls in flight and the elapsed time; afterwards how many calls it made, and how many failed or were denied. A failed script says so and never **Done**. Opened, it shows the source, what the script printed and its calls, a page at a time.
- The chevron opens what the call did: the change as a diff, else the command's output (the first lines until you **Expand** it), else why it failed.
- A **Thought** row is the model's reasoning, one line until opened.
- A line under the transcript says what is going on: **Working…**, **Waiting for the model, 2 ahead**, **Waiting for you** or **Stopping…**. **Jump to latest** brings the view back to the end after you scroll away; while you are at the end the transcript follows new output.

## Plans

In **Plan first** mode the model can hand in a plan. When its response is done, a card at the end of the conversation shows the version, the title and the plan as Markdown. A long plan shows its start, with **Show all of the plan** below it, so the answers stay close.

- **Start here** carries the plan out in this conversation. The line below says how much of the model's space is already used.
- **Start fresh** carries it out with the plan alone in the model's space. Your history stays visible.
- **Not this plan** puts it aside. Nothing starts.

Both ways to start switch the session to **Do the work**. No answer is preselected and Enter in the optional note does not answer. To change the plan, type what should change in the message field; the next version then replaces this one, which folds to one line.

`Ctrl J` moves to the note of a waiting plan; Tab goes on to the answers. A plan that was put aside can still be accepted: open its row in the transcript. If the plan cannot be started now, for example because a message is queued, the card says why and what to do. The first answer from any client wins, and the others show it with the name of the device.

A plan can name scratch files as `$HN_CODE_SCRATCH/<path>` or by their absolute path. A path with spaces has to be in backticks. The card and the plan's row then have a button for each, and always one for all [scratch files](#scratch-files). These are the current files: they may have changed since the plan was written, while the plan's text never changes.

Work on a plan begins with a line such as **Started fresh from the accepted plan**, which opens the plan. Your note, if you added one, follows as a message.

## Summaries

A summary frees space: the model writes down what the conversation is about and reads that instead of the older messages. You keep them all. Ask for one with the button beside the number for the model's space, with **Summarise now** in its details or in the command palette, or by sending `/summarise`. Words after the command say what the summary should pay attention to, for example `/summarise the retry limits`. It is written by the session's model, so it costs money like a response, and it waits until the current response is done.

While it is written, a box at the end of the conversation says so, also how many requests go to the model first, and **Stop** ends it. When the model writes one by itself, the line below the response says the same instead of "Working…", and **Stop** ends the summary and the response. When it is done the box stays as a marker, at the place from where the model reads the summary instead:

- **Show summary** opens the text, who wrote it, and which messages the model still reads word for word.
- **Undo summary** lets the model read the older messages again. **Use summary again** takes that back. Neither is offered while a response runs, and the way back only until you send the next message.
- Work that started fresh from a plan has such a marker too, which can be undone in the same way.

The model also writes one by itself when little space is left, or when it refuses the conversation as too long. Its box stands where that happened, also between two steps of one response, and says why. After **Undo summary** it waits with that until the space is full, and the details of the model's space say so. If such a summary fails, the response goes on without it while there is space; when there is none, the response ends and says why.

If no summary could be written, the box says why, that nothing was removed, and offers **Try again** when you asked for the summary. If there was nothing to summarise, a card says so; nothing was sent to the model and nothing changed.

### Which model writes the summary

When you switch to a model that cannot read the whole conversation, it must be summarised before your next message is sent. A card then takes the place of the message field and asks which of the two models writes the summary. It shows how long the conversation is and how much the new model can read. Under each model it says where the conversation is sent, in how many parts, and the most it can cost, that there is no provider charge because the model runs on your own computer or network, or that the price is not known. No answer is suggested. A model that cannot be used is disabled and the card says why; after you fixed that, such as a missing API key, **Check again** reads it anew.

Your message waits and is not sent until you answer. **Use <previous model> for this message instead** sends it to the previous model, which can still read everything, so nothing is summarised. Only this message changes: the session keeps the new model, and the message keeps its other settings. It is not offered when the previous model cannot be used or when a summary you asked for waits.

**Remove the message**, or **Remove the request** for a summary you asked for, takes it back, which also withdraws the question. A draft you were writing is kept and comes back with the message field.

The first answer from any client wins. If another device answers, or the question is withdrawn, the card goes away and a notification says what happened. When the connection drops while you answer, the card says that the answer waits to be sent or confirmed.

## Approvals

A tool call that needs approval shows a card inline in the transcript, with a question such as "Let hn-code edit this file?" and what it would touch. The badge in the top bar counts approvals, plans and questions waiting on any master and opens Activity.

- **Allow once**.
- **Allow for this session** adds a session allow-rule. It appears when a rule can be suggested; its tooltip names the rule. A second step, **Don't ask again this session for:**, offers plain choices, narrowest first: **Commands starting with…** (you type the start of the command) or **Every command**, and **Files matching…** or **Every file change** for edits. A call that cannot be narrowed safely starts on the narrow choice with its field empty, so "allow everything" is never the default.
- **Don't allow** asks for an optional reason, which is passed to the model.

Calls inside a script ask one by one under the script's row, each with the source line it comes from. A few cards show at a time, with **Previous** and **Next** for the rest, and **Next waiting for you** (`Ctrl J`) moves through them and then to a question in another session and to waiting plans. **Deny all from this script** refuses every waiting call. Any denial ends the script; what it already did stays done.

When a request is too large for the card, the card reads the complete arguments first, and allowing stays disabled until they are shown. If they cannot be read you can still refuse.

The first answer from any client wins; a card answered elsewhere shows who resolved it, by device name or as **this device**.

## Activity and notifications

What the GUI tells you depends on where it can say it. Each fact appears in exactly one of three ways: inline where it happens, as a quiet signal that follows state, or as a card.

**Activity pane.** It lists what needs you (approvals, plans, questions, failed turns, interrupted work) above earlier items, across every master. Each entry can **Open session** or **Copy details**; an approval can be answered right there with **Approve** or **Deny**.

**Inline.** A failure of something you just did is shown at that thing, never as a card:

- A message that was not sent shows **Not sent** in the composer, with the draft kept.
- An edited resend that failed stays in its editor with the reason.
- A session that cannot be opened says so in the conversation pane, with **Try again**.
- A queue that cannot be refreshed or changed says so in the Queue pane.
- Model profiles that cannot be refreshed say so in the profile picker, with **Try again**.
- An empty queued message disables **Save** with the reason beside it.

**Ambient signals.** These follow state, appear and disappear on their own, and never move the layout:

- The sidebar marks a session that finished while you were elsewhere with a quiet dot, no word; opening the session clears it. Working, needs you, a plan that waits (**Plan ready for you**) and failed keep their dot and word.
- The pane toggles in the header carry a count while their pane is closed: approvals, plans and questions waiting on **Activity**, items needing attention on **Queue**.
- The left of the status line shows at most one persistent fact, such as **Changes held in memory** or that the folder is shared with another session.

**Cards.** Cards float in a lane at the bottom right, over the content; they never move panes, and only the cards take clicks. The lane holds a few cards at once; the rest sit behind a **+N more** chip that expands it, and **Show fewer** folds it again. A card has a headline, an optional detail, at most one follow-up button (such as **Open**, **Undo** or **Open Masters**), and a ✕ to dismiss. **Copy** appears only on cards with technical detail. Repeats of the same fact are one card with a count (`×3`) instead of a stack.

- _Passing_ cards expire on their own: undo offers last for the undo window, other information a few seconds, trouble somewhat longer.
- _Sticky_ cards stay until the cause is gone or you dismiss them: an approval, a plan or a question waiting (also gone once answered anywhere, or once you open its session), a master that needs pairing or whose key changed, a local store that failed, a stopped background task.
- A card is not shown for something you are already looking at: the window is focused and the session's conversation (or the open Masters dialog) is on screen. If it becomes visible later, the card is withdrawn.
- Approvals, plans and questions waiting appear as a sticky card when unseen; a failed turn as a passing error card when unseen; a finished turn never as a card, only as the sidebar dot and an Activity entry. Interrupted work becomes a card only when it may have changed files.

**Desktop notifications.** The **Desktop notifications** setting is **When the window is in the background** (the default) or **Off**. In the background, approvals, plans and questions waiting, finished turns and failed turns send an OS notification; nothing else does. On Linux this uses `notify-send`; where it is missing, nothing is sent. A session's new notification replaces its previous one. Finished and failed turns notify at most once per session every 30 seconds; approvals, plans and questions are never held back. Regaining focus does not retract notifications already shown.

The gallery (`hn-code-gui --gallery`) shows every card kind under **Notification lane**.

## Settings

Settings (`Ctrl ,`) apply immediately and are saved:

- **Theme**: system, light or dark; and an accent colour.
- **Font sizes** for the interface and for code.
- **Sidebar width**.
- **Reduce motion**: turns animations off.
- **Desktop notifications**: when the window is in the background (default), or off.
- **Reset to defaults**.

## Design system

Every screen is built from shared components, and every component from design tokens, so a change to the look is made in one place. Under `crates/binaries/gui/src`:

- `theme/`: the tokens. `Pal` holds the colours of one mode; `tokens` holds the scales `Spacing`, `Radius`, `Type`, `IconSize`, `Control`, `Extent`, `Elevation` and `Motion`. Sizes scale with the user's font setting.
- `ui/`: the components (`Action`, `Field`, `ChoiceRow`, `Callout`, `Modal`, `ToolRow`, `CodeBlock` and the rest). A screen asks the per-frame `Ctx` for tokens (`ctx.space(Spacing::Md)`, `ctx.pal`) and never names a number or a colour.
- `client-present` (a separate crate): the wording. Screens take their text from it, so the CLI, the inline TUI and the GUI say the same thing.
- `gallery/`: `hn-code-gui --gallery` shows every component in every state, in both themes.

Rules, enforced by the `hn-code-conventions` check in hk and `scripts/verify.sh` (`scripts/gui_conventions.py`):

- No numeric literal for a size, gap, padding, radius or `f32` constant in screens and token-only components; use a token. The primitives directly under `ui/` and the `anim` and `dock` engines may name raw sizes. Test code is exempt.
- Clippy bans the raw iced widgets that have a shared replacement (button, pick list, checkbox, scrollable, tooltip, text input, text editor and numeric input). `clippy.toml` names the replacement in each case. Suppress such a lint only with a scoped `#[expect]` with a reason inside `ui/`.
- Custom widgets implement `ui::host::Custom`, never iced's `Widget`: the host owns tag, state, children and diffing, and hands each child out with its own state. Keyed lists use `ui::keyed_column`, because iced's skips the tag check. Clippy bans widget trees and the raw keyed column elsewhere.

### Adding a component

1. Create `ui/<name>/mod.rs` and re-export the type from `ui/mod.rs`.
2. Take colours and sizes from `Ctx` and the tokens. If the component is token-only, add its directory to `GUI_COMPONENT_DIRS` in `scripts/gui_conventions.py` so the literal lint covers it.
3. Add an example of every state to the page in `gallery/`, in the group that fits (`controls`, `agent`, `surfaces` or `flows`).
4. Run the render tests (below). Fix anything cut off, overlapping or unreadable at the narrow width and the larger text scale.

### Render tests

The tests draw with the software renderer, so they need no display:

```text
nix develop --command cargo nextest run -p hn-code-gui every_component_renders_in_both_themes
nix develop --command cargo nextest run -p hn-code-gui production_render_matrix
```

The first draws the gallery in both themes at a narrow and a wide width. The second draws every production screen and dialog (Setup, New session, defaults, masters, profiles, panes and more) at each window size in `SIZES` and each text scale in `SCALES`, in both themes, and checks that text fits, nothing overlaps and the expected layers are present. Set `HN_CODE_RENDER_PNG_DIR` to a directory to also write the images and look at them.

`every_screen_survives_replacing_every_other` diffs the screens of that matrix, the gallery and the session states over one another on one widget tree. A new layer does not compile until it is numbered there and fails until a screen opens it.
