//! HTTPとWebSocketの入り口。

use std::{
    fs::File,
    io::{self, ErrorKind, Read, Write},
    sync::Arc,
    time::Duration,
};

use axum::{
    Router,
    body::Bytes,
    extract::{
        DefaultBodyLimit, FromRequestParts, Request, State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header, request::Parts},
    middleware::{Next, from_fn, map_response},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use common::request;
use futures_util::{SinkExt, StreamExt};
use rustix::fs::{Mode, OFlags, open};
use tokio::{
    sync::{broadcast::error::RecvError, watch},
    task::spawn_blocking,
    time::{Instant, interval, timeout},
};

use crate::{
    atx::{Atx, Button},
    audio::Audio,
    auth::{self, Auth, Login, Token},
    hid::{Hid, Operator},
    line::Line,
    media::{MAX_READ, Media},
    video::Video,
};

/// 映像プログラムの種類に続く番号。中身は電源とディスクのランプ。
const LEDS: u8 = 3;

/// __Host-が付いたCookieは、HTTPSで、このホスト自身だけが設定できる。
const COOKIE: &str = "__Host-session";

const FILES: [(&str, &str, &str); 5] = [
    (
        "/",
        "text/html; charset=utf-8",
        include_str!("../web/index.html"),
    ),
    ("/style.css", "text/css", include_str!("../web/style.css")),
    ("/app.js", "text/javascript", include_str!("../web/app.js")),
    (
        "/keys.js",
        "text/javascript",
        include_str!("../web/keys.js"),
    ),
    (
        "/player.js",
        "text/javascript",
        include_str!("../web/player.js"),
    ),
];

const HEADERS: [(HeaderName, &str); 4] = [
    (
        header::CONTENT_SECURITY_POLICY,
        "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; \
         img-src data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
    ),
    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    (header::REFERRER_POLICY, "no-referrer"),
    (header::CACHE_CONTROL, "no-store"),
];

pub struct App {
    pub auth: Auth,
    pub hid: Hid,
    pub atx: Option<Arc<Atx>>,
    pub video: Video,
    pub audio: Audio,
    pub media: Media,
    pub init: File,
}

impl App {
    /// 開発用のPCでは相手がいないので、失敗してもそのまま続ける。
    fn ask_init(&self, request: u8) {
        let _ = (&self.init).write_all(&[request]);
    }
}

pub fn router(app: Arc<App>) -> Router {
    let mut router = Router::new()
        .route("/login", get(check).post(log_in))
        .route("/logout", post(log_out))
        .route("/log", get(log))
        .route("/ws", get(connect))
        .route("/audio", get(listen))
        .route("/media", get(mount));
    for (path, kind, body) in FILES {
        router = router.route(
            path,
            get(move || async move { ([(header::CONTENT_TYPE, kind)], body) }),
        );
    }
    router
        .layer(DefaultBodyLimit::max(1024))
        .layer(from_fn(limit_time))
        .layer(map_response(|mut response: Response| async {
            for (name, value) in HEADERS {
                response
                    .headers_mut()
                    .insert(name, HeaderValue::from_static(value));
            }
            response
        }))
        .with_state(app)
}

/// 本文をゆっくり送り続けて、接続を占有させない。
async fn limit_time(request: Request, next: Next) -> Response {
    timeout(Duration::from_secs(30), next.run(request))
        .await
        .unwrap_or_else(|_| StatusCode::REQUEST_TIMEOUT.into_response())
}

/// ログイン済みであること。
struct Session(Token);

impl FromRequestParts<Arc<App>> for Session {
    type Rejection = StatusCode;

    async fn from_request_parts(parts: &mut Parts, app: &Arc<App>) -> Result<Self, StatusCode> {
        cookie(&parts.headers)
            .filter(|token| app.auth.valid(token))
            .map(Self)
            .ok_or(StatusCode::UNAUTHORIZED)
    }
}

fn cookie(headers: &HeaderMap) -> Option<Token> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split("; "))
        .find_map(|pair| auth::decode(pair.strip_prefix(COOKIE)?.strip_prefix('=')?))
}

/// ほかのサイトのページから送られたものではないこと。
struct SameOrigin;

impl<S: Sync> FromRequestParts<S> for SameOrigin {
    type Rejection = StatusCode;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, StatusCode> {
        let text = |name| parts.headers.get(name)?.to_str().ok();
        let origin = text(header::ORIGIN).and_then(|origin| origin.strip_prefix("https://"));
        if origin.is_some() && origin == text(header::HOST) {
            Ok(Self)
        } else {
            Err(StatusCode::FORBIDDEN)
        }
    }
}

async fn check(_: Session) -> StatusCode {
    StatusCode::NO_CONTENT
}

