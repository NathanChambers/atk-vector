#[path = "../web/explorer.rs"]
mod explorer;
mod build_identity;
use serde_json::json;
use std::{
    collections::BTreeMap,
    env,
    io::{BufRead, BufReader, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    thread,
    time::{Duration, Instant},
};
use atk_vector::{Document, Result, session_dir, viewer_context};

fn main() -> Result<()> {
    let mut explicit_session = false;
    let mut project = PathBuf::from(".");
    let mut session = String::from("default");
    let mut port = 0;
    let mut lan = false;
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        if matches!(arg.as_str(), "--version" | "-V") {
            build_identity::print_version()?;
            return Ok(());
        }

        if arg == "--help" || arg == "-h" {
            println!("atk-vector [--project DIR] [--session ID] [--port PORT] [--headless] [--lan]\nUse --lan to allow IPv4 access from other devices on your local network.\nThe viewer prints its URL on startup. --headless is accepted for compatibility.\nOmit --port or pass 0 for an available port. Use --version or -V for build identity.");
            return Ok(());
        }
        if arg == "--headless" {
            continue;
        }
        if arg == "--lan" {
            lan = true;
            continue;
        }
        let value = args.next().ok_or("Missing option value")?;
        match arg.as_str() {
            "--project" => project = value.into(),
            "--session" => {
                session = value;
                explicit_session = true;
            }
            "--port" => port = value.parse()?,
            _ => return Err(format!("Unknown option {arg}").into()),
        }
    }
    session_dir(&project, &session)?;
    let host = if lan {
        Ipv4Addr::UNSPECIFIED
    } else {
        Ipv4Addr::LOCALHOST
    };
    let listener = TcpListener::bind((host, port))?;
    let port = listener.local_addr()?.port();
    println!("Vector viewer for {session} at http://127.0.0.1:{port}");
    if lan {
        eprintln!("LAN access: open http://<host-LAN-IP>:{port} from another device.");
    }
    let (events, subscribers) = mpsc::sync_channel(32);
    let watched_project = project.clone();
    thread::spawn(move || stream_changes(watched_project, subscribers));
    for stream in listener.incoming() {
        if let Err(error) = serve(stream?, &project, &session, explicit_session, &events) {
            eprintln!("{error}");
        }
    }
    Ok(())
}

const CHANGE_EVENT: &[u8] = b"event: change\ndata: {}\n\n";

fn stream_changes(project: PathBuf, incoming: Receiver<(String, TcpStream)>) {
    let mut subscribers = Vec::<(String, TcpStream)>::new();
    let mut previous = BTreeMap::new();
    let mut last_heartbeat = Instant::now();

    loop {
        let next = if subscribers.is_empty() {
            incoming.recv().map_err(|_| RecvTimeoutError::Disconnected)
        } else {
            incoming.recv_timeout(Duration::from_millis(250))
        };
        match next {
            Ok((session, mut stream)) => {
                if subscribers.len() < 32 && start_event_stream(&mut stream).is_ok() {
                    subscribers.push((session, stream));
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if subscribers.is_empty() {
            previous.clear();
            continue;
        }

        let current: BTreeMap<_, _> = saved_sessions(&project)
            .map(|(id, metadata)| {
                (
                    id,
                    (
                        metadata.modified().ok(),
                        metadata.created().ok(),
                        metadata.len(),
                    ),
                )
            })
            .collect();
        let catalog_changed = previous.keys().ne(current.keys());
        let heartbeat = last_heartbeat.elapsed() >= Duration::from_secs(10);
        subscribers.retain_mut(|(session, stream)| {
            if catalog_changed || previous.get(session) != current.get(session) {
                return stream.write_all(CHANGE_EVENT).is_ok();
            }
            heartbeat == false || stream.write_all(b": heartbeat\n\n").is_ok()
        });
        if heartbeat {
            last_heartbeat = Instant::now();
        }
        previous = current;
    }
}

fn start_event_stream(stream: &mut TcpStream) -> std::io::Result<()> {
    stream.set_write_timeout(Some(Duration::from_millis(250)))?;
    stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n")?;
    stream.write_all(CHANGE_EVENT)?;
    stream.set_nonblocking(true)
}

fn saved_sessions(project: &Path) -> impl Iterator<Item = (String, std::fs::Metadata)> + '_ {
    let root = project.join(".vector").join("sessions");
    std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let entry = entry.ok()?;
            if entry.file_type().ok()?.is_dir() == false {
                return None;
            }

            let id = entry.file_name().into_string().ok()?;
            let dir = session_dir(project, &id).ok()?;
            let metadata = std::fs::metadata(dir.join("document.json")).ok()?;
            metadata.is_file().then_some((id, metadata))
        })
}

