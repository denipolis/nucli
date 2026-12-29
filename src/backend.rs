use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use gpui::{App, Task};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::uplink::protocol::{Action, Request, Response};
use crate::uplink::wire::Key;

const QUERY_PROTOCOL: u32 = 2;
pub const WRITE_PROTOCOL: u32 = 3;
const REPLACE_PROTOCOL: u32 = 4;
const COLORED_LINES: usize = 10000;

#[derive(Clone, Debug, PartialEq)]
pub enum Backend {
    Local(PathBuf),
    Remote { key: Key, root: PathBuf },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "query", rename_all = "snake_case")]
pub enum Query {
    List {
        expanded: Vec<String>,
        #[serde(default)]
        files: crate::settings::FileSettings,
    },
    Decorations,
    Status,
    Log {
        limit: usize,
    },
    CommitChanges {
        hash: String,
    },
    CommitDetails {
        hash: String,
    },
    Files,
    Branches {
        limit: usize,
    },
    Search {
        request: crate::search::Request,
    },
    Load {
        path: String,
        commit: Option<String>,
    },
    Colors {
        path: String,
        commit: Option<String>,
        diff: bool,
    },
    Resolve {
        path: String,
        text: String,
        offset: usize,
        language: Option<String>,
    },
    Paths {
        texts: Vec<String>,
        cwd: String,
    },
}

fn hash(text: &str) -> Result<&str, String> {
    let valid = !text.is_empty() && text.len() <= 64 && text.chars().all(|char| char.is_ascii_hexdigit());
    valid.then_some(text).ok_or_else(|| "Not a commit hash.".to_string())
}

fn json(value: impl Serialize) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|error| error.to_string())
}

pub fn compute(root: &Path, query: Query) -> Result<Value, String> {
    match query {
        Query::List { expanded, files } => {
            let inside: BTreeSet<String> =
                expanded.into_iter().filter(|folder| crate::uplink::host::inside(root, folder).is_some()).collect();
            json(crate::files::list(root, &inside, &files))
        }
        Query::Decorations => json(crate::files::decorations(root)),
        Query::Status => json(crate::git::status(root)),
        Query::Log { limit } => {
            let commits = crate::git::log(root, limit.min(2000));
            let graph = commits.as_ref().map(|commits| crate::git::graph(commits)).unwrap_or_default();
            json((commits, graph))
        }
        Query::CommitChanges { hash: text } => json(crate::git::commit_changes(root, hash(&text)?)),
        Query::CommitDetails { hash: text } => json(crate::git::commit_details(root, hash(&text)?)),
        Query::Files => json(crate::palettes::list_files(root)),
        Query::Branches { limit } => {
            json((crate::git::current_branch(root), crate::git::branches(root, limit.min(500))))
        }
        Query::Search { request } => json(crate::search::search(root, &request, &|| false)),
        Query::Load { path, commit } => {
            if Path::new(&path).is_absolute() || crate::uplink::host::inside(root, &path).is_none() {
                return Err("This file was not found in the project.".into());
            }
            let commit = commit.map(|text| hash(&text).map(String::from)).transpose()?;
            json(crate::editor::load(root, &path, commit.as_deref()))
        }
        Query::Colors { path, commit, diff } => {
            if Path::new(&path).is_absolute() || crate::uplink::host::inside(root, &path).is_none() {
                return Err("This file was not found in the project.".into());
            }
            let commit = commit.map(|text| hash(&text).map(String::from)).transpose()?;
            json(colors(root, &path, commit.as_deref(), diff))
        }
        Query::Resolve { path, text, offset, language } => {
            if Path::new(&path).is_absolute() || crate::uplink::host::inside(root, &path).is_none() {
                return Err("This file is outside the project.".into());
            }
            let file = root.join(&path);
            let request = crate::navigate::Request {
                project: root,
                file: &file,
                language: language.as_deref(),
                text: &text,
                offset,
                cancelled: &|| false,
            };
            let outcome = crate::navigate::resolve(&request, &|| crate::navigate::project_files(root));
            json(confined(root, outcome))
        }
        Query::Paths { texts, cwd } => json(crate::path_links::answer(texts, &cwd, root)),
    }
}

