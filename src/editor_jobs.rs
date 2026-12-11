use serde_json::{Value, json};
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
#[cfg(not(windows))]
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const IDLE_TIMEOUT: Duration = Duration::from_secs(1800);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const POLL_INTERVAL: Duration = Duration::from_millis(40);
const ABANDONED_REPLY_AGE: Duration = Duration::from_secs(60);

type Result<T> = std::result::Result<T, String>;

struct ActiveJob {
    id: String,
    worker: JoinHandle<Result<()>>,
}

struct Editor {
    root: PathBuf,
    active: Option<ActiveJob>,
    idle_since: Instant,
    pinned: bool,
    closing: bool,
}

pub fn is_control(name: &str) -> bool {
    matches!(name, "batch_submit" | "batch_status" | "editor_lease")
}

pub fn tools() -> Vec<Value> {
    vec![
        json!({
            "name":"batch_submit",
            "description":"Start an ordered editor job that survives client disconnects. Reuse the same id and commands if acknowledgement is lost.",
            "inputSchema":{"type":"object","properties":{"id":{"type":"string"},"commands":{"type":"array","minItems":1,"maxItems":1024,"items":{"type":"object"}}},"required":["id","commands"]}
        }),
        json!({
            "name":"batch_status",
            "description":"Read an editor job status or its one-based command reply.",
            "inputSchema":{"type":"object","properties":{"id":{"type":"string"},"reply":{"type":"integer","minimum":1,"maximum":1024}},"required":["id"]}
        }),
        json!({
            "name":"editor_lease",
            "description":"Inspect, renew, pin, unpin, or close the job editor once idle.",
            "inputSchema":{"type":"object","properties":{"action":{"type":"string","enum":["status","renew","pin","unpin","close_when_idle"]}}}
        }),
    ]
}

