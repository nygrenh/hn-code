//! A project and a scratch folder in memory, behind the file port.
use std::{collections::BTreeMap, sync::Mutex, time::Duration};

use agent::{
    FileAccess, FileCounts, FileData, FileError, FileErrorKind, FileForm, FileKind, FilePlace,
    FileReply, FileRequest, FileStat, FileTree, ScratchChange, ScriptFiles, ScriptFolders,
    TreeEntry, TreeFolder,
    re_exports::{BoxFuture, CancellationToken, Links, ScratchPath, WorkspacePath},
};

pub const PROJECT: &str = "/work/app";
pub const SCRATCH: &str = "/data/scratch";

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Node {
    File(Vec<u8>),
    Folder,
    /// A link to this absolute path.
    Link(String),
}

pub struct World {
    folders: ScriptFolders,
    /// By absolute path.
    pub nodes: Mutex<BTreeMap<String, Node>>,
    /// The requests that reached the port, as their debug text.
    pub asked: Mutex<Vec<String>>,
    /// Answers every listing instead of the nodes.
    pub tree: Option<FileTree>,
    /// Fails every request with this.
    pub failure: Option<(FileErrorKind, &'static str)>,
    /// How long each request takes.
    pub delay: Duration,
}

pub fn text(text: &str) -> Node {
    Node::File(text.as_bytes().to_vec())
}

impl World {
    pub fn new(nodes: &[(&str, Node)]) -> Self {
        let mut all = BTreeMap::from([
            (PROJECT.to_owned(), Node::Folder),
            (SCRATCH.to_owned(), Node::Folder),
        ]);
        for (path, node) in nodes {
            let path = if path.starts_with('/') {
                (*path).to_owned()
            } else {
                format!("{PROJECT}/{path}")
            };
            for (at, _) in path.match_indices('/').skip(1) {
                all.entry(path[..at].to_owned()).or_insert(Node::Folder);
            }
            all.insert(path, node.clone());
        }
        Self {
            folders: ScriptFolders {
                project: PROJECT.to_owned(),
                scratch: SCRATCH.to_owned(),
                access: FileAccess::ReadWrite,
            },
            nodes: Mutex::new(all),
            asked: Mutex::default(),
            tree: None,
            failure: None,
            delay: Duration::ZERO,
        }
    }

    pub fn read_only(mut self) -> Self {
        self.folders.access = FileAccess::ReadOnly;
        self
    }

    pub fn scratch_only(mut self) -> Self {
        self.folders.access = FileAccess::ScratchOnly;
        self
    }

    pub fn node(&self, path: &str) -> Option<Node> {
        self.nodes.lock().unwrap().get(path).cloned()
    }

    fn perform(&self, request: FileRequest) -> Result<FileReply, FileError> {
        if let Some((kind, text)) = self.failure {
            return Err(FileError::new(kind, text));
        }
        let mut nodes = self.nodes.lock().unwrap();
        match request {
            FileRequest::Read { place, form } => {
                let path = absolute(&place);
                match (follow(&nodes, &path), form) {
                    (Some((_, Node::File(bytes))), FileForm::Bytes) => Ok(FileReply::Bytes(bytes)),
                    (Some((_, Node::File(bytes))), FileForm::Text) => String::from_utf8(bytes)
                        .map(FileReply::Text)
                        .map_err(|_invalid| {
                            error(FileErrorKind::NotUtf8, &path, "is not UTF-8 text.")
                        }),
                    (Some(_), _) => Err(error(FileErrorKind::IsDirectory, &path, "is a folder.")),
                    (None, _) => Err(missing(&path)),
                }
            }
            FileRequest::Stat { place, links } => {
                let path = absolute(&place);
                let node = match links {
                    Links::Follow => follow(&nodes, &path).map(|(_, node)| node),
                    Links::Keep => nodes.get(&path).cloned(),
                };
                let node = node.ok_or_else(|| missing(&path))?;
                Ok(FileReply::Stat(FileStat {
                    kind: kind(&node),
                    permissions: 0o4644,
                    size: if let Node::File(bytes) = &node {
                        bytes.len() as u64
                    } else {
                        0
                    },
                    modified_ns: 1_500_000_000,
                }))
            }
            FileRequest::List { place } => {
                let tree = self.listed(&nodes, &absolute(&place), Some(1), Links::Keep)?;
                let entries = tree.folders.into_iter().flat_map(|folder| folder.entries);
                Ok(FileReply::Names(entries.map(|entry| entry.name).collect()))
            }
            FileRequest::Scan(scan) => self
                .listed(&nodes, &absolute(&scan.place), scan.max_depth, scan.links)
                .map(FileReply::Tree),
            FileRequest::Resolve { place } => {
                let path = absolute(&place);
                Ok(FileReply::Path(
                    follow(&nodes, &path).map_or(path, |(real, _)| real),
                ))
            }
            FileRequest::Change(change) => apply(&mut nodes, change),
        }
    }