fn colors(root: &Path, path: &str, commit: Option<&str>, diff: bool) -> Vec<Vec<(usize, usize, u8)>> {
    let full = root.join(path);
    let lines = match diff {
        true => crate::git::file_diff(root, path, commit),
        false => std::fs::read_to_string(&full).ok().map(|text| crate::git::text_lines(&text)),
    };
    let lines = lines.filter(|lines| lines.len() <= COLORED_LINES).unwrap_or_default();
    let rows: Vec<_> = lines
        .into_iter()
        .map(|line| crate::editor::Row { kind: line.kind, text: line.text, old: line.old, new: line.new })
        .collect();
    let tokens = crate::editor::highlights(crate::highlight::language_name(&full), &rows);
    let short =
        |(range, token): (std::ops::Range<usize>, nucli_core::theme::Token)| (range.start, range.end, token as u8);
    tokens.into_iter().map(|line| line.into_iter().map(short).collect()).collect()
}

fn confined(root: &Path, outcome: crate::navigate::Outcome) -> crate::navigate::Outcome {
    let crate::navigate::Outcome::Locations(mut found) = outcome else { return outcome };
    found.retain(|location| {
        let relative = location.path.strip_prefix(root).ok().and_then(Path::to_str);
        relative.is_some_and(|relative| crate::uplink::host::inside(root, relative).is_some())
    });
    crate::navigate::Outcome::Locations(found)
}

pub fn answer(root: &Path, query: Value) -> Result<Value, String> {
    let query: Query =
        serde_json::from_value(query).map_err(|_| "This computer does not know that query.".to_string())?;
    compute(root, query)
}

impl Backend {
    pub fn of(workspace: &str, root: &Path, cx: &App) -> Backend {
        Backend::within(crate::store::store(cx).read(cx), workspace, root)
    }

    pub fn within(store: &crate::store::Store, workspace: &str, root: &Path) -> Backend {
        if let Some((key, raw)) = crate::uplink::place::split(root) {
            return Backend::Remote { key, root: PathBuf::from(raw) };
        }
        match crate::uplink::remote_actions::host_in(store, workspace) {
            Some(key) => Backend::Remote { key, root: root.to_path_buf() },
            None => Backend::Local(root.to_path_buf()),
        }
    }

    pub fn is_remote(&self) -> bool {
        matches!(self, Backend::Remote { .. })
    }

    pub fn controls(&self, cx: &App) -> bool {
        match self {
            Backend::Local(_) => true,
            Backend::Remote { key, .. } => {
                crate::uplink::remote_actions::catalog(key, cx).is_some_and(|catalog| catalog.control)
            }
        }
    }

    pub fn writable(&self, cx: &App) -> bool {
        match self {
            Backend::Local(_) => true,
            Backend::Remote { key, .. } => {
                crate::uplink::uplink(cx).is_some_and(|uplink| uplink.read(cx).protocol(key) >= WRITE_PROTOCOL)
                    && self.controls(cx)
            }
        }
    }

    pub fn replaceable(&self, cx: &App) -> bool {
        match self {
            Backend::Local(_) => true,
            Backend::Remote { key, .. } => {
                self.writable(cx)
                    && crate::uplink::uplink(cx).is_some_and(|uplink| uplink.read(cx).protocol(key) >= REPLACE_PROTOCOL)
            }
        }
    }

    pub fn replace(
        &self,
        path: &str,
        request: &crate::search::Request,
        hits: Vec<crate::find::Hit>,
        cx: &mut App,
    ) -> Task<Result<usize, String>> {
        let Backend::Remote { .. } = self else {
            let (full, request) = (self.root().join(path), request.clone());
            return cx.background_executor().spawn(async move { crate::search::replace(&full, &request, &hits) });
        };
        let count = hits.len();
        let (Ok(request), Ok(hits)) = (serde_json::to_value(request), serde_json::to_value(hits)) else {
            return Task::ready(Err("The replacement could not be sent.".into()));
        };
        let done = self.act(Action::Replace { path: path.to_string(), request, hits }, cx);
        cx.background_executor().spawn(async move { done.await.map(|_| count) })
    }

    fn root(&self) -> &Path {
        match self {
            Backend::Local(root) | Backend::Remote { root, .. } => root,
        }
    }

