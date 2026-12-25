//! A paired master, a scripted model and a git project.
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use serde_json::Value;

use super::provider::Provider;
use crate::{
    common::{Dirs, MASTER_EXE, MasterProcess, Run, helper_exe},
    e2e::pair,
    tools::{git_repo, text},
};

/// Bound of each poll.
const POLL: Duration = Duration::from_secs(60);

/// Whether a new session asks before edits and commands.
#[derive(Clone, Copy)]
pub(crate) enum Defaults {
    Allow,
    Ask,
}

pub(crate) struct World {
    pub(crate) dirs: Dirs,
    pub(crate) model: Provider,
    pub(crate) repo: PathBuf,
    exe: PathBuf,
    listen: String,
    master: Option<MasterProcess>,
    pub(crate) project: String,
    profile: String,
}

impl World {
    pub(crate) async fn new(defaults: Defaults) -> Self {
        Self::with_master(Path::new(MASTER_EXE), defaults).await
    }

    /// Runs the master executable `exe` instead of the built one.
    pub(crate) async fn with_master(exe: &Path, defaults: Defaults) -> Self {
        Self::in_dirs(Dirs::new(), exe, defaults).await
    }

    /// [`Self::with_master`] in directories a test prepared.
    pub(crate) async fn in_dirs(dirs: Dirs, exe: &Path, defaults: Defaults) -> Self {
        helper_exe();
        let model = Provider::start().await;
        // Kept for `restart`, so the paired endpoint stays valid.
        let listen = loopback_base::free_address().unwrap().to_string();
        let master = dirs.start_exe_on(exe, "master", &listen).await;
        let paired = pair(&dirs).await;
        assert_eq!(paired.code, 0, "{paired:?}");
        let repo = git_repo(&dirs);
        let path = repo.to_str().unwrap();
        let add = ["--json", "projects", "add", "repo", path];
        let project = text(&dirs.cli(&add, "").await.json(), &["project", "id"]);
        let base = model.base_url();
        let profile = [
            "--json",
            "profiles",
            "add",
            "mock",
            "--provider",
            "openai",
            "--model",
            "mock-model",
            "--base-url",
            &base,
        ];
        let profile = text(
            &dirs.cli(&profile, "sk-script\n").await.json(),
            &["profile", "id"],
        );
        let wanted = match defaults {
            Defaults::Allow => "allow",
            Defaults::Ask => "ask",
        };
        let set = ["defaults", "set", "--edit", wanted, "--commands", wanted];
        let set = dirs.cli(&set, "").await;
        assert_eq!(set.code, 0, "{set:?}");
        Self {
            dirs,
            model,
            repo,
            exe: exe.to_owned(),
            listen,
            master: Some(master),
            project,
            profile,
        }
    }

    /// Creates a titled session, so no title request reaches the model.
    pub(crate) async fn session(&self, mode: &str) -> String {
        let new = [
            "--json",
            "sessions",
            "new",
            "--title",
            "scripts",
            "--project",
            &self.project,
            "--mode",
            mode,
            "--profile",
            &self.profile,
        ];
        text(&self.dirs.cli(&new, "").await.json(), &["session", "id"])
    }

    /// Runs one turn to its end and returns its records.
    pub(crate) async fn turn(&self, session: &str) -> Turn {
        self.turn_with(session, &[]).await
    }

    /// [`Self::turn`] with more flags of `send`.
    pub(crate) async fn turn_with(&self, session: &str, flags: &[&str]) -> Turn {
        let before = self.history(session).await.of("turn_started").len();
        let mut send = vec!["send", "--session", session, "--wait"];
        send.extend(flags);
        send.push("go");
        let sent = self.dirs.cli(&send, "").await;
        let mut history = self.history(session).await.0;
        let last = history
            .iter()
            .rposition(|row| row["type"] == "turn_started");
        history.drain(..last.unwrap_or_default());
        let turn = Turn(history);
        let after = self.history(session).await.of("turn_started").len();
        assert_eq!(after, before + 1, "{sent:?} left {turn:?}");
        turn
    }

    /// Runs a turn whose model runs `code`; returns what the model was told.
    pub(crate) async fn script(&self, session: &str, code: &str) -> String {
        self.model.script(code);
        let turn = self.turn(session).await;
        assert_eq!(
            turn.finished()["outcome"],
            "completed",
            "{turn:?}\n{}",
            self.dirs.logs()
        );
        self.model.last_result()
    }

