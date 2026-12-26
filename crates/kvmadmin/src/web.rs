//! HTTPの入り口。

use std::{
    collections::HashMap,
    fs, io,
    net::IpAddr,
    path::Path as FilePath,
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::{Context, Result, bail};
use axum::{
    Extension, Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Request, State},
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header},
    middleware::{Next, from_fn, from_fn_with_state, map_response},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::{OffsetDateTime, serde::rfc3339};
use tokio::{sync::Semaphore, task::JoinHandle, time::timeout};

use crate::{
    auth::{self, Auth, SESSION_TIME, Token},
    check::{self, Status},
    discover, input,
    store::{Data, Device, Source, Store, User, lock},
};

const HEADERS: [(HeaderName, &str); 3] = [
    (
        // Ant Designは、スタイルを実行中に作る
        header::CONTENT_SECURITY_POLICY,
        "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
         connect-src 'self'; img-src 'self'; base-uri 'none'; form-action 'none'; \
         frame-ancestors 'none'",
    ),
    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    (header::REFERRER_POLICY, "no-referrer"),
];

pub struct App {
    pub store: Arc<Store>,
    pub auth: Auth,
    pub statuses: Mutex<HashMap<IpAddr, Status>>,
    /// 同時に確かめる数の枠
    pub checks: Semaphore,
    /// HTTPSで動いているか
    pub secure: bool,
}

