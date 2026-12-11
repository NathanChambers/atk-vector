use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const TOOL: &str = "atk-vector";
const LIVE_SECONDS: u64 = 120;
static NEXT_WRITE: AtomicU64 = AtomicU64::new(0);

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Publish {
        id: String,
        context: Value,
    },
    Save {
        id: String,
        #[serde(default)]
        name: String,
        context: Value,
    },
    Delete {
        id: String,
    },
    Unpublish {
        id: String,
    },
}

#[derive(Deserialize, Serialize)]
struct Capture {
    id: String,
    updated_unix_seconds: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    context: Value,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn directory(project: &Path, saved: bool) -> Result<PathBuf, String> {
    let project =
        fs::canonicalize(project).map_err(|error| format!("Open snapshot project: {error}"))?;
    if saved {
        return Ok(project.join(".vector/viewer-snapshots"));
    }
    let mut hash = DefaultHasher::new();
    project.hash(&mut hash);
    Ok(std::env::temp_dir()
        .join(format!("{TOOL}-viewer"))
        .join(format!("{:016x}", hash.finish())))
}

fn file(directory: &Path, id: &str) -> Result<PathBuf, String> {
    if id.len() != 36
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
    {
        return Err("Expected a viewer capture UUID".into());
    }
    Ok(directory.join(format!("{id}.json")))
}

fn read(path: &Path) -> Result<Capture, String> {
    let metadata =
        fs::symlink_metadata(path).map_err(|error| format!("Read viewer capture: {error}"))?;
    if !metadata.is_file() || metadata.len() > 128 * 1024 {
        return Err("Invalid viewer capture file".into());
    }
    let bytes = fs::read(path).map_err(|error| format!("Read viewer capture: {error}"))?;
    serde_json::from_slice(&bytes).map_err(|error| format!("Invalid viewer capture: {error}"))
}

pub fn update(
    project: &Path,
    request: Request,
    revision: impl FnOnce(&str) -> Result<Value, String>,
) -> Result<Value, String> {
    let (id, name, mut context) = match request {
        Request::Publish { id, context } => (id, None, context),
        Request::Save { id, name, context } => {
            let name = name.trim();
            if name.chars().count() > 80 || name.chars().any(char::is_control) {
                return Err("Snapshot name must have at most 80 printable characters".into());
            }
            let name = if name.is_empty() {
                next_snapshot_name(project)?
            } else {
                name.to_owned()
            };
            (id, Some(name), context)
        }
        Request::Delete { id } => {
            let path = file(&directory(project, true)?, &id)?;
            match fs::remove_file(path) {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(format!("Delete viewer snapshot: {error}")),
            }
            return Ok(json!({"id":id}));
        }
        Request::Unpublish { id } => {
            let path = file(&directory(project, false)?, &id)?;
            match fs::remove_file(path) {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(format!("Remove live viewer capture: {error}")),
            }
            return Ok(json!({"id":id}));
        }
    };
    let session = context["session"]
        .as_str()
        .ok_or("Viewer context requires a model session")?;
    let current = revision(session)?;
    if context["revision"].is_null() {
        return Err("Viewer context requires a model revision".into());
    }
    if name.is_some() && context["revision"] != current {
        return Err("The model changed before capture. Refresh the viewer and try again.".into());
    }
    context["tool"] = json!(TOOL);
    context["schema_version"] = json!(1);

    let saved = name.is_some();
    let directory = directory(project, saved)?;
    let path = file(&directory, &id)?;
    fs::create_dir_all(&directory)
        .map_err(|error| format!("Create viewer context directory: {error}"))?;
    if !saved && !path.exists() {
        prune_abandoned(&directory);
    }
    let capture = Capture {
        id,
        updated_unix_seconds: now(),
        name,
        context,
    };
    let bytes = serde_json::to_vec_pretty(&capture).map_err(|error| error.to_string())?;
    if bytes.len() > 128 * 1024 {
        return Err("Viewer capture is too large".into());
    }
    let temporary = path.with_extension(format!(
        "{}-{}.tmp",
        std::process::id(),
        NEXT_WRITE.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| -> std::io::Result<()> {
        use std::io::Write;
        let mut staging = fs::File::options()
            .create_new(true)
            .write(true)
            .open(&temporary)?;
        staging.write_all(&bytes)?;
        staging.sync_all()?;
        drop(staging);
        fs::rename(&temporary, &path)
    })();
    if let Err(error) = result {
        let _ = fs::remove_file(&temporary);
        return Err(format!("Write viewer capture: {error}"));
    }
    Ok(json!({"id":capture.id,"name":capture.name}))
}

fn prune_abandoned(directory: &Path) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|value| value.to_str()) != Some("json") {
            continue;
        }
        let expired = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|time| time.elapsed().ok())
            .is_some_and(|age| age.as_secs() > 86_400);
        if expired {
            let _ = fs::remove_file(path);
        }
    }
}