async fn log_in(_: SameOrigin, State(app): State<Arc<App>>, password: String) -> Response {
    let token = match app.auth.log_in(password).await {
        Ok(Login::Accepted(token)) => token,
        Ok(Login::Refused) => {
            println!("server: パスワードが違う");
            return StatusCode::UNAUTHORIZED.into_response();
        }
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    println!("server: ログインした");
    app.ask_init(request::LOGGED_IN);
    let cookie = format!(
        "{COOKIE}={}; Path=/; Secure; HttpOnly; SameSite=Strict",
        auth::encode(&token)
    );
    (StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response()
}

async fn log_out(
    _: SameOrigin,
    Session(token): Session,
    State(app): State<Arc<App>>,
) -> StatusCode {
    app.auth.log_out(&token);
    StatusCode::NO_CONTENT
}

/// カーネルと各プログラムのログ。
async fn log(_: Session) -> Result<String, StatusCode> {
    spawn_blocking(read_log)
        .await
        .ok()
        .and_then(Result::ok)
        .ok_or(StatusCode::INTERNAL_SERVER_ERROR)
}

fn read_log() -> io::Result<String> {
    let mut device = File::from(open(
        "/dev/kmsg",
        OFlags::RDONLY | OFlags::NONBLOCK,
        Mode::empty(),
    )?);
    let mut log = String::new();
    let mut buffer = [0; 8192];
    loop {
        // 1回の読み取りで「優先度,番号,マイクロ秒,...;本文」が1件返る
        let length = match device.read(&mut buffer) {
            Ok(length) => length,
            Err(error) if error.kind() == ErrorKind::WouldBlock => return Ok(log),
            Err(error) if error.kind() == ErrorKind::BrokenPipe => continue, // 上書きされた分
            Err(error) => return Err(error),
        };
        let record = String::from_utf8_lossy(&buffer[..length]);
        let Some((prefix, text)) = record.split_once(';') else {
            continue;
        };
        let time: f64 = prefix
            .split(',')
            .nth(2)
            .and_then(|time| time.parse().ok())
            .unwrap_or(0.0);
        let text = text.lines().next().unwrap_or_default();
        log += &format!("[{:12.6}] {text}\n", time / 1e6);
    }
}

async fn connect(
    _: SameOrigin,
    Session(token): Session,
    State(app): State<Arc<App>>,
    upgrade: WebSocketUpgrade,
) -> Response {
    upgrade
        .max_message_size(1024)
        .on_upgrade(move |socket| async move { serve(socket, &app, &token).await })
}

async fn serve(socket: WebSocket, app: &Arc<App>, token: &Token) {
    let (mut sender, mut receiver) = socket.split();
    let mut viewer = app.video.watch();
    // 回線の遅れを測るために、1件ごとに、送った時刻を入れたPingを続ける。ブラウザーは同じ中身を返す
    let start = Instant::now();
    let now = || start.elapsed().as_millis() as u32;
    let (arrived, mut arrivals) = watch::channel(0);

    let send = async {
        let mut tick = interval(Duration::from_secs(1));
        let mut line = Line::new();
        loop {
            let ready = line.is_ready();
            let message = tokio::select! {
                packet = viewer.next(), if ready => Some(packet),
                _ = arrivals.changed() => {
                    line.arrived(*arrivals.borrow(), now());
                    continue;
                }
                _ = tick.tick() => {
                    if !app.auth.valid(token) {
                        return Ok::<_, axum::Error>(());
                    }
                    if !ready {
                        continue;
                    }
                    let leds = app.atx.as_ref().and_then(|atx| atx.leds().ok());
                    leds.map(|[power, disk]| vec![LEDS, power.into(), disk.into()].into())
                }
            };
            if let Some(message) = message {
                sender.send(Message::Binary(message)).await?;
            }
            let sent = now();
            line.sent(sent);
            let time = Bytes::copy_from_slice(&sent.to_le_bytes());
            sender.send(Message::Ping(time)).await?;
        }
    };

    let receive = async {
        let mut operator = Operator::new(&app.hid);
        let mut silence = 0;
        while silence < 6 {
            match timeout(Duration::from_secs(5), receiver.next()).await {
                Ok(Some(Ok(message))) if app.auth.valid(token) => {
                    silence = 0;
                    match message {
                        Message::Binary(message) => operate(app, &mut operator, &message),
                        Message::Pong(time) => {
                            if let Ok(time) = time[..].try_into() {
                                arrived.send_replace(u32::from_le_bytes(time));
                            }
                        }
                        _ => {}
                    }
                }
                Ok(_) => return,
                // ブラウザーはPingに必ず答える。答えがなければ回線が切れたとみて、押したままのキーを離す
                Err(_) => {
                    silence += 1;
                    operator.release();
                }
            }
        }
    };

    tokio::select! {
        _ = send => {}
        () = receive => {}
    }
}

/// 音声を送る。映像と互いに待たせないように、別の接続にする。
async fn listen(
    _: SameOrigin,
    Session(token): Session,
    State(app): State<Arc<App>>,
    upgrade: WebSocketUpgrade,
) -> Response {
    upgrade.on_upgrade(move |mut socket| async move {
        let mut sounds = app.audio.subscribe();
        let mut tick = interval(Duration::from_secs(1));
        while app.auth.valid(&token) {
            let message = tokio::select! {
                sound = sounds.recv() => match sound {
                    Ok(sound) => Message::Binary(sound),
                    Err(RecvError::Lagged(_)) => continue,
                    Err(RecvError::Closed) => return,
                },
                // 無音の間は何も届かないので、切れていないことを空の1件で伝える
                _ = tick.tick() => Message::Binary(Bytes::new()),
                // ブラウザーからは何も送らない。届くのは切断だけ
                _ = socket.recv() => return,
            };
            let sent = timeout(Duration::from_secs(5), socket.send(message)).await;
            if !matches!(sent, Ok(Ok(()))) {
                return;
            }
        }
    })
}

/// ブラウザーが持つディスクイメージを、接続が続く間だけPCに見せる。
async fn mount(
    _: SameOrigin,
    Session(token): Session,
    State(app): State<Arc<App>>,
    upgrade: WebSocketUpgrade,
) -> Response {
    let Some(turn) = app.media.reserve() else {
        return StatusCode::CONFLICT.into_response();
    };
    upgrade
        .max_message_size(MAX_READ)
        .on_upgrade(move |socket| async move {
            let _turn = turn;
            if let Err(error) = app.media.serve(socket, || app.auth.valid(&token)).await {
                println!("server: ドライブ: {error:#}");
            }
        })
}

/// ブラウザーからの1件。先頭の1バイトが種類を表す。
fn operate(app: &Arc<App>, operator: &mut Operator, message: &[u8]) {
    match *message {
        [0, key, down] => operator.key(key, down != 0),
        [1, buttons, x0, x1, y0, y1, wheel] => {
            operator.pointer([buttons, x0, x1, y0, y1, wheel]);
        }
        [4, buttons, x, y, wheel] => operator.motion([buttons, x, y, wheel]),
        [2, button @ 0..=2] => {
            let button = [Button::Power, Button::PowerLong, Button::Reset][usize::from(button)];
            press(app, button);
        }
        [3, request @ (request::RESTART | request::STOCK)] => app.ask_init(request),
        [5] => app.video.request_key(),
        [6, time] => app.video.pause(Duration::from_millis(20) * time.into()),
        _ => {}
    }
}

/// 途中で接続が切れてもボタンを離すように、接続とは別のタスクで押す。
fn press(app: &Arc<App>, button: Button) {
    let Some(atx) = app.atx.clone() else { return };
    println!("server: {button:?}ボタンを押す");
    tokio::spawn(async move {
        if let Err(error) = atx.press(button).await {
            println!("server: ボタン: {error:#}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        pairs
            .iter()
            .map(|(name, value)| {
                (
                    HeaderName::from_static(name),
                    HeaderValue::from_static(value),
                )
            })
            .collect()
    }

    async fn same_origin(pairs: &[(&'static str, &'static str)]) -> bool {
        let (mut parts, ()) = axum::http::Request::new(()).into_parts();
        parts.headers = headers(pairs);
        SameOrigin::from_request_parts(&mut parts, &())
            .await
            .is_ok()
    }

    #[tokio::test]
    async fn accepts_only_its_own_origin() {
        assert!(same_origin(&[("origin", "https://kvm"), ("host", "kvm")]).await);
        assert!(!same_origin(&[("origin", "https://evil"), ("host", "kvm")]).await);
        assert!(!same_origin(&[("origin", "http://kvm"), ("host", "kvm")]).await);
        assert!(!same_origin(&[("origin", "null"), ("host", "kvm")]).await);
        assert!(!same_origin(&[("host", "kvm")]).await);
        assert!(!same_origin(&[]).await);
    }

    #[test]
    fn finds_the_session_cookie() {
        let token = "ab".repeat(32);
        let value = format!("other=1; {COOKIE}={token}").leak();
        assert_eq!(cookie(&headers(&[("cookie", value)])), Some([0xab; 32]));
        assert_eq!(cookie(&headers(&[("cookie", "__Host-session=ab")])), None);
        assert_eq!(cookie(&headers(&[])), None);
    }
}