    /// Queues a turn whose model runs `code`.
    pub(crate) async fn start(&self, session: &str, code: &str) {
        self.model.script(code);
        let sent = self
            .dirs
            .cli(&["send", "--session", session, "go"], "")
            .await;
        assert_eq!(sent.code, 0, "{sent:?}");
    }

    /// The records of every turn so far.
    pub(crate) async fn history(&self, session: &str) -> Turn {
        let follow = ["--json", "follow", "--session", session, "--replay-only"];
        Turn(records(&self.dirs.cli(&follow, "").await))
    }

    /// Waits until `count` turns have finished; returns all records.
    pub(crate) async fn finished(&self, session: &str, count: usize) -> Turn {
        self.poll("the turn to finish", async || {
            let turn = self.history(session).await;
            (turn.of("turn_finished").len() >= count).then_some(turn)
        })
        .await
    }

    /// How many approvals the session ever asked for.
    pub(crate) async fn asked(&self, session: &str) -> usize {
        let list = ["--json", "approvals", "--session", session, "--recent"];
        let listed = self.dirs.cli(&list, "").await.json();
        listed["approvals"].as_array().unwrap().len()
    }

    /// Waits for a pending approval and returns its row.
    pub(crate) async fn approval(&self, session: &str) -> Value {
        self.poll("a pending approval", async || {
            let list = ["--json", "approvals", "--session", session];
            let listed = self.dirs.cli(&list, "").await.json();
            listed["approvals"].as_array().unwrap().first().cloned()
        })
        .await
    }

    pub(crate) async fn poll<T>(&self, what: &str, mut probe: impl AsyncFnMut() -> Option<T>) -> T {
        let deadline = Instant::now() + POLL;
        loop {
            if let Some(value) = probe().await {
                return value;
            }
            assert!(Instant::now() < deadline, "no {what}: {}", self.dirs.logs());
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    pub(crate) async fn poll_file(&self, name: &str) {
        self.poll(name, async || self.exists(name).then_some(()))
            .await;
    }

    pub(crate) fn exists(&self, name: &str) -> bool {
        self.repo.join(name).exists()
    }

    pub(crate) fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.repo.join(name)).unwrap()
    }

    /// How many script helpers of this master are alive.
    pub(crate) fn helpers(&self) -> usize {
        let directory = self.dirs.data().join("script-host");
        std::fs::read_dir("/proc")
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                std::fs::read_link(entry.path().join("cwd")).is_ok_and(|cwd| cwd == directory)
            })
            .count()
    }

    pub(crate) async fn crash(&mut self) {
        self.master.take().unwrap().crash().await;
        // Its socket would pass for that of the next master.
        std::fs::remove_file(self.dirs.data().join("admin.sock")).unwrap();
    }

    /// Moves the data directory away under the running master and waits for its exit.
    pub(crate) async fn lose_directory(&mut self) -> std::process::ExitStatus {
        let moved = self.dirs.path().join("moved");
        std::fs::rename(self.dirs.data(), moved).unwrap();
        self.master.take().unwrap().exited().await
    }

    /// Stops the master cleanly.
    pub(crate) async fn stop(&mut self) {
        self.dirs.known_entries();
        let status = self.master.take().unwrap().terminate().await;
        assert!(status.success(), "{status}: {}", self.dirs.logs());
        assert_eq!(self.helpers(), 0, "no helper outlives the master");
    }

    pub(crate) async fn restart(&mut self) {
        let master = self.dirs.start_exe_on(&self.exe, "again", &self.listen);
        self.master = Some(master.await);
    }
}

/// The records of one or more turns.
#[derive(Debug)]
pub(crate) struct Turn(Vec<Value>);

impl Turn {
    pub(crate) fn of(&self, kind: &str) -> Vec<&Value> {
        self.0.iter().filter(|row| row["type"] == kind).collect()
    }

    /// The end of the newest turn.
    pub(crate) fn finished(&self) -> &Value {
        let finished = self.of("turn_finished");
        finished
            .last()
            .unwrap_or_else(|| panic!("no end in {self:?}"))
    }

    /// How the calls inside each script ended, by status.
    pub(crate) fn children(&self) -> Vec<&Value> {
        let calls = self.of("tool_call").into_iter();
        calls.map(|row| &row["children"]["statuses"]).collect()
    }
}

fn records(run: &Run) -> Vec<Value> {
    let lines = run.stdout.lines();
    assert_eq!(run.code, 0, "{run:?}");
    lines
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}