pub fn route(directory: &Path, launch_args: &[OsString], request: &Value) -> Result<Value> {
    let name = request["command"].as_str().unwrap_or_default();
    let root = directory.join("batch-jobs");
    let mailbox = root.join("mailbox");
    fs::create_dir_all(&mailbox).map_err(|error| error.to_string())?;

    let lock = open_lock(&root)?;
    let offline = lock_if_idle(&lock)?;
    if offline.is_some() && let Some(response) = offline_read(&root, request) {
        return response;
    }

    let token = request_token();
    let message = mailbox.join(format!("{token}.request"));
    let reply = mailbox.join(format!("{token}.reply"));
    write(&message, request)?;
    let needs_host = offline.is_some();
    drop(offline);

    let started = Instant::now();
    let mut last_launch = None;
    if needs_host {
        if let Err(error) = launch(launch_args) {
            let _ = fs::remove_file(&message);
            return Err(error);
        }
        last_launch = Some(Instant::now());
    }

    while started.elapsed() < REQUEST_TIMEOUT {
        match fs::read(&reply) {
            Ok(bytes) => {
                let _ = fs::remove_file(&reply);
                let response: Value = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
                if response["ok"] == true {
                    return Ok(response);
                }
                return Err(response["error"].as_str().unwrap_or("editor request failed").to_owned());
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }

        let can_retry = last_launch.is_none_or(|time| time.elapsed() >= Duration::from_secs(1));
        if can_retry && message.exists() && let Some(offline) = lock_if_idle(&lock)? {
            if let Some(response) = offline_read(&root, request) {
                let _ = fs::remove_file(&message);
                return response;
            }

            drop(offline);
            if let Err(error) = launch(launch_args) {
                let _ = fs::remove_file(&message);
                return Err(error);
            }
            last_launch = Some(Instant::now());
        }
        thread::sleep(POLL_INTERVAL);
    }

    let _ = fs::remove_file(&message);
    let id = request["id"].as_str();
    let recovery = match id {
        Some(id) => format!(" Check batch_status for {id:?} before retrying with the same id."),
        None => String::new(),
    };
    Err(format!("could not confirm {name} within {} seconds.{recovery}", REQUEST_TIMEOUT.as_secs()))
}

fn offline_read(root: &Path, request: &Value) -> Option<Result<Value>> {
    if request["command"] == "batch_status" {
        return Some(status(root, request, None).map(envelope));
    }

    let action = request.get("action").map(Value::as_str).unwrap_or(Some("status"));
    if request["command"] == "editor_lease" && matches!(action, Some("status" | "close_when_idle")) {
        return Some(Ok(envelope(json!({
            "editor_running":false,"pinned":false,"closing":action == Some("close_when_idle"),"job_active":false,
            "idle_timeout_seconds":IDLE_TIMEOUT.as_secs(),"idle_remaining_ms":null
        }))));
    }

    None
}

pub fn serve(directory: &Path, execute: impl FnMut(Value) -> Value + Send + 'static) -> Result<()> {
    let root = directory.join("batch-jobs");
    let mailbox = root.join("mailbox");
    fs::create_dir_all(&mailbox).map_err(|error| error.to_string())?;

    let lock = open_lock(&root)?;
    let Some(_guard) = lock_if_idle(&lock)? else {
        return Ok(());
    };

    let execute = Arc::new(Mutex::new(execute));
    let mut editor = Editor {
        root,
        active: None,
        idle_since: Instant::now(),
        pinned: false,
        closing: false,
    };
    let mut last_cleanup = None;

    loop {
        editor.finish_job();
        let cleanup = last_cleanup.is_none_or(|time: Instant| time.elapsed() >= ABANDONED_REPLY_AGE);
        let requests = fs::read_dir(&mailbox).map_err(|error| error.to_string())?;
        for entry in requests.flatten() {
            let path = entry.path();
            let extension = path.extension().and_then(|extension| extension.to_str());
            if extension != Some("request") {
                if cleanup && matches!(extension, Some("reply" | "tmp")) && older_than(&entry, ABANDONED_REPLY_AGE) {
                    let _ = fs::remove_file(path);
                }
                continue;
            }

            if older_than(&entry, REQUEST_TIMEOUT) {
                let _ = fs::remove_file(path);
                continue;
            }

            let Ok(request) = read(&path) else { continue };
            if fs::remove_file(&path).is_err() {
                continue;
            }

            let response = editor.dispatch(&request, &execute).map_or_else(|error| json!({"ok":false,"error":error}), envelope);
            let _ = write(&path.with_extension("reply"), &response);
        }
        if cleanup {
            last_cleanup = Some(Instant::now());
        }

        if editor.active.is_none() && (editor.closing || (!editor.pinned && editor.idle_since.elapsed() >= IDLE_TIMEOUT)) {
            return Ok(());
        }

        thread::sleep(POLL_INTERVAL);
    }
}

impl Editor {
    fn finish_job(&mut self) {
        if self.active.as_ref().is_some_and(|job| job.worker.is_finished()) {
            let job = self.active.take().unwrap();
            let _ = job.worker.join();
            self.idle_since = Instant::now();
        }
    }

    fn dispatch<F>(&mut self, request: &Value, execute: &Arc<Mutex<F>>) -> Result<Value>
    where
        F: FnMut(Value) -> Value + Send + 'static,
    {
        self.finish_job();
        match request["command"].as_str() {
            Some("batch_submit") => self.submit(request, execute),
            Some("batch_status") => status(&self.root, request, self.active.as_ref().map(|job| job.id.as_str())),
            Some("editor_lease") => self.lease(request),
            _ => Err("unknown editor control".into()),
        }
    }

    fn submit<F>(&mut self, request: &Value, execute: &Arc<Mutex<F>>) -> Result<Value>
    where
        F: FnMut(Value) -> Value + Send + 'static,
    {
        let id = job_id(request)?;
        let directory = self.root.join(format!("job-{id}"));
        let request_path = directory.join("request.json");
        let commands = request["commands"].as_array().ok_or("commands must be an array")?;
        if commands.is_empty() || commands.len() > 1024 {
            return Err("commands must contain 1..1024 command objects".into());
        }

        for command in commands {
            let name = command["command"].as_str().ok_or("each job command must have a command name")?;
            if is_control(name) {
                return Err("editor controls cannot be nested inside a job".into());
            }
        }

        if request_path.try_exists().map_err(|error| error.to_string())? {
            if read(&request_path)? != request["commands"] {
                return Err("job id already belongs to a different batch".into());
            }
            return status(&self.root, request, self.active.as_ref().map(|job| job.id.as_str()));
        }

        if self.closing {
            return Err("editor is closing and cannot accept a new batch job".into());
        }

        if self.active.is_some() {
            return Err("editor already has an active batch job".into());
        }

        fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
        let initial = json!({"id":id,"state":"queued","total":commands.len(),"completed":0});
        write(&directory.join("status.json"), &initial)?;
        write(&request_path, &request["commands"])?;

        let execute = Arc::clone(execute);
        let commands = commands.clone();
        let worker_status = initial.clone();
        let worker = thread::Builder::new().name("editor-job".into()).spawn(move || {
            run_job(&directory, commands, worker_status, &execute)
        }).map_err(|error| error.to_string())?;
        self.active = Some(ActiveJob { id: id.to_owned(), worker });
        Ok(initial)
    }

    fn lease(&mut self, request: &Value) -> Result<Value> {
        let action = request.get("action").map(Value::as_str).unwrap_or(Some("status"));
        match action {
            Some("status") => {}
            Some("close_when_idle") => self.closing = true,
            Some("renew" | "pin" | "unpin") if self.closing => return Err("editor is already closing".into()),
            Some("renew") => self.idle_since = Instant::now(),
            Some("pin") => self.pinned = true,
            Some("unpin") => {
                self.pinned = false;
                self.idle_since = Instant::now();
            }
            _ => return Err("action must be status, renew, pin, unpin or close_when_idle".into()),
        }

        let job_active = self.active.is_some();
        let remaining = if self.pinned || job_active || self.closing {
            None
        } else {
            Some(IDLE_TIMEOUT.saturating_sub(self.idle_since.elapsed()).as_millis() as u64)
        };
        Ok(json!({
            "editor_running":true,"pinned":self.pinned,"closing":self.closing,"job_active":job_active,
            "idle_timeout_seconds":IDLE_TIMEOUT.as_secs(),"idle_remaining_ms":remaining
        }))
    }
}

fn run_job<F>(directory: &Path, commands: Vec<Value>, mut status: Value, execute: &Mutex<F>) -> Result<()>
where
    F: FnMut(Value) -> Value,
{
    let mut execute = execute.lock().map_err(|error| error.to_string())?;
    let status_path = directory.join("status.json");
    status["state"] = json!("running");

    for (offset, command) in commands.into_iter().enumerate() {
        let index = offset + 1;
        status["current_command"] = json!(index);
        write(&status_path, &status)?;

        let reply = execute(command);
        let failed = reply["ok"] != true || reply["recording_error"].is_string();
        if !failed && let Some(revision) = reply.get("saved_revision").or_else(|| reply["result"].get("saved_revision")) {
            status["saved_revision"] = revision.clone();
        }

        write(&directory.join(format!("reply-{index}.json")), &reply)?;
        status["completed"] = json!(index);
        status["current_command"] = Value::Null;
        if failed {
            status["state"] = json!("failed");
            status["failed_command"] = json!(index);
            return write(&status_path, &status);
        }
        if status["completed"] == status["total"] {
            status["state"] = json!("completed");
        }
        write(&status_path, &status)?;
    }

    Ok(())
}

fn status(root: &Path, request: &Value, active: Option<&str>) -> Result<Value> {
    let id = job_id(request)?;
    let directory = root.join(format!("job-{id}"));
    let mut status = read(&directory.join("status.json")).map_err(|error| format!("cannot read batch job {id}: {error}"))?;
    if active != Some(id) && matches!(status["state"].as_str(), Some("queued" | "running")) {
        status["state"] = json!("interrupted");
    }

    if let Some(reply) = request.get("reply") {
        let index = reply.as_u64().filter(|index| (1..=1024).contains(index)).ok_or("reply must be a one-based command index")?;
        status["reply"] = read(&directory.join(format!("reply-{index}.json")))?;
    }

    Ok(status)
}

fn job_id(request: &Value) -> Result<&str> {
    request["id"].as_str().filter(|id| {
        !id.is_empty() && id.len() <= 80 && id.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    }).ok_or_else(|| "job id must contain 1..80 lowercase letters, digits or hyphens".into())
}

#[cfg(not(windows))]
fn launch(arguments: &[OsString]) -> Result<()> {
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let mut process = Command::new(executable);
    process.arg("--editor-job-host").args(arguments);
    process.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        process.process_group(0);
    }

    let mut child = process.spawn().map_err(|error| error.to_string())?;
    thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(windows)]