    pub fn no_repository(&self, cx: &mut App) -> Task<&'static str> {
        let Backend::Remote { key, root } = self else {
            return cx
                .background_executor()
                .spawn(async { if crate::git::installed() { crate::git::NO_REPOSITORY } else { crate::git::ABSENT } });
        };
        let Some(uplink) = crate::uplink::uplink(cx) else { return Task::ready(crate::git::NO_REPOSITORY) };
        let project = root.to_string_lossy().into_owned();
        let answered = uplink.update(cx, |uplink, _| uplink.ask(*key, Request::Changes { project }));
        cx.background_executor().spawn(async move {
            match answered.await {
                Ok(Response::Failed { reason }) if reason == crate::git::ABSENT_THERE => crate::git::ABSENT_THERE,
                _ => crate::git::NO_REPOSITORY,
            }
        })
    }

    pub fn act(&self, action: Action, cx: &mut App) -> Task<Result<(), String>> {
        let Backend::Remote { key, root } = self else { return Task::ready(Err("Not a remote project.".into())) };
        let Some(uplink) = crate::uplink::uplink(cx) else { return Task::ready(Err("Uplink is off.".into())) };
        let project = root.to_string_lossy().into_owned();
        let answered = uplink.update(cx, |uplink, _| uplink.ask(*key, Request::Act { project, action }));
        cx.background_executor().spawn(async move {
            match answered.await {
                Ok(Response::Failed { reason }) => Err(reason),
                Ok(_) => Ok(()),
                Err(_) => Err("The other computer did not answer.".into()),
            }
        })
    }

    pub fn ask<T: DeserializeOwned + Send + 'static>(&self, query: Query, cx: &mut App) -> Task<Option<T>> {
        let answered = self.answered(query, cx);
        cx.background_executor().spawn(async move { answered.await.ok() })
    }

    pub fn answered<T: DeserializeOwned + Send + 'static>(
        &self,
        query: Query,
        cx: &mut App,
    ) -> Task<Result<T, String>> {
        match self {
            Backend::Local(root) => {
                let root = root.clone();
                cx.background_executor().spawn(async move {
                    serde_json::from_value(compute(&root, query)?).map_err(|error| error.to_string())
                })
            }
            Backend::Remote { key, root } => {
                let Some(uplink) = crate::uplink::uplink(cx) else {
                    return Task::ready(Err("Uplink is off.".into()));
                };
                if !uplink.read(cx).links.contains_key(key) {
                    return Task::ready(Err("The computer is offline.".into()));
                }
                if uplink.read(cx).protocol(key) < QUERY_PROTOCOL {
                    return Task::ready(Err("Update Nucli on the other computer.".into()));
                }
                let query = match serde_json::to_value(&query) {
                    Ok(query) => query,
                    Err(error) => return Task::ready(Err(error.to_string())),
                };
                let project = root.to_string_lossy().into_owned();
                let answered = uplink.update(cx, |uplink, _| uplink.ask(*key, Request::Query { project, query }));
                cx.background_executor().spawn(async move {
                    match answered.await {
                        Ok(Response::Answer { value }) => {
                            serde_json::from_value(value).map_err(|error| error.to_string())
                        }
                        Ok(Response::Failed { reason }) => Err(reason),
                        _ => Err("The other computer did not answer.".into()),
                    }
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::navigate::{Location, Outcome};

    fn location(path: PathBuf) -> Location {
        Location { path, line: 0, cols: 0..0, name: "run".into(), kind: "", container: None, preview: String::new() }
    }

    #[test]
    fn colors_the_lines_of_a_file() {
        let root = std::env::temp_dir().join(format!("nucli-colors-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("lib.rs"), "\nfn run() {}\n").unwrap();
        let ask = |path: &str| {
            answer(&root, serde_json::json!({ "query": "colors", "path": path, "commit": null, "diff": false }))
        };
        let lines: Vec<Vec<(usize, usize, usize)>> = serde_json::from_value(ask("lib.rs").unwrap()).unwrap();
        assert_eq!((lines.len(), lines[0].len()), (2, 0));
        assert_eq!((lines[1][0].0, lines[1][0].1), (0, 2));
        assert_eq!(nucli_core::theme::Token::ALL[lines[1][0].2], nucli_core::theme::Token::Keyword);
        assert!(nucli_core::theme::Token::ALL.iter().enumerate().all(|(index, token)| *token as usize == index));
        assert!(ask("../lib.rs").is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn resolved_locations_stay_inside_the_project() {
        let base = std::env::temp_dir().join(format!("nucli-confined-{}", uuid::Uuid::new_v4()));
        let root = base.join("project");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/lib.rs"), "fn run() {}").unwrap();
        std::fs::write(base.join("secret.rs"), "fn run() {}").unwrap();
        let found = vec![location(root.join("src/lib.rs")), location(base.join("secret.rs"))];
        let Outcome::Locations(kept) = confined(&root, Outcome::Locations(found)) else { panic!() };
        assert_eq!(
            kept.iter().map(|location| location.path.clone()).collect::<Vec<_>>(),
            vec![root.join("src/lib.rs")]
        );
        let query = serde_json::json!({ "query": "resolve", "path": "../secret.rs", "text": "", "offset": 0, "language": null });
        assert!(answer(&root, query).is_err());
        std::fs::remove_dir_all(&base).unwrap();
    }
}