    fn listed(
        &self,
        nodes: &BTreeMap<String, Node>,
        root: &str,
        depth: Option<u32>,
        links: Links,
    ) -> Result<FileTree, FileError> {
        if let Some(tree) = &self.tree {
            return Ok(tree.clone());
        }
        match follow(nodes, root) {
            None => return Err(missing(root)),
            Some((_, Node::Folder)) => {}
            Some(_) => return Err(error(FileErrorKind::NotDirectory, root, "is not a folder.")),
        }
        let mut tree = FileTree::default();
        let mut open = vec![(String::new(), 0)];
        while let Some((below, level)) = open.pop() {
            if depth.is_some_and(|depth| level >= depth) {
                continue;
            }
            let (folder, _) = follow(nodes, &format!("{root}/{below}")).unwrap();
            let mut entries = Vec::new();
            for (path, node) in nodes {
                let Some(name) = path.strip_prefix(&format!("{folder}/")) else {
                    continue;
                };
                if name.contains('/') {
                    continue;
                }
                let is_link = matches!(node, Node::Link(_));
                let seen = follow(nodes, path).map_or(FileKind::Symlink, |(_, node)| kind(&node));
                if seen == FileKind::Folder && (!is_link || links == Links::Follow) {
                    let below = format!("{below}/{name}");
                    open.push((below.trim_start_matches('/').to_owned(), level + 1));
                }
                entries.push(TreeEntry {
                    name: name.to_owned(),
                    kind: seen,
                    is_link,
                });
            }
            tree.folders.push(TreeFolder {
                path: below,
                entries,
            });
        }
        Ok(tree)
    }
}

fn apply(
    nodes: &mut BTreeMap<String, Node>,
    change: ScratchChange,
) -> Result<FileReply, FileError> {
    let at = |path: &ScratchPath| absolute(&FilePlace::Scratch(path.clone()));
    let store = |nodes: &mut BTreeMap<_, _>, path, data: &FileData, start: Option<usize>| {
        let path = at(path);
        let mut bytes = match nodes.get(&path) {
            Some(Node::File(bytes)) => bytes.clone(),
            _ => Vec::new(),
        };
        let start = start.unwrap_or(bytes.len());
        let end = start + data.as_bytes().len();
        if start == 0 && end >= bytes.len() {
            bytes.clear();
        }
        let after = bytes.get(end..).unwrap_or_default().to_vec();
        bytes.truncate(start);
        bytes.extend_from_slice(data.as_bytes());
        bytes.extend(after);
        nodes.insert(path, Node::File(bytes));
        Ok(FileReply::Written(data.written()))
    };
    match &change {
        ScratchChange::Write { path, data } => {
            nodes.remove(&at(path));
            store(nodes, path, data, Some(0))
        }
        ScratchChange::Append { path, data } => store(nodes, path, data, None),
        ScratchChange::WriteAt { path, offset, data } => {
            store(nodes, path, data, Some(usize::try_from(*offset).unwrap()))
        }
        ScratchChange::MakeFolder { path, exist_ok, .. } => {
            let path = at(path);
            if nodes.contains_key(&path) && !exist_ok {
                return Err(error(FileErrorKind::Exists, &path, "already exists."));
            }
            nodes.insert(path, Node::Folder);
            Ok(FileReply::Done)
        }
        ScratchChange::RemoveFile { path } | ScratchChange::RemoveFolder { path } => {
            let path = at(path);
            nodes.remove(&path).ok_or_else(|| missing(&path))?;
            Ok(FileReply::Done)
        }
        ScratchChange::Rename { from, to } => {
            let node = nodes.remove(&at(from)).ok_or_else(|| missing(&at(from)))?;
            nodes.insert(at(to), node);
            Ok(FileReply::Done)
        }
    }
}

fn absolute(place: &FilePlace) -> String {
    let (root, path) = match place {
        FilePlace::Project(path) => (PROJECT, path.as_path()),
        FilePlace::Scratch(path) => (SCRATCH, path.as_path()),
    };
    format!("{root}/{}", path.to_str().unwrap())
        .trim_end_matches('/')
        .to_owned()
}

/// The node behind the links of `path`, with its real path.
fn follow(nodes: &BTreeMap<String, Node>, path: &str) -> Option<(String, Node)> {
    let path = path.trim_end_matches('/');
    match nodes.get(path) {
        Some(Node::Link(target)) => follow(nodes, target),
        Some(node) => Some((path.to_owned(), node.clone())),
        None => {
            let (folder, name) = path.rsplit_once('/')?;
            let (real, _) = follow(nodes, folder).filter(|(real, _)| real != folder)?;
            follow(nodes, &format!("{real}/{name}"))
        }
    }
}

const fn kind(node: &Node) -> FileKind {
    match node {
        Node::File(_) => FileKind::File,
        Node::Folder => FileKind::Folder,
        Node::Link(_) => FileKind::Symlink,
    }
}

fn error(kind: FileErrorKind, path: &str, text: &str) -> FileError {
    FileError::new(kind, format!("'{path}' {text}"))
}

fn missing(path: &str) -> FileError {
    error(FileErrorKind::NotFound, path, "does not exist.")
}

impl ScriptFiles for World {
    fn folders(&self) -> &ScriptFolders {
        &self.folders
    }

