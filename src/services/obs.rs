//! Controls OBS on this computer through obs-websocket (protocol 5, part of
//! OBS since version 28).
//!
//! Nothing to set up in the app: port and password come from OBS's own
//! config file, read again for every attempt. The connection is kept up in
//! the background, so OBS can start, stop and restart at any time.

use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::{self, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

/// obs-websocket's settings in OBS's config folder.
const CONFIG_FILE: &str = "plugin_config/obs-websocket/config.json";
const RETRY: Duration = Duration::from_secs(5);
/// For the handshake, and for the answer to a request.
const TIMEOUT: Duration = Duration::from_secs(5);

/// The protocol's message types.
mod op {
    pub const HELLO: u64 = 0;
    pub const IDENTIFY: u64 = 1;
    pub const IDENTIFIED: u64 = 2;
    pub const EVENT: u64 = 5;
    pub const REQUEST: u64 = 6;
    pub const RESPONSE: u64 = 7;
    pub const BATCH: u64 = 8;
    pub const BATCH_RESPONSE: u64 = 9;
}
const RPC_VERSION: u64 = 1;
/// Config (scene collections), Scenes and Outputs (stream, recording).
const EVENTS: u64 = 1 << 1 | 1 << 2 | 1 << 6;
const CLOSE_AUTHENTICATION_FAILED: u16 = 4009;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ObsStatus {
    /// OBS is not running or not installed.
    #[default]
    Offline,
    /// The WebSocket server is off in OBS's settings.
    ServerDisabled,
    WrongPassword,
    Connected(ObsState),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ObsState {
    /// The scene on air.
    pub scene: String,
    /// All scenes of the scene collection, in OBS's order.
    pub scenes: Vec<String>,
    pub streaming: bool,
    pub recording: bool,
}

impl ObsStatus {
    /// For the window: "OBS: Tisch · Stream · Aufnahme".
    pub fn label(&self) -> String {
        match self {
            ObsStatus::Offline => "OBS nicht verbunden".to_owned(),
            ObsStatus::ServerDisabled => "OBS: WebSocket-Server ausgeschaltet".to_owned(),
            ObsStatus::WrongPassword => "OBS: WebSocket-Passwort falsch".to_owned(),
            ObsStatus::Connected(state) => {
                let mut text = format!("OBS: {}", state.scene);
                if state.streaming {
                    text.push_str(" · Stream");
                }
                if state.recording {
                    text.push_str(" · Aufnahme");
                }
                text
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum ObsError {
    #[error("OBS ist nicht verbunden")]
    NotConnected,
    #[error("OBS antwortet nicht")]
    NoAnswer,
    #[error("OBS lehnt ab: {0}")]
    Refused(String),
}

type Reply = oneshot::Sender<Result<Value, ObsError>>;

struct Request {
    name: &'static str,
    data: Value,
    reply: Reply,
}

/// A handle to the connection; it ends when the last one is dropped.
#[derive(Clone)]
pub struct Obs {
    status: watch::Receiver<ObsStatus>,
    #[cfg_attr(not(test), expect(dead_code, reason = "for the automation to come"))]
    requests: mpsc::Sender<Request>,
}

#[cfg_attr(not(test), expect(dead_code, reason = "for the automation to come"))]
impl Obs {
    /// Puts a scene on air.
    pub async fn set_scene(&self, name: &str) -> Result<(), ObsError> {
        self.request("SetCurrentProgramScene", json!({"sceneName": name}))
            .await
            .map(drop)
    }

    /// Starts or stops the stream. OBS refuses what is the case already.
    pub async fn set_streaming(&self, on: bool) -> Result<(), ObsError> {
        let name = if on { "StartStream" } else { "StopStream" };
        self.request(name, Value::Null).await.map(drop)
    }

    /// Starts or stops the recording. OBS refuses what is the case already.
    pub async fn set_recording(&self, on: bool) -> Result<(), ObsError> {
        let name = if on { "StartRecord" } else { "StopRecord" };
        self.request(name, Value::Null).await.map(drop)
    }

    /// Any request of the protocol, with its response data.
    async fn request(&self, name: &'static str, data: Value) -> Result<Value, ObsError> {
        let (reply, answer) = oneshot::channel();
        let request = Request { name, data, reply };
        let answer = async {
            self.requests
                .send(request)
                .await
                .map_err(|_| ObsError::NotConnected)?;
            answer.await.unwrap_or(Err(ObsError::NotConnected))
        };
        timeout(TIMEOUT, answer)
            .await
            .unwrap_or(Err(ObsError::NoAnswer))
    }
}

impl Obs {
    /// Connects in the background, now and whenever the connection is lost.
    /// `obs_dir` finds OBS's config folder. Must be called inside a tokio
    /// runtime.
    pub fn start(obs_dir: impl Fn() -> Option<PathBuf> + Send + 'static) -> Self {
        Self::start_with(obs_dir, RETRY)
    }

    fn start_with(obs_dir: impl Fn() -> Option<PathBuf> + Send + 'static, retry: Duration) -> Self {
        let (status_tx, status) = watch::channel(ObsStatus::default());
        let (requests, mut requests_rx) = mpsc::channel(16);
        tokio::spawn(async move {
            loop {
                let config = obs_dir().and_then(|dir| Config::read(&dir));
                let Some(reason) = attempt(config, &status_tx, &mut requests_rx).await else {
                    return;
                };
                set_status(&status_tx, reason);
                if !refuse_requests_for(retry, &mut requests_rx).await {
                    return;
                }
            }
        });
        Self { status, requests }
    }

    pub fn subscribe(&self) -> watch::Receiver<ObsStatus> {
        self.status.clone()
    }
}

/// Publishes a status and logs a new one once, not every retry.
fn set_status(tx: &watch::Sender<ObsStatus>, status: ObsStatus) {
    tx.send_if_modified(|current| {
        let changed = *current != status;
        if changed {
            tracing::info!("{}", status.label());
            *current = status;
        }
        changed
    });
}

/// Waits before the next attempt. `false`: nobody uses OBS any more.
async fn refuse_requests_for(wait: Duration, requests: &mut mpsc::Receiver<Request>) -> bool {
    let wait = tokio::time::sleep(wait);
    tokio::pin!(wait);
    loop {
        tokio::select! {
            () = &mut wait => return true,
            request = requests.recv() => match request {
                Some(request) => {
                    let _ = request.reply.send(Err(ObsError::NotConnected));
                }
                None => return false,
            },
        }
    }
}

/// One connection, from start to end. The status says why there is none (any
/// more); `None`: nobody uses OBS any more.
async fn attempt(
    config: Option<Config>,
    status: &watch::Sender<ObsStatus>,
    requests: &mut mpsc::Receiver<Request>,
) -> Option<ObsStatus> {
    let Some(config) = config else {
        return Some(ObsStatus::Offline);
    };
    if !config.server_enabled {
        return Some(ObsStatus::ServerDisabled);
    }
    let result = match timeout(TIMEOUT, connect(&config)).await {
        Ok(Ok(socket)) => run(socket, status, requests).await,
        Ok(Err(e)) => Err(e),
        Err(_) => Err(Lost::Other("no answer to the handshake".to_owned())),
    };
    match result {
        Ok(()) => None,
        Err(Lost::WrongPassword) => Some(ObsStatus::WrongPassword),
        Err(Lost::Other(reason)) => {
            tracing::debug!("No OBS connection: {reason}");
            Some(ObsStatus::Offline)
        }
    }
}

/// The part of obs-websocket's config file the connection needs.
#[derive(Deserialize)]
#[serde(default)]
struct Config {
    server_enabled: bool,
    server_port: u16,
    server_password: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            server_enabled: false,
            server_port: 4455,
            server_password: String::new(),
        }
    }
}

impl Config {
    fn read(obs_dir: &Path) -> Option<Self> {
        let path = obs_dir.join(CONFIG_FILE);
        let text = std::fs::read_to_string(&path).ok()?;
        serde_json::from_str(&text)
            // The error names a position, never the content (the password).
            .inspect_err(|e| tracing::debug!("{} not read: {e}", path.display()))
            .ok()
    }
}

/// Why a connection ended.
#[derive(Debug)]
enum Lost {
    WrongPassword,
    Other(String),
}

impl From<tungstenite::Error> for Lost {
    fn from(e: tungstenite::Error) -> Self {
        Lost::Other(e.to_string())
    }
}

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Connects and identifies (Hello, Identify, Identified).
async fn connect(config: &Config) -> Result<Socket, Lost> {
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}", config.server_port)).await?;
    let hello = expect(&mut socket, op::HELLO).await?;
    let mut identify = json!({"rpcVersion": RPC_VERSION, "eventSubscriptions": EVENTS});
    // Only there when OBS wants a password.
    if let Some(auth) = hello.get("authentication") {
        let text = |name: &str| auth[name].as_str().unwrap_or_default();
        identify["authentication"] =
            authentication(&config.server_password, text("salt"), text("challenge")).into();
    }
    send(&mut socket, op::IDENTIFY, identify).await?;
    expect(&mut socket, op::IDENTIFIED).await?;
    Ok(socket)
}

fn authentication(password: &str, salt: &str, challenge: &str) -> String {
    let hash = |a: &str, b: &str| BASE64.encode(Sha256::digest(format!("{a}{b}")));
    hash(&hash(password, salt), challenge)
}

async fn send(socket: &mut Socket, op: u64, data: Value) -> Result<(), Lost> {
    let message = json!({"op": op, "d": data}).to_string();
    Ok(socket.send(Message::Text(message.into())).await?)
}

/// The next message: its type and data.
async fn receive(socket: &mut Socket) -> Result<(u64, Value), Lost> {
    loop {
        match socket.next().await {
            Some(Ok(Message::Text(text))) => {
                let mut message: Value =
                    serde_json::from_str(&text).map_err(|e| Lost::Other(e.to_string()))?;
                let op = message["op"]
                    .as_u64()
                    .ok_or_else(|| Lost::Other("message without a type".to_owned()))?;
                return Ok((op, message["d"].take()));
            }
            Some(Ok(Message::Close(Some(frame))))
                if u16::from(frame.code) == CLOSE_AUTHENTICATION_FAILED =>
            {
                return Err(Lost::WrongPassword);
            }
            Some(Ok(Message::Close(_))) | None => {
                return Err(Lost::Other("closed by OBS".to_owned()));
            }
            Some(Ok(_)) => {} // ping, pong
            Some(Err(e)) => return Err(e.into()),
        }
    }
}

async fn expect(socket: &mut Socket, op: u64) -> Result<Value, Lost> {
    match receive(socket).await? {
        (got, data) if got == op => Ok(data),
        (got, _) => Err(Lost::Other(format!("message type {got}, expected {op}"))),
    }
}

/// Serves requests and keeps the status up to date until the connection is
/// lost; `Ok` when nobody uses OBS any more.
async fn run(
    mut socket: Socket,
    status: &watch::Sender<ObsStatus>,
    requests: &mut mpsc::Receiver<Request>,
) -> Result<(), Lost> {
    let mut pending: HashMap<String, Reply> = HashMap::new();
    let mut last_id = 0u64;
    request_state(&mut socket).await?;
    loop {
        tokio::select! {
            request = requests.recv() => {
                let Some(Request { name, data, reply }) = request else {
                    let _ = socket.close(None).await;
                    return Ok(());
                };
                last_id += 1;
                let id = last_id.to_string();
                tracing::info!("OBS request {name} {data}");
                let mut message = json!({"requestType": name, "requestId": id});
                if !data.is_null() {
                    message["requestData"] = data;
                }
                pending.insert(id, reply);
                send(&mut socket, op::REQUEST, message).await?;
            }
            message = receive(&mut socket) => match message? {
                // Events only say that something changed; reading the whole
                // state again cannot get out of step with OBS.
                (op::EVENT, _) => request_state(&mut socket).await?,
                (op::BATCH_RESPONSE, data) => match state(&data) {
                    Some(state) => set_status(status, ObsStatus::Connected(state)),
                    // While OBS loads a scene collection; an event follows.
                    None => tracing::debug!("OBS state not available"),
                },
                (op::RESPONSE, data) => {
                    let id = data["requestId"].as_str().unwrap_or_default();
                    if let Some(reply) = pending.remove(id) {
                        let _ = reply.send(answer(&data));
                    }
                }
                _ => {}
            },
        }
    }
}

const STATE_REQUESTS: [&str; 3] = ["GetSceneList", "GetStreamStatus", "GetRecordStatus"];

async fn request_state(socket: &mut Socket) -> Result<(), Lost> {
    let requests = STATE_REQUESTS.map(|name| json!({"requestType": name}));
    let batch = json!({"requestId": "state", "requests": requests});
    send(socket, op::BATCH, batch).await
}

/// The state from the answers to [`STATE_REQUESTS`], if there are all.
fn state(batch: &Value) -> Option<ObsState> {
    let data = |name: &str| {
        let results = batch["results"].as_array()?;
        let result = results.iter().find(|r| r["requestType"] == name)?;
        result.get("responseData")
    };
    let scene_list = data("GetSceneList")?;
    let mut scenes: Vec<(u64, &str)> = scene_list["scenes"]
        .as_array()?
        .iter()
        .filter_map(|s| Some((s["sceneIndex"].as_u64()?, s["sceneName"].as_str()?)))
        .collect();
    // Index 0 is the scene at the bottom of OBS's list.
    scenes.sort_by_key(|(index, _)| std::cmp::Reverse(*index));
    Some(ObsState {
        scene: scene_list["currentProgramSceneName"].as_str()?.to_owned(),
        scenes: scenes.iter().map(|(_, name)| (*name).to_owned()).collect(),
        streaming: data("GetStreamStatus")?["outputActive"].as_bool()?,
        recording: data("GetRecordStatus")?["outputActive"].as_bool()?,
    })
}

fn answer(response: &Value) -> Result<Value, ObsError> {
    let status = &response["requestStatus"];
    if status["result"] == true {
        return Ok(response["responseData"].clone());
    }
    let reason = match status["comment"].as_str() {
        Some(comment) => comment.to_owned(),
        None => format!("Code {}", status["code"]),
    };
    tracing::warn!("OBS refused a request: {reason}");
    Err(ObsError::Refused(reason))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{TempDir, within_2s};
    use std::sync::{Arc, Mutex};
    use tokio::net::TcpListener;
    use tokio_tungstenite::tungstenite::protocol::{CloseFrame, frame::coding::CloseCode};

    const SALT: &str = "salt";
    const CHALLENGE: &str = "challenge";

    /// An OBS with the scenes Pause and Tisch. It speaks the protocol on a
    /// port of its own and wants the password "geheim".
    #[derive(Clone)]
    struct FakeObs {
        state: Arc<Mutex<(String, bool, bool)>>,
        disconnect: Arc<tokio::sync::Notify>,
    }

    impl FakeObs {
        async fn start() -> (Self, u16) {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let obs = Self {
                state: Arc::new(Mutex::new(("Pause".into(), false, false))),
                disconnect: Arc::default(),
            };
            let fake = obs.clone();
            tokio::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    fake.serve(stream).await;
                }
            });
            (obs, port)
        }

        async fn serve(&self, stream: TcpStream) {
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            let text =
                |op: u64, d: Value| Message::Text(json!({"op": op, "d": d}).to_string().into());
            let auth = json!({"challenge": CHALLENGE, "salt": SALT});
            ws.send(text(
                op::HELLO,
                json!({"rpcVersion": 1, "authentication": auth}),
            ))
            .await
            .unwrap();
            loop {
                let message = tokio::select! {
                    message = ws.next() => message,
                    () = self.disconnect.notified() => return,
                };
                let Some(Ok(Message::Text(message))) = message else {
                    return;
                };
                let message: Value = serde_json::from_str(&message).unwrap();
                let d = &message["d"];
                match message["op"].as_u64().unwrap() {
                    op::IDENTIFY => {
                        if d["authentication"] != authentication("geheim", SALT, CHALLENGE) {
                            let frame = CloseFrame {
                                code: CloseCode::from(CLOSE_AUTHENTICATION_FAILED),
                                reason: "Authentication failed.".into(),
                            };
                            ws.close(Some(frame)).await.unwrap();
                            continue;
                        }
                        let d = json!({"negotiatedRpcVersion": 1});
                        ws.send(text(op::IDENTIFIED, d)).await.unwrap();
                    }
                    op::BATCH => {
                        let results: Vec<_> = d["requests"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|r| self.handle(r))
                            .collect();
                        let d = json!({"requestId": d["requestId"], "results": results});
                        ws.send(text(op::BATCH_RESPONSE, d)).await.unwrap();
                    }
                    op::REQUEST => {
                        let response = self.handle(d);
                        let changed = response["requestStatus"]["result"] == true;
                        ws.send(text(op::RESPONSE, response)).await.unwrap();
                        if changed {
                            let d = json!({"eventType": "Changed", "eventIntent": 4});
                            ws.send(text(op::EVENT, d)).await.unwrap();
                        }
                    }
                    other => panic!("unexpected message type {other}"),
                }
            }
        }

        fn handle(&self, request: &Value) -> Value {
            let mut state = self.state.lock().unwrap();
            let refuse = |code: u32, comment: &str| Err((code, comment.to_owned()));
            let result = match request["requestType"].as_str().unwrap() {
                "GetSceneList" => Ok(json!({
                    "currentProgramSceneName": state.0,
                    "scenes": [
                        {"sceneIndex": 0, "sceneName": "Pause"},
                        {"sceneIndex": 1, "sceneName": "Tisch"},
                    ],
                })),
                "GetStreamStatus" => Ok(json!({"outputActive": state.1})),
                "GetRecordStatus" => Ok(json!({"outputActive": state.2})),
                "SetCurrentProgramScene" => match &request["requestData"]["sceneName"] {
                    Value::String(name) if name == "Pause" || name == "Tisch" => {
                        state.0 = name.clone();
                        Ok(Value::Null)
                    }
                    _ => refuse(600, "No source was found"),
                },
                "StartStream" if state.1 => refuse(500, "The output is already running"),
                name @ ("StartStream" | "StopStream") => {
                    state.1 = name == "StartStream";
                    Ok(Value::Null)
                }
                name @ ("StartRecord" | "StopRecord") => {
                    state.2 = name == "StartRecord";
                    Ok(Value::Null)
                }
                other => panic!("unexpected request {other}"),
            };
            let mut response = json!({
                "requestType": request["requestType"],
                "requestId": request["requestId"],
            });
            match result {
                Ok(data) => {
                    response["requestStatus"] = json!({"result": true, "code": 100});
                    if !data.is_null() {
                        response["responseData"] = data;
                    }
                }
                Err((code, comment)) => {
                    response["requestStatus"] =
                        json!({"result": false, "code": code, "comment": comment});
                }
            }
            response
        }
    }

    fn write_config(dir: &Path, port: u16, password: &str, enabled: bool) {
        let path = dir.join(CONFIG_FILE);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let config = json!({
            "alerts_enabled": false,
            "auth_required": true,
            "server_enabled": enabled,
            "server_password": password,
            "server_port": port,
        });
        std::fs::write(path, config.to_string()).unwrap();
    }

    fn connect_to(dir: &TempDir) -> (Obs, watch::Receiver<ObsStatus>) {
        let path = dir.path_buf();
        let obs = Obs::start_with(move || Some(path.clone()), Duration::from_millis(20));
        let status = obs.subscribe();
        (obs, status)
    }

    async fn wait_for(
        status: &mut watch::Receiver<ObsStatus>,
        wanted: impl Fn(&ObsState) -> bool,
    ) -> ObsState {
        let found = within_2s(
            status.wait_for(|s| matches!(s, ObsStatus::Connected(state) if wanted(state))),
        );
        match &*found.await.unwrap() {
            ObsStatus::Connected(state) => state.clone(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_authentication_string_of_the_protocol_documentation() {
        assert_eq!(
            authentication(
                "supersecretpassword",
                "lM1GncleQOaCu9lT1yeUZhFYnqhsLLP1G5lAGo3ixaI=",
                "+IxH4CnCiqpX1rM9scsNynZzbOe4KhDeYcTNS3PDaeY="
            ),
            "1Ct943GAT+6YQUUX47Ia/ncufilbe6+oD6lY+5kaCu4="
        );
    }

    #[tokio::test]
    async fn switches_scenes_and_outputs_and_follows_them() {
        let (_fake, port) = FakeObs::start().await;
        let dir = TempDir::new("obs");
        write_config(&dir, port, "geheim", true);
        let (obs, mut status) = connect_to(&dir);
        let state = wait_for(&mut status, |_| true).await;
        assert_eq!(state.scene, "Pause");
        assert_eq!(state.scenes, ["Tisch", "Pause"], "in OBS's order");
        assert!(!state.streaming && !state.recording);

        obs.set_scene("Tisch").await.unwrap();
        wait_for(&mut status, |s| s.scene == "Tisch").await;
        obs.set_streaming(true).await.unwrap();
        obs.set_recording(true).await.unwrap();
        wait_for(&mut status, |s| s.streaming && s.recording).await;
        assert_eq!(status.borrow().label(), "OBS: Tisch · Stream · Aufnahme");
        obs.set_streaming(false).await.unwrap();
        obs.set_recording(false).await.unwrap();
        wait_for(&mut status, |s| !s.streaming && !s.recording).await;
    }

    #[tokio::test]
    async fn a_refused_request_says_why() {
        let (_fake, port) = FakeObs::start().await;
        let dir = TempDir::new("obs");
        write_config(&dir, port, "geheim", true);
        let (obs, mut status) = connect_to(&dir);
        wait_for(&mut status, |_| true).await;
        assert_eq!(
            obs.set_scene("Finale").await,
            Err(ObsError::Refused("No source was found".into()))
        );
        obs.set_scene("Tisch").await.unwrap();
    }

    #[tokio::test]
    async fn connects_again_after_obs_restarts() {
        let (fake, port) = FakeObs::start().await;
        let dir = TempDir::new("obs");
        write_config(&dir, port, "geheim", true);
        let (obs, mut status) = connect_to(&dir);
        wait_for(&mut status, |_| true).await;

        fake.state.lock().unwrap().0 = "Tisch".into();
        fake.disconnect.notify_one();
        wait_for(&mut status, |s| s.scene == "Tisch").await;
        obs.set_scene("Pause").await.unwrap();
    }

    #[tokio::test]
    async fn says_why_there_is_no_connection_and_picks_up_the_fix() {
        let (_fake, port) = FakeObs::start().await;
        let dir = TempDir::new("obs");
        let (obs, mut status) = connect_to(&dir);
        assert_eq!(*status.borrow(), ObsStatus::Offline, "no config file");
        assert_eq!(obs.set_scene("Tisch").await, Err(ObsError::NotConnected));

        write_config(&dir, port, "geheim", false);
        within_2s(status.wait_for(|s| *s == ObsStatus::ServerDisabled))
            .await
            .unwrap();
        write_config(&dir, port, "falsch", true);
        within_2s(status.wait_for(|s| *s == ObsStatus::WrongPassword))
            .await
            .unwrap();
        write_config(&dir, port, "geheim", true);
        wait_for(&mut status, |_| true).await;
    }

    /// Against the OBS running on this computer; changes nothing in it.
    /// `cargo test real_obs -- --ignored --nocapture`
    #[tokio::test]
    #[ignore = "needs a running OBS"]
    async fn real_obs() {
        let obs = Obs::start(crate::services::backup::find_obs_dir);
        let mut status = obs.subscribe();
        let state = wait_for(&mut status, |_| true).await;
        println!("{state:?}");
        obs.set_scene(&state.scene).await.unwrap();
        assert!(matches!(
            obs.set_scene("no such scene, surely").await,
            Err(ObsError::Refused(_))
        ));
    }
}