fn next_snapshot_name(project: &Path) -> Result<String, String> {
    let saved = list(project, true)?;
    let next = saved
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            item["name"]
                .as_str()?
                .strip_prefix("Snapshot ")?
                .parse::<u32>()
                .ok()
        })
        .max()
        .unwrap_or_default()
        .saturating_add(1);
    Ok(format!("Snapshot {next}"))
}

pub fn list(project: &Path, saved: bool) -> Result<Value, String> {
    let directory = directory(project, saved)?;
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(json!([])),
        Err(error) => return Err(format!("List viewer captures: {error}")),
    };
    let mut captures = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|value| value.to_str()) != Some("json") {
            continue;
        }
        let Ok(capture) = read(&path) else { continue };
        if !saved && now().saturating_sub(capture.updated_unix_seconds) > LIVE_SECONDS {
            continue;
        }
        captures.push(capture);
    }
    captures.sort_by(|left, right| {
        right
            .updated_unix_seconds
            .cmp(&left.updated_unix_seconds)
            .then_with(|| left.id.cmp(&right.id))
    });
    Ok(json!(
        captures
            .iter()
            .map(|capture| json!({
                "id":capture.id,
                "name":capture.name,
                "session":capture.context["session"],
                "mode":capture.context["mode"],
                "last_interaction_unix_ms":capture.context["last_interaction_unix_ms"],
                "updated_unix_seconds":capture.updated_unix_seconds,
            }))
            .collect::<Vec<_>>()
    ))
}

pub fn get(
    project: &Path,
    id: Option<&str>,
    saved: bool,
    revision: impl FnOnce(&str) -> Result<Value, String>,
) -> Result<Value, String> {
    let captures;
    let id = if let Some(id) = id {
        id
    } else {
        captures = list(project, saved)?;
        match captures.as_array().map(Vec::as_slice) {
            Some([capture]) => capture["id"].as_str().ok_or("Capture has no ID")?,
            Some([]) => return Err("No viewer captures are available".into()),
            _ => {
                return Err(
                    "Multiple viewer captures are available. List them and specify an ID".into(),
                );
            }
        }
    };
    let capture = read(&file(&directory(project, saved)?, id)?)?;
    if !saved && now().saturating_sub(capture.updated_unix_seconds) > LIVE_SECONDS {
        return Err("Viewer context has expired".into());
    }
    let session = capture.context["session"]
        .as_str()
        .ok_or("Capture has no model session")?;
    let stale = revision(session).map_or(true, |current| current != capture.context["revision"]);
    let mut result = json!(capture);
    result["stale"] = json!(stale);
    Ok(result)
}

pub fn same_origin(peer: std::net::SocketAddr, port: u16, host: &str, origin: &str) -> bool {
    if !peer.ip().is_loopback() {
        return false;
    }
    [format!("127.0.0.1:{port}"), format!("localhost:{port}")]
        .iter()
        .any(|expected| {
            expected.eq_ignore_ascii_case(host)
                && format!("http://{expected}").eq_ignore_ascii_case(origin)
        })
}

pub fn model_revision(project: &Path, session: &str) -> Result<Value, String> {
    let directory = crate::session_dir(project, session).map_err(|error| error.to_string())?;
    let document = crate::Document::load(&directory).map_err(|error| error.to_string())?;
    Ok(json!(document.revision))
}