    fn locate(&self, path: &str) -> Result<FilePlace, FileError> {
        let absolute = if path.starts_with('/') {
            path.to_owned()
        } else {
            format!("{PROJECT}/{path}")
        };
        let mut parts = Vec::new();
        for part in absolute.split('/') {
            match part {
                "" | "." => {}
                ".." => drop(parts.pop()),
                part => parts.push(part),
            }
        }
        let real = format!("/{}", parts.join("/"));
        let within = |root: &str| {
            let rest = real.strip_prefix(root)?;
            (rest.is_empty() || rest.starts_with('/')).then(|| rest.trim_start_matches('/'))
        };
        if let Some(rest) = within(SCRATCH) {
            Ok(FilePlace::Scratch(ScratchPath::new(rest).unwrap()))
        } else if let Some(rest) = within(PROJECT) {
            Ok(FilePlace::Project(WorkspacePath::new(rest).unwrap()))
        } else {
            let text = "is outside the project and SCRATCH.";
            Err(error(FileErrorKind::Permission, path, text))
        }
    }

    fn call<'a>(
        &'a self,
        request: FileRequest,
        _cancellation: CancellationToken,
    ) -> BoxFuture<'a, Result<FileReply, FileError>> {
        Box::pin(async move {
            self.asked.lock().unwrap().push(format!("{request:?}"));
            tokio::time::sleep(self.delay).await;
            self.perform(request)
        })
    }

    fn counts(&self) -> FileCounts {
        FileCounts::default()
    }
}