/// 断る理由。ページが、この言葉を利用者の言語の文にする。
#[derive(Debug, PartialEq)]
pub struct Refusal(StatusCode, &'static str);

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

impl From<io::Error> for Refusal {
    fn from(error: io::Error) -> Self {
        println!("<3>保存できない: {error}");
        Self(StatusCode::INTERNAL_SERVER_ERROR, "storage")
    }
}

impl From<anyhow::Error> for Refusal {
    fn from(error: anyhow::Error) -> Self {
        println!("<3>{error:#}");
        Self(StatusCode::INTERNAL_SERVER_ERROR, "internal")
    }
}

const fn invalid(field: &'static str) -> Refusal {
    Refusal(StatusCode::BAD_REQUEST, field)
}

const GONE: Refusal = Refusal(StatusCode::NOT_FOUND, "gone");

pub type File = (String, &'static str, Bytes);

/// ページのファイル。gzipで圧縮したものを、起動するときに全部読む。
pub fn files(directory: &FilePath) -> Result<Vec<File>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(directory).with_context(|| directory.display().to_string())? {
        let path = entry?.path();
        let name = path
            .file_stem()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        let kind = match name.rsplit('.').next() {
            Some("html") => "text/html; charset=utf-8",
            Some("js") => "text/javascript",
            Some("css") => "text/css",
            Some("svg") => "image/svg+xml",
            _ => bail!("{}: 種類がわからない", path.display()),
        };
        let route = if name == "index.html" {
            "/".into()
        } else {
            format!("/{name}")
        };
        files.push((route, kind, fs::read(&path)?.into()));
    }
    Ok(files)
}

pub fn router(app: Arc<App>, files: Vec<File>) -> Router {
    let mut router = Router::new()
        .route("/api/logout", post(log_out))
        .route("/api/devices", get(devices).post(add_device))
        .route("/api/devices/{id}", put(edit_device).delete(delete_device))
        .route("/api/check", post(check_devices))
        .route("/api/discover", post(discover_devices))
        .route("/api/users", get(users).post(add_user))
        .route("/api/users/{id}", put(edit_user).delete(delete_user))
        // ここより上は、ログインしてからでなければ使えない
        .route_layer(from_fn_with_state(app.clone(), require_session))
        .route("/api/session", get(session))
        .route("/api/login", post(log_in));
    for (path, kind, body) in files {
        // 名前に中身のハッシュが入るので、名前が同じなら中身も同じ
        let cache = if path == "/" {
            "no-cache"
        } else {
            "max-age=31536000, immutable"
        };
        let headers = [
            (header::CONTENT_TYPE, kind),
            (header::CONTENT_ENCODING, "gzip"),
            (header::CACHE_CONTROL, cache),
        ];
        router = router.route(&path, get(move || async move { (headers, body) }));
    }
    router
        .layer(DefaultBodyLimit::max(4096))
        .layer(from_fn(limit_time))
        .layer(from_fn_with_state(app.clone(), require_same_origin))
        .layer(map_response(|mut response: Response| async {
            let headers = response.headers_mut();
            for (name, value) in HEADERS {
                headers.insert(name, HeaderValue::from_static(value));
            }
            headers
                .entry(header::CACHE_CONTROL)
                .or_insert(HeaderValue::from_static("no-store"));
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

/// 変更する要求は、このページから送られたものだけを通す。
async fn require_same_origin(
    State(app): State<Arc<App>>,
    request: Request,
    next: Next,
) -> Response {
    let headers = request.headers();
    if request.method().is_safe() || is_same_origin(headers, app.secure) {
        return next.run(request).await;
    }
    let [origin, host] = [header::ORIGIN, header::HOST].map(|name| {
        let value = headers.get(name).map_or(&[][..], HeaderValue::as_bytes);
        value.escape_ascii()
    });
    println!("<4>Originが{origin}、Hostが{host}の要求を断った");
    Refusal(StatusCode::FORBIDDEN, "origin").into_response()
}

fn is_same_origin(headers: &HeaderMap, secure: bool) -> bool {
    let origin = headers
        .get(header::ORIGIN)
        .and_then(|origin| origin.to_str().ok());
    let host = origin.and_then(|origin| {
        origin
            .strip_prefix("https://")
            .or_else(|| origin.strip_prefix("http://").filter(|_| !secure))
    });
    host.is_some_and(|host| headers.get(header::HOST).is_some_and(|value| value == host))
}

#[derive(Clone)]
struct Session {
    token: Token,
    user: u32,
}

async fn require_session(
    State(app): State<Arc<App>>,
    mut request: Request,
    next: Next,
) -> Response {
    let Some(session) = find_session(&app, request.headers()) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    request.extensions_mut().insert(session);
    next.run(request).await
}

fn find_session(app: &App, headers: &HeaderMap) -> Option<Session> {
    let name = cookie_name(app.secure);
    let token = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split("; "))
        .find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))?;
    let (user, password) = app.auth.login(token)?;
    // 保存と同時に効くように、消した利用者や変える前のパスワードのログインかは、毎回見比べる
    let is_valid = app.store.data().users.get(&user)?.password == password;
    is_valid.then_some(Session {
        token: token.into(),
        user,
    })
}

/// __Host-が付いたCookieは、HTTPSで、このホスト自身だけが設定できる。
fn cookie_name(secure: bool) -> &'static str {
    if secure {
        "__Host-kvmadmin"
    } else {
        "kvmadmin"
    }
}

async fn session(State(app): State<Arc<App>>, headers: HeaderMap) -> Json<Value> {
    let data = app.store.data();
    let user = find_session(&app, &headers).and_then(|session| {
        let name = &data.users.get(&session.user)?.name;
        Some(json!({ "id": session.user, "name": name }))
    });
    Json(json!({ "first": data.users.is_empty(), "user": user }))
}

#[derive(Deserialize)]
struct Login {
    name: String,
    password: String,
    new_password: Option<String>,
}

const WRONG: Refusal = Refusal(StatusCode::UNAUTHORIZED, "login");

async fn log_in(
    State(app): State<Arc<App>>,
    Extension(client): Extension<IpAddr>,
    Json(login): Json<Login>,
) -> Result<Response, Refusal> {
    if let Err(wait) = app.auth.attempt(client) {
        let seconds = (wait.as_secs() + 1).to_string();
        let refusal = Refusal(StatusCode::TOO_MANY_REQUESTS, "wait");
        return Ok(([(header::RETRY_AFTER, seconds)], refusal).into_response());
    }
    let login = check_password(&app, client, login)
        .await
        .inspect_err(|refusal| {
            if *refusal == WRONG {
                println!("{client}: 名前かパスワードが違う");
            }
        })?;
    println!("{client}: ログインした");

    let token = app.auth.log_in(login)?;
    let name = cookie_name(app.secure);
    let secure = if app.secure { "; Secure" } else { "" };
    let age = SESSION_TIME.as_secs();
    let cookie =
        format!("{name}={token}; Path=/; Max-Age={age}; HttpOnly; SameSite=Strict{secure}");
    Ok((StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response())
}

async fn check_password(
    app: &Arc<App>,
    client: IpAddr,
    login: Login,
) -> Result<auth::Login, Refusal> {
    // スマホの入力の補助は、名前の後ろに空白を付けることがある
    let name = login.name.trim().to_owned();
    let data = app.store.data();
    if !data.users.is_empty() {
        let user = data.users.iter().find(|(_, user)| user.name == name);
        let expected = user.map(|(_, user)| user.password.clone());
        let accepted = app.auth.verify(login.password, expected).await?;
        let (id, user) = user.filter(|_| accepted).ok_or(WRONG)?;
        app.auth.succeeded(client);
        return Ok((*id, user.password.clone()));
    }

    // 最初の1人。公式と同じ初期のパスワードは、自分のパスワードを決めるときの1回だけ使える
    if name != "admin" || login.password != "admin" {
        return Err(WRONG);
    }
    app.auth.succeeded(client);
    let password = login
        .new_password
        .ok_or(Refusal(StatusCode::CONFLICT, "new_password"))?;
    let password = hash_new(app, password).await?;
    app.store
        .update(move |data| {
            if !data.users.is_empty() {
                return Err(WRONG);
            }
            let id = data.add_user(User {
                name,
                password: password.clone(),
                phone: String::new(),
                email: String::new(),
                created: check::now(),
            });
            Ok((id, password))
        })
        .await
}

async fn hash_new(app: &App, password: String) -> Result<String, Refusal> {
    if password.chars().count() < 8 {
        return Err(invalid("password"));
    }
    Ok(app.auth.hash(password).await?)
}

async fn log_out(
    State(app): State<Arc<App>>,
    Extension(session): Extension<Session>,
) -> StatusCode {
    app.auth.log_out(&session.token);
    StatusCode::NO_CONTENT
}

#[derive(Serialize)]
struct DeviceRow {
    id: u32,
    #[serde(flatten)]
    device: Device,
    status: &'static str,
    scheme: &'static str,
}

async fn devices(State(app): State<Arc<App>>) -> Json<Vec<DeviceRow>> {
    let data = app.store.data();
    let statuses = lock(&app.statuses);
    let row = |(id, device): (&u32, &Device)| {
        let mut device = device.clone();
        let found = statuses.get(&device.address);
        let own = found.filter(|status| status.is_of(&device));
        device.last_seen = own.and_then(|own| own.last_seen).or(device.last_seen);
        let scheme = found.and_then(|status| status.scheme);
        DeviceRow {
            id: *id,
            device,
            status: match scheme {
                _ if found.is_none() => "checking",
                None => "offline",
                Some(_) if own.is_none() => "taken",
                Some(_) => "online",
            },
            scheme: scheme.unwrap_or("http"),
        }
    };
    Json(data.devices.iter().map(row).collect())
}

#[derive(Deserialize)]
struct DeviceForm {
    address: String,
    name: String,
    mac: String,
    remark: String,
}

impl DeviceForm {
    fn check(&self) -> Result<Device, Refusal> {
        Ok(Device {
            address: input::address(&self.address).ok_or(invalid("address"))?,
            name: input::host_name(&self.name).ok_or(invalid("name"))?,
            mac: input::mac(&self.mac).ok_or(invalid("mac"))?,
            remark: input::text(&self.remark, 200).ok_or(invalid("text"))?,
            source: Source::Manual,
            last_seen: None,
        })
    }
}

async fn add_device(
    State(app): State<Arc<App>>,
    Json(form): Json<DeviceForm>,
) -> Result<StatusCode, Refusal> {
    let device = form.check()?;
    let address = device.address;
    app.store
        .update(move |data| {
            require_free_address(data, address)?;
            data.add_device(device);
            Ok::<_, Refusal>(())
        })
        .await?;
    check_in_background(app, vec![address]);
    Ok(StatusCode::NO_CONTENT)
}

async fn edit_device(
    State(app): State<Arc<App>>,
    Path(id): Path<u32>,
    Json(form): Json<DeviceForm>,
) -> Result<StatusCode, Refusal> {
    let new = form.check()?;
    let address = new.address;
    app.store
        .update(move |data| {
            // アドレスを別の機器に取られた行も、ほかの欄は直せるようにする
            if data.devices.get(&id).ok_or(GONE)?.address != address {
                require_free_address(data, address)?;
            }
            let device = data.devices.get_mut(&id).ok_or(GONE)?;
            *device = Device {
                source: device.source,
                last_seen: device.last_seen,
                ..new
            };
            Ok::<_, Refusal>(())
        })
        .await?;
    check_in_background(app, vec![address]);
    Ok(StatusCode::NO_CONTENT)
}

fn require_free_address(data: &Data, address: IpAddr) -> Result<(), Refusal> {
    if data.addresses().contains(&address) {
        return Err(Refusal(StatusCode::CONFLICT, "address_taken"));
    }
    Ok(())
}

async fn delete_device(
    State(app): State<Arc<App>>,
    Path(id): Path<u32>,
) -> Result<StatusCode, Refusal> {
    app.store
        .update(move |data| data.devices.remove(&id).map(|_| ()).ok_or(GONE))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

fn check_in_background(app: Arc<App>, addresses: Vec<IpAddr>) -> JoinHandle<()> {
    tokio::spawn(async move { check::check(&app, addresses).await })
}

/// オフラインの機器が多いと時間がかかるので、残りは返事をした後に続ける。
async fn wait_for_check(app: Arc<App>, addresses: Vec<IpAddr>) {
    let checks = check_in_background(app, addresses);
    let _ = timeout(Duration::from_secs(10), checks).await;
}

async fn check_devices(State(app): State<Arc<App>>) -> StatusCode {
    let addresses = app.store.data().addresses();
    wait_for_check(app, addresses).await;
    StatusCode::NO_CONTENT
}

async fn discover_devices(State(app): State<Arc<App>>) -> Result<Json<Value>, Refusal> {
    let found = discover::discover().await.context("LANを調べられない")?;
    let count = found.len();
    let addresses = found.iter().map(|found| found.address).collect();
    let added = app
        .store
        .update(move |data| Ok::<_, Refusal>(discover::merge(data, found)))
        .await?;
    // アドレスを入れ替えた行に、前の機器の状態を見せない
    wait_for_check(app, addresses).await;
    Ok(Json(json!({ "found": count, "added": added })))
}

#[derive(Serialize)]
struct UserRow {
    id: u32,
    name: String,
    phone: String,
    email: String,
    #[serde(with = "rfc3339")]
    created: OffsetDateTime,
}

async fn users(State(app): State<Arc<App>>) -> Json<Vec<UserRow>> {
    let data = app.store.data();
    let row = |(id, user): (&u32, &User)| UserRow {
        id: *id,
        name: user.name.clone(),
        phone: user.phone.clone(),
        email: user.email.clone(),
        created: user.created,
    };
    Json(data.users.iter().map(row).collect())
}

#[derive(Deserialize)]
struct UserForm {
    name: String,
    /// 直すときは、空なら今のままにする
    password: String,
    phone: String,
    email: String,
}

impl UserForm {
    fn check(&self) -> Result<User, Refusal> {
        let name = input::text(&self.name, 64).filter(|name| !name.is_empty());
        Ok(User {
            name: name.ok_or(invalid("user"))?,
            password: String::new(),
            phone: input::text(&self.phone, 100).ok_or(invalid("text"))?,
            email: input::text(&self.email, 100).ok_or(invalid("text"))?,
            created: check::now(),
        })
    }
}

async fn add_user(
    State(app): State<Arc<App>>,
    Json(form): Json<UserForm>,
) -> Result<StatusCode, Refusal> {
    let mut user = form.check()?;
    user.password = hash_new(&app, form.password).await?;
    app.store
        .update(move |data| {
            require_free_name(data, &user.name, None)?;
            data.add_user(user);
            Ok::<_, Refusal>(())
        })
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn edit_user(
    State(app): State<Arc<App>>,
    Extension(session): Extension<Session>,
    Path(id): Path<u32>,
    Json(form): Json<UserForm>,
) -> Result<StatusCode, Refusal> {
    let mut new = form.check()?;
    if !form.password.is_empty() {
        new.password = hash_new(&app, form.password).await?;
    }
    let password = app
        .store
        .update(move |data| {
            require_free_name(data, &new.name, Some(id))?;
            let user = data.users.get_mut(&id).ok_or(GONE)?;
            if new.password.is_empty() {
                new.password.clone_from(&user.password);
            }
            *user = User {
                created: user.created,
                ..new
            };
            Ok::<_, Refusal>(user.password.clone())
        })
        .await?;
    if id == session.user {
        app.auth.renew(&session.token, password);
    }
    Ok(StatusCode::NO_CONTENT)
}

fn require_free_name(data: &Data, name: &str, own: Option<u32>) -> Result<(), Refusal> {
    let taken = |(id, user): (&u32, &User)| user.name == name && Some(*id) != own;
    if data.users.iter().any(taken) {
        return Err(Refusal(StatusCode::CONFLICT, "user_taken"));
    }
    Ok(())
}

async fn delete_user(
    State(app): State<Arc<App>>,
    Path(id): Path<u32>,
) -> Result<StatusCode, Refusal> {
    app.store
        .update(move |data| {
            data.users.remove(&id).ok_or(GONE)?;
            // 1人もいなくなると、初期のパスワードがまた使えてしまう
            if data.users.is_empty() {
                return Err(Refusal(StatusCode::CONFLICT, "last_user"));
            }
            Ok(())
        })
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use axum::{
        body::{Body, to_bytes},
        http::Method,
    };
    use tower::ServiceExt;

    use super::*;
    use crate::store::tests::Directory;

    /// ブラウザーの代わり。
    #[derive(Clone)]
    struct Client {
        app: Arc<App>,
        router: Router,
        origin: &'static str,
        cookie: String,
    }

    impl Client {
        fn new(directory: &Directory, secure: bool) -> Self {
            let app = Arc::new(App {
                store: Arc::new(Store::open(directory.to_path_buf()).unwrap()),
                auth: Auth::default(),
                statuses: Mutex::default(),
                // 枠がないので、テストからLANにつなぎに行かない
                checks: Semaphore::new(0),
                secure,
            });
            let page = ("/".into(), "text/html", Bytes::from_static(b"page"));
            let script = ("/a.js".into(), "text/javascript", Bytes::new());
            Self {
                router: router(app.clone(), vec![page, script]),
                app,
                origin: if secure {
                    "https://kvm:8999"
                } else {
                    "http://kvm:8999"
                },
                cookie: String::new(),
            }
        }

        /// 最初のログインを済ませたもの。
        async fn admin(directory: &Directory) -> Self {
            let mut client = Self::new(directory, true);
            let login =
                json!({ "name": "admin", "password": "admin", "new_password": "password1" });
            assert_eq!(client.log_in(login).await, (204, Value::Null));
            client
        }

        async fn request(&self, method: Method, path: &str, body: Value) -> Response {
            let request = Request::builder()
                .method(method)
                .uri(path)
                .header(header::HOST, "kvm:8999")
                .header(header::ORIGIN, self.origin)
                .header(header::COOKIE, &self.cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .unwrap();
            let client: IpAddr = "192.0.2.99".parse().unwrap();
            let router = self.router.clone().layer(Extension(client));
            router.oneshot(request).await.unwrap()
        }

        async fn send(&self, method: Method, path: &str, body: Value) -> (u16, Value) {
            let response = self.request(method, path, body).await;
            let status = response.status().as_u16();
            let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
            (status, serde_json::from_slice(&body).unwrap_or_default())
        }

        async fn get(&self, path: &str) -> Value {
            let (status, body) = self.send(Method::GET, path, Value::Null).await;
            assert_eq!(status, 200, "{path}");
            body
        }

        async fn post(&self, path: &str, body: Value) -> (u16, Value) {
            self.send(Method::POST, path, body).await
        }

        async fn log_in(&mut self, body: Value) -> (u16, Value) {
            let response = self.request(Method::POST, "/api/login", body).await;
            let status = response.status().as_u16();
            if let Some(cookie) = response.headers().get(header::SET_COOKIE) {
                self.cookie = cookie.to_str().unwrap().split(';').next().unwrap().into();
            }
            let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
            (status, serde_json::from_slice(&body).unwrap_or_default())
        }

        /// ログインしている人の名前。
        async fn user(&self) -> Value {
            self.get("/api/session").await["user"]["name"].take()
        }
    }

    fn login(name: &str, password: &str) -> Value {
        json!({ "name": name, "password": password })
    }

    fn device(address: &str) -> Value {
        json!({ "address": address, "name": "", "mac": "", "remark": "" })
    }

    fn user(name: &str, password: &str) -> Value {
        json!({ "name": name, "password": password, "phone": "", "email": "" })
    }

    fn error(status: u16, reason: &str) -> (u16, Value) {
        (status, json!({ "error": reason }))
    }

    const DONE: (u16, Value) = (204, Value::Null);

    #[tokio::test]
    async fn asks_for_a_password_at_the_first_login() {
        let directory = Directory::new();
        let mut client = Client::new(&directory, true);
        let session = client.get("/api/session").await;
        assert_eq!(session, json!({ "first": true, "user": null }));

        assert_eq!(
            client.log_in(login("admin", "x")).await,
            error(401, "login")
        );
        assert_eq!(
            client.log_in(login("root", "admin")).await,
            error(401, "login")
        );
        assert_eq!(
            client.log_in(login("admin", "admin")).await,
            error(409, "new_password")
        );
        let mut first = login("admin ", "admin");
        first["new_password"] = "admin".into();
        assert_eq!(client.log_in(first.clone()).await, error(400, "password"));
        assert_eq!(client.cookie, "");

        first["new_password"] = "password1".into();
        let response = client
            .request(Method::POST, "/api/login", first.clone())
            .await;
        let cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
        let (value, attributes) = cookie.split_once(';').unwrap();
        assert!(value.starts_with("__Host-kvmadmin=") && value.len() == 16 + 64);
        assert_eq!(
            attributes,
            " Path=/; Max-Age=2678400; HttpOnly; SameSite=Strict; Secure"
        );

        // 初期のパスワードは、もう使えない
        assert_eq!(client.log_in(first).await, error(401, "login"));
        assert_eq!(
            client.log_in(login("admin", "admin")).await,
            error(401, "login")
        );
        assert_eq!(client.log_in(login(" admin ", "password1")).await, DONE);
        assert_eq!(client.user().await, "admin");

        // 起動し直しても、パスワードは残り、ログインは終わる
        let mut restarted = Client::new(&directory, true);
        restarted.cookie.clone_from(&client.cookie);
        let session = restarted.get("/api/session").await;
        assert_eq!(session, json!({ "first": false, "user": null }));
        assert_eq!(restarted.log_in(login("admin", "password1")).await, DONE);

        assert_eq!(client.post("/api/logout", Value::Null).await, DONE);
        assert_eq!(client.user().await, Value::Null);
    }

    #[tokio::test]
    async fn uses_a_plain_cookie_without_tls() {
        let directory = Directory::new();
        Client::admin(&directory).await;
        let mut client = Client::new(&directory, false);
        let response = client
            .request(Method::POST, "/api/login", login("admin", "password1"))
            .await;
        let cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
        assert!(
            cookie.starts_with("kvmadmin=") && !cookie.contains("Secure"),
            "{cookie}"
        );
        assert_eq!(client.log_in(login("admin", "password1")).await, DONE);
        assert_eq!(client.user().await, "admin");
    }

    const PRIVATE: [(Method, &str); 11] = [
        (Method::POST, "/api/logout"),
        (Method::GET, "/api/devices"),
        (Method::POST, "/api/devices"),
        (Method::PUT, "/api/devices/1"),
        (Method::DELETE, "/api/devices/1"),
        (Method::POST, "/api/check"),
        (Method::POST, "/api/discover"),
        (Method::GET, "/api/users"),
        (Method::POST, "/api/users"),
        (Method::PUT, "/api/users/1"),
        (Method::DELETE, "/api/users/1"),
    ];

    #[tokio::test]
    async fn requires_a_login() {
        let directory = Directory::new();
        let mut client = Client::admin(&directory).await;
        client.cookie = format!("__Host-kvmadmin={}", "0".repeat(64));
        for (method, path) in PRIVATE {
            let (status, _) = client.send(method.clone(), path, Value::Null).await;
            assert_eq!(status, 401, "{method} {path}");
        }
    }

    #[tokio::test]
    async fn refuses_other_origins() {
        let directory = Directory::new();
        let mut client = Client::admin(&directory).await;
        for origin in ["https://evil", "https://kvm", "http://kvm:8999", "null", ""] {
            client.origin = origin;
            for (method, path) in [(Method::POST, "/api/login")].into_iter().chain(PRIVATE) {
                if method != Method::GET {
                    let answer = client.send(method.clone(), path, Value::Null).await;
                    assert_eq!(answer, error(403, "origin"), "{origin} {method} {path}");
                }
            }
        }
        let mut headers = HeaderMap::new();
        assert!(!is_same_origin(&headers, true));
        headers.insert(header::HOST, HeaderValue::from_static("kvm"));
        assert!(!is_same_origin(&headers, true));
        headers.insert(header::ORIGIN, HeaderValue::from_static("http://kvm"));
        assert!(!is_same_origin(&headers, true));
        assert!(is_same_origin(&headers, false));
        headers.insert(header::ORIGIN, HeaderValue::from_static("https://kvm"));
        assert!(is_same_origin(&headers, true));
        assert!(is_same_origin(&headers, false));
    }

    #[tokio::test]
    async fn makes_guessing_slow() {
        let directory = Directory::new();
        let mut client = Client::admin(&directory).await;
        let guesses: Vec<_> = (0..20)
            .map(|_| {
                let client = client.clone();
                tokio::spawn(
                    async move { client.post("/api/login", login("admin", "wrong")).await },
                )
            })
            .collect();
        let mut answers = Vec::new();
        for guess in guesses {
            answers.push(guess.await.unwrap().0);
        }
        assert_eq!(answers.iter().filter(|status| **status == 401).count(), 5);
        assert_eq!(answers.iter().filter(|status| **status == 429).count(), 15);
        let response = client
            .request(Method::POST, "/api/login", login("admin", "password1"))
            .await;
        assert_eq!(response.status(), 429);
        let wait = response.headers()[header::RETRY_AFTER].to_str().unwrap();
        assert!(
            (200..=300).contains(&wait.parse::<u32>().unwrap()),
            "{wait}"
        );
        assert_eq!(
            client.log_in(login("admin", "password1")).await,
            error(429, "wait")
        );
        // ログイン済みの人には影響しない
        assert_eq!(client.user().await, "admin");
    }

    #[tokio::test]
    async fn manages_devices() {
        let directory = Directory::new();
        let client = Client::admin(&directory).await;
        assert_eq!(client.get("/api/devices").await, json!([]));

        let mut form = device("::ffff:192.0.2.1");
        form["name"] = "KVM-1a2b.local".into();
        form["mac"] = "02-00-5E-00-53-01".into();
        form["remark"] = " 棚1 <b> ".into();
        assert_eq!(client.post("/api/devices", form.clone()).await, DONE);
        let expected = json!([{
            "id": 1, "address": "192.0.2.1", "name": "kvm-1a2b.local", "mac": "02:00:5e:00:53:01",
            "remark": "棚1 <b>", "source": "manual", "last_seen": null, "status": "checking", "scheme": "http"
        }]);
        assert_eq!(client.get("/api/devices").await, expected);

        assert_eq!(
            client.post("/api/devices", form).await,
            error(409, "address_taken")
        );
        for (field, value) in [("address", "127.0.0.1"), ("name", "a b"), ("mac", "x")] {
            let mut form = device("192.0.2.2");
            form[field] = value.into();
            assert_eq!(client.post("/api/devices", form).await, error(400, field));
        }
        let mut form = device("192.0.2.2");
        form["remark"] = "x".repeat(201).into();
        assert_eq!(client.post("/api/devices", form).await, error(400, "text"));
        assert_eq!(client.post("/api/devices", json!({})).await.0, 422);
        assert_eq!(
            client.post("/api/devices", json!("x".repeat(5000))).await.0,
            413
        );

        assert_eq!(client.post("/api/devices", device("192.0.2.2")).await, DONE);
        let edit = |id, address| client.send(Method::PUT, id, device(address));
        assert_eq!(edit("/api/devices/1", "192.0.2.1").await, DONE);
        assert_eq!(
            edit("/api/devices/1", "192.0.2.2").await,
            error(409, "address_taken")
        );
        assert_eq!(edit("/api/devices/1", "192.0.2.3").await, DONE);
        assert_eq!(
            edit("/api/devices/9", "192.0.2.4").await,
            error(404, "gone")
        );

        let delete = |id| client.send(Method::DELETE, id, Value::Null);
        assert_eq!(delete("/api/devices/1").await, DONE);
        assert_eq!(delete("/api/devices/1").await, error(404, "gone"));
        assert_eq!(client.get("/api/devices").await[0]["address"], "192.0.2.2");
    }

    #[tokio::test]
    async fn shows_who_answers_at_an_address() {
        let directory = Directory::new();
        let client = Client::admin(&directory).await;
        let mut form = device("192.0.2.1");
        form["mac"] = "02:00:5e:00:53:01".into();
        client.post("/api/devices", form).await;
        let seen = json!("2027-01-15T08:00:00Z");
        for (scheme, mac, status, link, last_seen) in [
            (Some("https"), "02:00:5e:00:53:01", "online", "https", &seen),
            (Some("http"), "", "online", "http", &seen),
            (None, "", "offline", "http", &seen),
            (
                Some("http"),
                "02:00:5e:00:53:02",
                "taken",
                "http",
                &Value::Null,
            ),
            (None, "02:00:5e:00:53:02", "offline", "http", &Value::Null),
        ] {
            let answer = Status {
                scheme,
                mac: mac.into(),
                last_seen: Some(OffsetDateTime::from_unix_timestamp(1_800_000_000).unwrap()),
            };
            lock(&client.app.statuses).insert("192.0.2.1".parse().unwrap(), answer);
            let row = client.get("/api/devices").await[0].take();
            assert_eq!([&row["status"], &row["scheme"]], [status, link]);
            assert_eq!(row["last_seen"], *last_seen, "{status}");
        }
    }

    /// アドレスを取られた機器の行と、取った機器の行。
    #[tokio::test]
    async fn edits_devices_with_the_same_address() {
        let directory = Directory::new();
        let client = Client::admin(&directory).await;
        for address in ["192.0.2.1", "192.0.2.2"] {
            assert_eq!(client.post("/api/devices", device(address)).await, DONE);
        }
        let take = |data: &mut Data| {
            data.devices.get_mut(&2).unwrap().address = "192.0.2.1".parse().unwrap();
            Ok::<_, Refusal>(())
        };
        client.app.store.update(take).await.unwrap();
        let edit = |address| client.send(Method::PUT, "/api/devices/1", device(address));
        assert_eq!(edit("192.0.2.1").await, DONE);
        assert_eq!(edit("192.0.2.2").await, DONE);
        assert_eq!(edit("192.0.2.1").await, error(409, "address_taken"));
    }

    #[tokio::test]
    async fn manages_users() {
        let directory = Directory::new();
        let admin = Client::admin(&directory).await;
        assert_eq!(
            admin.post("/api/users", user("admin", "password2")).await,
            error(409, "user_taken")
        );
        assert_eq!(
            admin.post("/api/users", user(" ", "password2")).await,
            error(400, "user")
        );
        assert_eq!(
            admin.post("/api/users", user("guest", "short")).await,
            error(400, "password")
        );
        assert_eq!(
            admin.post("/api/users", user("guest", "password2")).await,
            DONE
        );

        let mut guest = Client {
            cookie: String::new(),
            ..admin.clone()
        };
        assert_eq!(
            guest.log_in(login("guest", "password1")).await,
            error(401, "login")
        );
        assert_eq!(guest.log_in(login("guest", "password2")).await, DONE);
        let mut own = guest.clone();
        assert_eq!(own.log_in(login("guest", "password2")).await, DONE);

        let users = guest.get("/api/users").await;
        assert_eq!(users[1]["name"], "guest");
        assert!(!users.to_string().contains("argon2"), "{users}");

        // 名前だけを変えても、ログインは続く
        let edit = |form| guest.send(Method::PUT, "/api/users/2", form);
        assert_eq!(edit(user("admin", "")).await, error(409, "user_taken"));
        assert_eq!(edit(user("visitor", "")).await, DONE);
        assert_eq!(own.user().await, "visitor");
        // パスワードを変えると、変えたブラウザーだけに残る
        assert_eq!(edit(user("visitor", "password3")).await, DONE);
        assert_eq!(own.user().await, Value::Null);
        assert_eq!(guest.user().await, "visitor");
        assert_eq!(
            own.log_in(login("visitor", "password2")).await,
            error(401, "login")
        );
        assert_eq!(own.log_in(login("visitor", "password3")).await, DONE);
        assert_eq!(
            admin.send(Method::PUT, "/api/users/9", user("x", "")).await,
            error(404, "gone")
        );

        // 消した人は、その場で使えなくなる
        assert_eq!(
            admin
                .send(Method::DELETE, "/api/users/2", Value::Null)
                .await,
            DONE
        );
        assert_eq!(
            guest.send(Method::GET, "/api/devices", Value::Null).await.0,
            401
        );
    }

    #[tokio::test]
    async fn ends_logins_started_while_the_password_changes() {
        let directory = Directory::new();
        let admin = Client::admin(&directory).await;
        let mut other = admin.clone();
        let (changed, logged_in) = tokio::join!(
            admin.send(Method::PUT, "/api/users/1", user("admin", "password2")),
            other.log_in(login("admin", "password1")),
        );
        assert_eq!([changed, logged_in], [DONE, DONE]);
        assert_eq!(admin.user().await, "admin");
        assert_eq!(other.user().await, Value::Null);
    }

    #[tokio::test]
    async fn keeps_the_last_user() {
        let directory = Directory::new();
        let admin = Client::admin(&directory).await;
        let last = admin.send(Method::DELETE, "/api/users/1", Value::Null);
        assert_eq!(last.await, error(409, "last_user"));

        admin.post("/api/users", user("guest", "password2")).await;
        let mut guest = admin.clone();
        assert_eq!(guest.log_in(login("guest", "password2")).await, DONE);
        // 2人が同時に互いを消しても、1人は残る
        let (first, second) = tokio::join!(
            admin.send(Method::DELETE, "/api/users/2", Value::Null),
            guest.send(Method::DELETE, "/api/users/1", Value::Null),
        );
        assert_eq!(
            [first.0, second.0]
                .iter()
                .filter(|status| **status == 204)
                .count(),
            1
        );
        assert_eq!(admin.app.store.data().users.len(), 1);
    }

    #[tokio::test]
    async fn serves_the_page() {
        let directory = Directory::new();
        let client = Client::new(&directory, true);
        for (path, cache) in [
            ("/", "no-cache"),
            ("/a.js", "max-age=31536000, immutable"),
            ("/api/session", "no-store"),
            ("/x", "no-store"),
        ] {
            let response = client.request(Method::GET, path, Value::Null).await;
            let headers = response.headers();
            assert_eq!(headers[header::CACHE_CONTROL], cache, "{path}");
            assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
            assert!(headers.contains_key(header::CONTENT_SECURITY_POLICY));
            let compressed = headers.contains_key(header::CONTENT_ENCODING);
            assert_eq!(compressed, !path.starts_with("/api") && path != "/x");
        }
    }

    #[test]
    fn reads_the_files_of_the_page() {
        let directory = Directory::new();
        assert!(files(&directory.join("none")).is_err());
        fs::write(directory.join("index.html.gz"), "page").unwrap();
        fs::write(directory.join("app-1.js.gz"), "script").unwrap();
        let mut files = files(&directory).unwrap();
        files.sort();
        let kinds: Vec<_> = files
            .iter()
            .map(|(path, kind, _)| (path.as_str(), *kind))
            .collect();
        assert_eq!(
            kinds,
            [
                ("/", "text/html; charset=utf-8"),
                ("/app-1.js", "text/javascript")
            ]
        );
    }
}