fn launch(arguments: &[OsString]) -> Result<()> {
    use std::ffi::{OsStr, c_void};
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::{null, null_mut};

    #[repr(C)]
    struct StartupInfo {
        size: u32,
        reserved: *mut u16,
        desktop: *mut u16,
        title: *mut u16,
        position_and_size: [u32; 7],
        flags: u32,
        show_window: u16,
        reserved_bytes: u16,
        reserved_buffer: *mut u8,
        standard_handles: [*mut c_void; 3],
    }

    #[repr(C)]
    struct ProcessInformation {
        process: *mut c_void,
        thread: *mut c_void,
        process_id: u32,
        thread_id: u32,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateProcessW(
            application: *const u16, command_line: *mut u16, process_attributes: *const c_void,
            thread_attributes: *const c_void, inherit_handles: i32, flags: u32, environment: *const c_void,
            directory: *const u16, startup: *const StartupInfo, process: *mut ProcessInformation,
        ) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let application: Vec<_> = executable.as_os_str().encode_wide().chain([0]).collect();
    let mut command_line = Vec::new();
    quote_windows_argument(&mut command_line, executable.as_os_str())?;
    for argument in std::iter::once(OsStr::new("--editor-job-host")).chain(arguments.iter().map(OsString::as_os_str)) {
        command_line.push(u16::from(b' '));
        quote_windows_argument(&mut command_line, argument)?;
    }
    command_line.push(0);

    let startup = StartupInfo {
        size: std::mem::size_of::<StartupInfo>() as u32,
        reserved: null_mut(),
        desktop: null_mut(),
        title: null_mut(),
        position_and_size: [0; 7],
        flags: 0,
        show_window: 0,
        reserved_bytes: 0,
        reserved_buffer: null_mut(),
        standard_handles: [null_mut(); 3],
    };
    let mut process = ProcessInformation {
        process: null_mut(),
        thread: null_mut(),
        process_id: 0,
        thread_id: 0,
    };

    const CREATE_NO_WINDOW: u32 = 0x08000000;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x00000200;
    // Inheriting handles would keep a disconnected client's output pipes open.
    let created = unsafe {
        CreateProcessW(application.as_ptr(), command_line.as_mut_ptr(), null(), null(), 0,
            CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP, null(), null(), &startup, &mut process)
    };
    if created == 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }

    unsafe {
        CloseHandle(process.thread);
        CloseHandle(process.process);
    }
    Ok(())
}