fn serve(
    mut stream: TcpStream,
    project: &Path,
    session: &str,
    explicit_session: bool,
    events: &SyncSender<(String, TcpStream)>,
) -> Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    let mut request = String::new();
    let mut reader = BufReader::new(&stream);
    use std::io::Read;
    reader.by_ref().take(4096).read_line(&mut request)?;
    let mut parts = request.split_whitespace();
    let method = parts.next();
    let target = parts.next().unwrap_or("");
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if method == Some("GET") && path == "/api/events" {
        let selected = query.strip_prefix("session=").unwrap_or(session);
        let selected = if session_dir(project, selected).is_ok() {
            selected
        } else {
            session
        };
        drop(reader);
        if let Err(mpsc::TrySendError::Full((_, mut stream))) =
            events.try_send((selected.to_owned(), stream))
        {
            stream.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
        }
        return Ok(());
    }

    let (status, mime, body) = match (method, path) {
        (Some("GET"), "/explorer.js") => ("200 OK", "text/javascript", include_str!("../web/explorer.js").to_owned()),
        (Some("GET"), "/api/explorer") => ("200 OK", "application/json", explorer::snapshot(project, "vector")),
        (Some("GET"), "/") => (
            "200 OK",
            "text/html",
            include_str!("../web/index.html").to_string(),
        ),
        (Some("GET"), "/viewer-captures.js") => ("200 OK", "text/javascript", include_str!("../web/viewer-captures.js").to_string()),
        (Some("GET"), "/viewer-captures.css") => ("200 OK", "text/css", include_str!("../web/viewer-captures.css").to_string()),
        (Some("GET"), "/api/viewer-snapshots") if stream.peer_addr()?.ip().is_loopback() => {
            let result = if let Some(id) = query.strip_prefix("id=") {
                viewer_context::get(project, Some(id), true, |session| viewer_context::model_revision(project, session))
            } else {
                viewer_context::list(project, true)
            };
            capture_response(result)
        }
        (Some("POST"), "/api/viewer-context") => {
            let peer = stream.peer_addr()?;
            let port = stream.local_addr()?.port();
            let result = read_capture(&mut reader, peer, port)
                .and_then(|request| viewer_context::update(project, request, |session| viewer_context::model_revision(project, session)));
            capture_response(result)
        }
        (Some("GET"), "/api/viewer-pick") => capture_response(pick_shape(project, query)),
        (Some("GET"), "/api/sessions") => {
            let mut sessions: Vec<_> = saved_sessions(project).map(|(id, _)| id).collect();
            sessions.sort();
            (
                "200 OK",
                "application/json",
                serde_json::json!({"sessions":sessions,"initial":session,"explicit_session":explicit_session}).to_string(),
            )
        }
        (Some("GET"), "/drawing.svg" | "/api/view") => {
            let selected = query.strip_prefix("session=").unwrap_or(session);
            match session_dir(project, selected) {
                Err(_) => ("400 Bad Request", "text/plain", "Invalid session ID".into()),
                Ok(dir) => match Document::load(&dir) {
                    Ok(doc) if path == "/api/view" => {
                        let layers: Vec<_> = doc.layers.iter().enumerate().rev().map(|(index, layer)| json!({
                            "id":layer.id,"index":index,"name":layer.name,"visible":layer.visible,"locked":layer.locked,
                            "shapes":layer.shapes.iter().map(|shape| &shape.id).collect::<Vec<_>>()
                        })).collect();
                        (
                            "200 OK",
                            "application/json",
                            json!({"layers":layers,"revision":doc.revision,"svg":doc.viewer_svg()})
                                .to_string(),
                        )
                    }
                    Ok(doc) => ("200 OK", "image/svg+xml", doc.svg()),
                    Err(e)
                        if e.downcast_ref::<std::io::Error>()
                            .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
                    {
                        (
                            "404 Not Found",
                            "text/plain",
                            "Waiting for the first drawing".into(),
                        )
                    }
                    Err(e) => ("500 Internal Server Error", "text/plain", e.to_string()),
                },
            }
        }
        _ => ("404 Not Found", "text/plain", "Unknown route".into()),
    };
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {mime}; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
    Ok(())
}

