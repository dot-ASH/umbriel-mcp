#![allow(dead_code)]

use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

static SCRATCH_COUNTER: AtomicU32 = AtomicU32::new(0);
const RUN_FOLDER_PREFIX: &str = "umbriel-tests-";

fn make_writable_throughout(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let Ok(metadata) = std::fs::symlink_metadata(path) else {
        return;
    };
    if !metadata.is_dir() {
        return;
    }
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755));
    for entry in std::fs::read_dir(path).into_iter().flatten().flatten() {
        make_writable_throughout(&entry.path());
    }
}

fn remove_runs_of_finished_processes() {
    for entry in std::fs::read_dir(std::env::temp_dir())
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(pid) = name.strip_prefix(RUN_FOLDER_PREFIX) else {
            continue;
        };
        let finished = !Path::new("/proc").join(pid).exists();
        if finished && pid.parse::<u32>().is_ok() {
            make_writable_throughout(&entry.path());
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

fn run_folder() -> &'static Path {
    static RUN: OnceLock<PathBuf> = OnceLock::new();
    RUN.get_or_init(|| {
        remove_runs_of_finished_processes();
        let folder =
            std::env::temp_dir().join(format!("{RUN_FOLDER_PREFIX}{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("create the test run folder");
        folder
    })
}

pub fn scratch_directory(purpose: &str) -> PathBuf {
    let directory = run_folder().join(format!(
        "{purpose}-{}",
        SCRATCH_COUNTER.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&directory).expect("create scratch directory");
    directory
}

pub fn logind_reporting(busctl_body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let directory = scratch_directory("logind");
    let busctl = directory.join("busctl");
    std::fs::write(&busctl, format!("#!/bin/sh\n{busctl_body}\n")).expect("write fake busctl");
    std::fs::set_permissions(&busctl, std::fs::Permissions::from_mode(0o755))
        .expect("make fake busctl executable");
    directory
}

pub fn search_path_starting_with(directory: &Path) -> std::ffi::OsString {
    let mut search_path = directory.as_os_str().to_owned();
    if let Some(inherited) = std::env::var_os("PATH") {
        search_path.push(":");
        search_path.push(inherited);
    }
    search_path
}

fn logind_without_a_session() -> &'static Path {
    static DIRECTORY: OnceLock<PathBuf> = OnceLock::new();
    DIRECTORY.get_or_init(|| logind_reporting("exit 1"))
}

pub fn is_tool_error(response: &Value) -> bool {
    response["result"]["isError"] == true
}

pub fn launch_code(response: &Value) -> Option<String> {
    let text = response["result"]["content"][0]["text"].as_str()?;
    let after = text.split("confirmation \"").nth(1)?;
    Some(after.split('"').next()?.to_owned())
}

pub fn call_and_confirm_launch(server: &mut McpProcess, tool: &str, arguments: Value) -> Value {
    let previewed = server.call_tool(tool, arguments);
    match launch_code(&previewed) {
        Some(code) => server.call_tool("confirm_launch", json!({"confirmation": code})),
        None => previewed,
    }
}

pub fn error_message(response: &Value) -> String {
    assert!(
        is_tool_error(response),
        "expected a tool result with isError, got {response}"
    );
    text_content(response)
}

pub fn protocol_error_message(response: &Value) -> String {
    response["error"]["message"]
        .as_str()
        .unwrap_or_else(|| panic!("expected a JSON-RPC error, got {response}"))
        .to_owned()
}

pub struct FakeUmbriel {
    pub path: PathBuf,
    requests: Arc<Mutex<Vec<Value>>>,
    state: Arc<Mutex<FakeState>>,
    subscribers: Arc<Mutex<Vec<UnixStream>>>,
    running: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl FakeUmbriel {
    pub fn start(replies: HashMap<String, Value>) -> Self {
        Self::start_with_focus(replies, Focus::Immediate)
    }

    pub fn start_with_protocol(replies: HashMap<String, Value>, protocol: Protocol) -> Self {
        let fake = Self::start(replies);
        fake.set_protocol(protocol);
        fake
    }

    pub fn set_protocol(&self, protocol: Protocol) {
        self.state.lock().expect("fake state lock").protocol = protocol;
    }

    pub fn start_with_focus(replies: HashMap<String, Value>, focus: Focus) -> Self {
        let path = std::env::temp_dir().join(format!(
            "umbriel-mcp-test-{}-{}.sock",
            std::process::id(),
            unique_suffix()
        ));
        let listener = UnixListener::bind(&path).expect("bind fake compositor socket");
        listener
            .set_nonblocking(true)
            .expect("set fake compositor socket nonblocking");

        let requests = Arc::new(Mutex::new(Vec::new()));
        let subscribers = Arc::new(Mutex::new(Vec::new()));
        let running = Arc::new(AtomicBool::new(true));
        let worker_requests = Arc::clone(&requests);
        let worker_subscribers = Arc::clone(&subscribers);
        let worker_running = Arc::clone(&running);
        let state = Arc::new(Mutex::new(FakeState {
            replies,
            focus,
            pending_focus: None,
            protocol: Protocol::NameColonArgument,
            event_stream: EventStream::Absent,
            effects: HashMap::new(),
            silent_effects: HashMap::new(),
        }));
        let worker_state = Arc::clone(&state);
        let worker = thread::spawn(move || {
            while worker_running.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => handle_fake_request(
                        stream,
                        &mut worker_state.lock().expect("fake state lock"),
                        &worker_requests,
                        &worker_subscribers,
                    ),
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        });

        Self {
            path,
            requests,
            state,
            subscribers,
            running,
            worker: Some(worker),
        }
    }

    pub fn when_action(&self, action: &str, replies_after: Vec<(&str, Value)>) {
        self.state.lock().expect("fake state lock").effects.insert(
            action.to_owned(),
            replies_after
                .into_iter()
                .map(|(command, reply)| (command.to_owned(), reply))
                .collect(),
        );
    }

    pub fn when_action_without_events(&self, action: &str, replies_after: Vec<(&str, Value)>) {
        self.state
            .lock()
            .expect("fake state lock")
            .silent_effects
            .insert(
                action.to_owned(),
                replies_after
                    .into_iter()
                    .map(|(command, reply)| (command.to_owned(), reply))
                    .collect(),
            );
    }

    pub fn set_event_stream(&self, event_stream: EventStream) {
        self.state.lock().expect("fake state lock").event_stream = event_stream;
    }

    pub fn publish(&self, family: &str, data: Value) {
        let line = json!({"event": family, "data": data});
        self.subscribers
            .lock()
            .expect("fake subscribers lock")
            .retain_mut(|subscriber| writeln!(subscriber, "{line}").is_ok());
    }

    pub fn drop_subscribers(&self) {
        for subscriber in self
            .subscribers
            .lock()
            .expect("fake subscribers lock")
            .drain(..)
        {
            let _ = subscriber.shutdown(std::net::Shutdown::Both);
        }
    }

    pub fn subscribe_requests(&self) -> usize {
        self.requests()
            .iter()
            .filter(|request| request["cmd"] == "subscribe")
            .count()
    }

    pub fn wait_for_subscribe_requests(&self, wanted: usize, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        while self.subscribe_requests() < wanted {
            assert!(
                Instant::now() < deadline,
                "expected {wanted} subscribe requests, saw {}",
                self.subscribe_requests()
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    pub fn set_reply(&self, command: &str, reply: Value) {
        self.state
            .lock()
            .expect("fake state lock")
            .replies
            .insert(command.to_owned(), reply);
    }

    pub fn requests(&self) -> Vec<Value> {
        self.requests.lock().expect("fake request lock").clone()
    }
}

impl Drop for FakeUmbriel {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Relaxed);
        let _ = UnixStream::connect(&self.path);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        let _ = std::fs::remove_file(&self.path);
    }
}

fn unique_suffix() -> String {
    static NAMES_GIVEN: AtomicUsize = AtomicUsize::new(0);
    format!(
        "{}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock after epoch")
            .as_nanos(),
        NAMES_GIVEN.fetch_add(1, Ordering::Relaxed)
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    NameColonArgument,
    TypedActions,
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EventStream {
    Absent,
    Refused,
    Streaming,
}

#[derive(Clone, Copy)]
pub enum Focus {
    Immediate,
    After(Duration),
    Never,
}

struct FakeState {
    replies: HashMap<String, Value>,
    focus: Focus,
    pending_focus: Option<(String, Instant)>,
    protocol: Protocol,
    event_stream: EventStream,
    effects: HashMap<String, Vec<(String, Value)>>,
    silent_effects: HashMap<String, Vec<(String, Value)>>,
}

impl FakeState {
    fn refusal(&self, command: &str, request: &Value) -> Option<Value> {
        let unknown = || Some(json!({"err": format!("unknown command: {command}")}));
        match (self.protocol, command) {
            (Protocol::Unknown, "msg" | "action") => unknown(),
            (Protocol::NameColonArgument, "action") => unknown(),
            (Protocol::TypedActions, "msg") => unknown(),
            (Protocol::TypedActions, "action") if request.get("action").is_none() => {
                Some(json!({"err": "missing \"action\""}))
            }
            _ => None,
        }
    }
}

impl FakeState {
    fn request_focus(&mut self, window_id: &str) {
        let ready_at = match self.focus {
            Focus::Immediate => Instant::now(),
            Focus::After(delay) => Instant::now() + delay,
            Focus::Never => return,
        };
        self.pending_focus = Some((window_id.to_owned(), ready_at));
    }

    fn apply_due_focus(&mut self) {
        if let Some((window_id, ready_at)) = self.pending_focus.clone()
            && Instant::now() >= ready_at
        {
            self.replies.insert(
                "focused-window".to_owned(),
                json!({"ok": {"id": window_id, "active": true, "focused": true}}),
            );
            self.pending_focus = None;
        }
    }
}

fn initial_event(state: &FakeState, family: &str) -> Value {
    let data = if family == "overview" {
        json!({"open": false})
    } else {
        state
            .replies
            .get(family)
            .and_then(|reply| reply.get("ok"))
            .cloned()
            .unwrap_or_else(|| json!([]))
    };
    json!({"event": family, "data": data})
}

fn handle_fake_request(
    stream: UnixStream,
    state: &mut FakeState,
    requests: &Arc<Mutex<Vec<Value>>>,
    subscribers: &Arc<Mutex<Vec<UnixStream>>>,
) {
    let mut stream = BufReader::new(stream);
    let mut line = String::new();
    if stream.read_line(&mut line).is_err() || line.is_empty() {
        return;
    }

    let Ok(request) = serde_json::from_str::<Value>(&line) else {
        return;
    };
    let command = request
        .get("cmd")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let record = || {
        requests
            .lock()
            .expect("fake request lock")
            .push(request.clone())
    };
    let subscribes_to_a_stream =
        command == "subscribe" && state.event_stream == EventStream::Streaming;
    if !subscribes_to_a_stream {
        record();
    }
    let action = request
        .get("arg")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if command == "subscribe" {
        match state.event_stream {
            EventStream::Absent => {}
            EventStream::Refused => {
                let mut stream = stream.into_inner();
                let _ = writeln!(stream, "{}", json!({"err": "unknown command: subscribe"}));
                return;
            }
            EventStream::Streaming => {
                let mut stream = stream.into_inner();
                let families: Vec<String> = request["events"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|family| family.as_str().map(str::to_owned))
                    .collect();
                for family in &families {
                    let _ = writeln!(stream, "{}", initial_event(state, family));
                }
                subscribers
                    .lock()
                    .expect("fake subscribers lock")
                    .push(stream);
                record();
                return;
            }
        }
    }
    if let Some(refusal) = state.refusal(command, &request) {
        let mut stream = stream.into_inner();
        let _ = writeln!(stream, "{refusal}");
        return;
    }
    if command == "msg"
        && let Some(window_id) = action
            .strip_prefix("window-focus-warp:")
            .or_else(|| action.strip_prefix("window-focus:"))
    {
        state.request_focus(window_id);
    }
    let typed_action = request.get("action").and_then(Value::as_str);
    if command == "action"
        && matches!(typed_action, Some("window-focus" | "window-focus-warp"))
        && let Some(window_id) = request.get("window").and_then(Value::as_str)
    {
        state.request_focus(window_id);
    }
    let action_name = match command {
        "action" => typed_action.map(str::to_owned),
        "msg" => action
            .split([':', ' '])
            .next()
            .filter(|name| !name.is_empty())
            .map(str::to_owned),
        _ => None,
    };
    if let Some(silent) = action_name
        .as_ref()
        .and_then(|name| state.silent_effects.get(name).cloned())
    {
        for (family, reply) in silent {
            state.replies.insert(family, reply);
        }
    }
    if let Some(effects) = action_name.and_then(|name| state.effects.get(&name).cloned()) {
        for (family, reply) in effects {
            if let Some(data) = reply.get("ok") {
                let line = json!({"event": family, "data": data});
                subscribers
                    .lock()
                    .expect("fake subscribers lock")
                    .retain_mut(|subscriber| writeln!(subscriber, "{line}").is_ok());
            }
            state.replies.insert(family, reply);
        }
    }
    state.apply_due_focus();
    let response = if command == "action" {
        json!({"ok": null})
    } else {
        state
            .replies
            .get(command)
            .cloned()
            .unwrap_or_else(|| json!({"ok": []}))
    };
    let mut stream = stream.into_inner();
    let _ = writeln!(stream, "{response}");
}

pub struct McpProcess {
    pub child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    next_id: u64,
    approval_reply: Option<Value>,
    pub approval_questions: Vec<String>,
    pub approval_forms: Vec<Value>,
}

impl McpProcess {
    pub fn start(socket_path: &std::path::Path) -> Self {
        Self::start_with_args(socket_path, &[])
    }

    pub fn start_with_profile(socket_path: &std::path::Path, profile: &str) -> Self {
        Self::start_with_args(socket_path, &["--profile", profile])
    }

    pub fn start_with_args(socket_path: &std::path::Path, args: &[&str]) -> Self {
        Self::start_with_environment(socket_path, args, &[])
    }

    pub fn start_with_environment(
        socket_path: &std::path::Path,
        args: &[&str],
        environment: &[(&str, &std::ffi::OsStr)],
    ) -> Self {
        Self::start_as_client(socket_path, args, environment, json!({}), None)
    }

    pub fn start_as_client(
        socket_path: &std::path::Path,
        args: &[&str],
        environment: &[(&str, &std::ffi::OsStr)],
        capabilities: Value,
        approval_reply: Option<Value>,
    ) -> Self {
        let mut process =
            Self::start_before_the_handshake(socket_path, args, environment, approval_reply);
        process.initialize(capabilities);
        process
    }

    pub fn start_before_the_handshake(
        socket_path: &std::path::Path,
        args: &[&str],
        environment: &[(&str, &std::ffi::OsStr)],
        approval_reply: Option<Value>,
    ) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_umbriel-mcp"));
        command
            .args(args)
            .env("WAYLAND_DISPLAY", "umbriel-mcp-test-no-display")
            .env(
                "PATH",
                search_path_starting_with(logind_without_a_session()),
            )
            .env("XDG_CONFIG_HOME", scratch_directory("no-user-config"))
            .env("XDG_CONFIG_DIRS", scratch_directory("no-shared-config"))
            .env("XDG_DATA_HOME", scratch_directory("no-user-apps"))
            .env("XDG_DATA_DIRS", scratch_directory("no-shared-apps"))
            .env("XDG_CURRENT_DESKTOP", "umbriel")
            .envs(environment.iter().copied())
            .env("UMBRIEL_SOCKET", socket_path);
        Self::spawn(command, approval_reply)
    }

    pub fn start_live() -> Self {
        let mut process = Self::spawn(Command::new(env!("CARGO_BIN_EXE_umbriel-mcp")), None);
        process.initialize(json!({}));
        process
    }

    fn spawn(mut command: Command, approval_reply: Option<Value>) -> Self {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("start MCP server binary");
        let input = child.stdin.take().expect("MCP server stdin");
        let output = BufReader::new(child.stdout.take().expect("MCP server stdout"));
        Self {
            child,
            input,
            output,
            next_id: 1,
            approval_reply,
            approval_questions: Vec::new(),
            approval_forms: Vec::new(),
        }
    }

    pub fn initialize(&mut self, capabilities: Value) {
        let initialized = self.request(
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": capabilities,
                "clientInfo": { "name": "contract-test", "version": "1" }
            }),
        );
        assert_eq!(initialized["result"]["serverInfo"]["name"], "umbriel-mcp");
        self.notify("notifications/initialized", json!({}));
    }

    pub fn notify(&mut self, method: &str, params: Value) {
        let message = json!({"jsonrpc":"2.0", "method":method, "params":params});
        self.write_to_server(&format!("{message}\n"));
    }

    pub fn request(&mut self, method: &str, params: Value) -> Value {
        let (id, line) = self.next_request(method, params);
        self.write_to_server(&line);

        loop {
            let response = self.next_message();
            if response.get("method").is_some() {
                self.answer_server_request(&response);
                continue;
            }
            if response.get("id").and_then(Value::as_u64) == Some(id) {
                return response;
            }
        }
    }

    pub fn send_tool_calls_together(&mut self, calls: &[(&str, Value)]) -> Vec<Value> {
        let first_id = self.next_id;
        let batch: String = calls
            .iter()
            .map(|(name, arguments)| self.next_tool_call(name, arguments).1)
            .collect();
        self.write_to_server(&batch);

        let mut answers = vec![Value::Null; calls.len()];
        while answers.iter().any(Value::is_null) {
            let answer = self.next_message();
            if let Some(id) = answer.get("id").and_then(Value::as_u64) {
                answers[(id - first_id) as usize] = answer;
            }
        }
        answers
    }

    pub fn send_tool_call(&mut self, name: &str, arguments: Value) -> u64 {
        let (id, line) = self.next_tool_call(name, &arguments);
        self.write_to_server(&line);
        id
    }

    fn next_tool_call(&mut self, name: &str, arguments: &Value) -> (u64, String) {
        self.next_request("tools/call", json!({"name": name, "arguments": arguments}))
    }

    fn next_request(&mut self, method: &str, params: Value) -> (u64, String) {
        let id = self.next_id;
        self.next_id += 1;
        let request = json!({"jsonrpc":"2.0", "id":id, "method":method, "params":params});
        (id, format!("{request}\n"))
    }

    fn write_to_server(&mut self, lines: &str) {
        self.input
            .write_all(lines.as_bytes())
            .expect("write MCP message");
        self.input.flush().expect("flush MCP message");
    }

    fn next_message(&mut self) -> Value {
        let mut line = String::new();
        self.output.read_line(&mut line).expect("read MCP message");
        assert!(!line.is_empty(), "MCP server closed stdout unexpectedly");
        serde_json::from_str(&line).expect("MCP message JSON")
    }

    fn answer_server_request(&mut self, request: &Value) {
        let Some(request_id) = request.get("id") else {
            return;
        };
        let result = if request["method"] == "elicitation/create" {
            self.approval_forms
                .push(request["params"]["requestedSchema"].clone());
            self.approval_questions.push(
                request["params"]["message"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
            );
            self.approval_reply
                .clone()
                .unwrap_or_else(|| json!({"action": "cancel"}))
        } else {
            json!({})
        };
        let message = json!({"jsonrpc":"2.0", "id": request_id, "result": result});
        writeln!(self.input, "{message}").expect("answer server request");
        self.input.flush().expect("flush answer");
    }

    pub fn call_tool(&mut self, name: &str, arguments: Value) -> Value {
        self.request("tools/call", json!({"name":name, "arguments":arguments}))
    }

    pub fn call_text(&mut self, tool: &str, arguments: Value) -> String {
        let response = self.call_tool(tool, arguments);
        assert!(
            response.get("error").is_none() && !is_tool_error(&response),
            "{tool} failed: {response}"
        );
        text_content(&response)
    }
}

impl Drop for McpProcess {
    fn drop(&mut self) {
        let _ = self.input.flush();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn text_content(response: &Value) -> String {
    response["result"]["content"]
        .as_array()
        .expect("tool result content")
        .iter()
        .filter_map(|block| block["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}