#[cfg(windows)]
fn quote_windows_argument(command_line: &mut Vec<u16>, argument: &std::ffi::OsStr) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;

    let quote = u16::from(b'"');
    let slash = u16::from(b'\\');
    let mut slashes = 0;
    command_line.push(quote);
    for character in argument.encode_wide() {
        if character == 0 {
            return Err("editor argument contains a null character".into());
        }
        if character == slash {
            slashes += 1;
            continue;
        }

        let escapes = if character == quote { slashes * 2 + 1 } else { slashes };
        command_line.extend(std::iter::repeat_n(slash, escapes));
        command_line.push(character);
        slashes = 0;
    }
    command_line.extend(std::iter::repeat_n(slash, slashes * 2));
    command_line.push(quote);
    Ok(())
}

fn open_lock(root: &Path) -> Result<File> {
    File::options().read(true).write(true).create(true).truncate(false).open(root.join("editor.lock")).map_err(|error| error.to_string())
}

fn lock_if_idle(file: &File) -> Result<Option<LockGuard<'_>>> {
    match file.try_lock() {
        Ok(()) => Ok(Some(LockGuard(file))),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

struct LockGuard<'a>(&'a File);

impl Drop for LockGuard<'_> {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn request_token() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let timestamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("{timestamp}-{}-{sequence}", std::process::id())
}

fn envelope(result: Value) -> Value {
    json!({"ok":true,"result":result})
}

fn older_than(entry: &fs::DirEntry, age: Duration) -> bool {
    let modified = entry.metadata().and_then(|metadata| metadata.modified());
    modified.ok().and_then(|time| time.elapsed().ok()).is_some_and(|elapsed| elapsed >= age)
}

fn read(path: &Path) -> Result<Value> {
    let bytes = fs::read(path).map_err(|error| error.to_string())?;
    serde_json::from_slice(&bytes).map_err(|error| error.to_string())
}

fn write(path: &Path, value: &Value) -> Result<()> {
    let temporary = path.with_extension(format!("{}.tmp", path.extension().and_then(|extension| extension.to_str()).unwrap_or_default()));
    let bytes = serde_json::to_vec(value).map_err(|error| error.to_string())?;
    let mut file = File::create(&temporary).map_err(|error| error.to_string())?;
    std::io::Write::write_all(&mut file, &bytes).map_err(|error| error.to_string())?;
    file.sync_all().map_err(|error| error.to_string())?;
    drop(file);
    fs::rename(temporary, path).map_err(|error| error.to_string())
}