fn capture_response(result: std::result::Result<serde_json::Value, String>) -> (&'static str, &'static str, String) {
    let (status, body) = match result {
        Ok(result) => ("200 OK", json!({"ok":true,"result":result})),
        Err(error) => ("400 Bad Request", json!({"ok":false,"error":error})),
    };
    (status, "application/json", body.to_string())
}

fn read_capture(reader: &mut impl BufRead, peer: std::net::SocketAddr, port: u16) -> std::result::Result<viewer_context::Request, String> {
    use std::io::Read;
    let mut host = None;
    let mut origin = None;
    let mut content_type = None;
    let mut length = None;
    let mut headers = reader.take(16 * 1024);
    loop {
        let mut line = String::new();
        if headers.read_line(&mut line).map_err(|error| error.to_string())? == 0 {
            return Err("Incomplete request headers".into());
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
        let (name, value) = line.split_once(':').ok_or("Invalid header")?;
        let slot = match name.to_ascii_lowercase().as_str() {
            "host" => &mut host,
            "origin" => &mut origin,
            "content-type" => &mut content_type,
            "content-length" => &mut length,
            "transfer-encoding" => return Err("Viewer context requires a fixed request body".into()),
            _ => continue,
        };
        if slot.replace(value.trim().to_owned()).is_some() {
            return Err("Duplicate request header".into());
        }
    }
    let size = length.and_then(|value| value.parse::<usize>().ok()).filter(|size| *size <= 128 * 1024).ok_or("Invalid viewer context body length")?;
    let mut body = vec![0; size];
    reader.read_exact(&mut body).map_err(|error| error.to_string())?;
    if !viewer_context::same_origin(peer, port, host.as_deref().unwrap_or_default(), origin.as_deref().unwrap_or_default()) {
        return Err("Viewer context requests require the local viewer origin".into());
    }
    if content_type.as_deref() != Some("application/json") {
        return Err("Expected application/json".into());
    }
    serde_json::from_slice(&body).map_err(|error| error.to_string())
}

fn pick_shape(project: &Path, query: &str) -> std::result::Result<serde_json::Value, String> {
    let parameters: BTreeMap<_, _> = query.split('&').filter_map(|entry| entry.split_once('=')).collect();
    let session = parameters.get("session").ok_or("Expected a saved session")?;
    let x = parameters.get("x").and_then(|value| value.parse::<f64>().ok()).filter(|value| value.is_finite()).ok_or("Expected a finite X coordinate")?;
    let y = parameters.get("y").and_then(|value| value.parse::<f64>().ok()).filter(|value| value.is_finite()).ok_or("Expected a finite Y coordinate")?;
    let directory = session_dir(project, session).map_err(|error| error.to_string())?;
    let document = Document::load(&directory).map_err(|error| error.to_string())?;
    document.hit_test(x, y).map_err(|error| error.to_string())
}
