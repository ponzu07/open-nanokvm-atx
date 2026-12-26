//! NanoKVM Admin。何台かのNanoKVMの住所録を、ブラウザーに見せる。

mod auth;
mod check;
mod discover;
mod input;
mod store;
mod web;

use std::{
    env, fs,
    io::{self, ErrorKind},
    net::{Ipv4Addr, Ipv6Addr},
    os::unix::net::UnixDatagram,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::{Context, Result};
use axum::{
    Extension, Router,
    http::{HeaderMap, StatusCode, Uri, header},
    response::{IntoResponse, Redirect, Response},
};
use hyper::server::conn::http1;
use hyper_util::{
    rt::{TokioIo, TokioTimer},
    service::TowerToHyperService,
};
use rustix::net::sockopt;
use rustls::{
    CertificateError, Error, ServerConfig,
    crypto::aws_lc_rs,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
    sign::{CertifiedKey, SingleCertAndKey},
    version::TLS13,
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::{TcpListener, TcpStream},
    sync::Semaphore,
    time::{sleep, timeout},
};
use tokio_rustls::TlsAcceptor;

const PORT: u16 = 8999;
const PAGE: &str = "/usr/lib/nanokvm/kvmadmin-web";
const DATA: &str = "/etc/kvmadmin";
/// ユニットが、公式のサーバーの設定と証明書から、要るものを置く場所
const SETTINGS: &str = "/run/kvmadmin";
const MAX_CONNECTIONS: usize = 64;
/// 何も進まない接続を切るまでの時間。枠が空くのを、ブラウザーは30秒までしか待たないので、それより短くする。
/// ページは10秒ごとに読み直すので、それまでは残し、TLSをつなぎ直さずに済ませる。
const IDLE: Duration = Duration::from_secs(15);

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let tls = if is_http(&proto()?) {
        None
    } else {
        Some(tls()?)
    };
    let app = Arc::new(web::App {
        store: Arc::new(store::Store::open(DATA.into())?),
        auth: auth::Auth::default(),
        statuses: Mutex::default(),
        checks: Semaphore::new(check::CONCURRENCY),
        secure: tls.is_some(),
    });
    let files = web::files(Path::new(PAGE))?;
    let listener = listen().await?;
    ready().context("起動したことをsystemdに知らせる")?;

    tokio::spawn(check::run(app.clone()));
    let router = web::router(app, files);
    let connections = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    loop {
        let permit = connections.clone().acquire_owned().await?;
        let Ok((stream, client)) = listener.accept().await else {
            sleep(Duration::from_millis(100)).await;
            continue;
        };
        let router = router.clone().layer(Extension(client.ip().to_canonical()));
        let tls = tls.clone();
        tokio::spawn(async move {
            let _permit = permit;
            match tls {
                Some(tls) => serve_tls(stream, &tls, router).await,
                None => serve(stream, router).await,
            }
        });
    }
}

fn proto() -> Result<String> {
    match fs::read_to_string(format!("{SETTINGS}/proto")) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(String::new()),
        result => result.context("公式のサーバーの設定"),
    }
}

/// proto: httpの1行なら、公式のサーバーはHTTPで動いている。
fn is_http(line: &str) -> bool {
    let value = line
        .split(['#', '\n'])
        .next()
        .and_then(|line| line.split_once(':'));
    value.is_some_and(|(_, value)| value.trim().trim_matches(['"', '\'']) == "http")
}

fn tls() -> Result<TlsAcceptor> {
    let certificates = CertificateDer::pem_file_iter(format!("{SETTINGS}/server.crt"))
        .and_then(Iterator::collect)
        .context("TLSの証明書")?;
    let key = PrivateKeyDer::from_pem_file(format!("{SETTINGS}/server.key")).context("TLSの鍵")?;
    let provider = aws_lc_rs::default_provider();
    let key = (provider.key_provider.load_private_key(key)).context("TLSの鍵")?;
    let pair = CertifiedKey::new(certificates, key);
    match pair.keys_match() {
        // X.509の版1のように、rustlsが読まない形の証明書でも、公式のサーバーと同じく、そのまま使う
        Ok(()) | Err(Error::InvalidCertificate(CertificateError::Other(_))) => {}
        Err(error) => return Err(error).context("TLSの証明書と鍵"),
    }
    let config = ServerConfig::builder_with_provider(provider.into())
        .with_protocol_versions(&[&TLS13])?
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(SingleCertAndKey::from(pair)));
    Ok(TlsAcceptor::from(Arc::new(config)))
}

async fn listen() -> Result<TcpListener> {
    // IPv6のアドレスで待つと、IPv4からも届く。IPv6が使えないカーネルではIPv4だけにする
    let listener = match TcpListener::bind((Ipv6Addr::UNSPECIFIED, PORT)).await {
        Ok(listener) => listener,
        Err(_) => TcpListener::bind((Ipv4Addr::UNSPECIFIED, PORT))
            .await
            .with_context(|| format!("ポート{PORT}"))?,
    };
    // 返事を受け取らない相手に、接続の枠とメモリーを使わせ続けない。受け付けた接続に引き継がれる
    sockopt::set_tcp_user_timeout(&listener, IDLE.as_millis() as u32)?;
    sockopt::set_socket_send_buffer_size(&listener, 128 << 10)?;
    Ok(listener)
}

fn ready() -> io::Result<()> {
    if let Some(path) = env::var_os("NOTIFY_SOCKET") {
        UnixDatagram::unbound()?.send_to(b"READY=1", path)?;
    }
    Ok(())
}

async fn serve_tls(stream: TcpStream, tls: &TlsAcceptor, router: Router) {
    let mut first = [0];
    let Ok(Ok(1)) = timeout(Duration::from_secs(10), stream.peek(&mut first)).await else {
        return;
    };
    // アドレスだけを入力すると、ブラウザーはHTTPで話しかける。TLSの最初の1バイトは、必ず22になる
    if first != [22] {
        serve(stream, Router::new().fallback(redirect)).await;
    } else if let Ok(Ok(stream)) = timeout(Duration::from_secs(10), tls.accept(stream)).await {
        serve(stream, router).await;
    }
}

async fn redirect(uri: Uri, headers: HeaderMap) -> Response {
    let Some(host) = headers
        .get(header::HOST)
        .and_then(|host| host.to_str().ok())
    else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    Redirect::temporary(&format!("https://{host}{uri}")).into_response()
}

async fn serve(stream: impl AsyncRead + AsyncWrite + Unpin, router: Router) {
    let _ = http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(IDLE)
        .serve_connection(TokioIo::new(stream), TowerToHyperService::new(router))
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_protocol_of_the_server() {
        for line in [
            "proto: http\n",
            "proto: \"http\"",
            "proto:   'http'  # 理由",
            "proto: http\nproto: https",
        ] {
            assert!(is_http(line), "{line}");
        }
        for line in [
            "",
            "proto: https\n",
            "proto:",
            "proto: HTTP",
            "#proto: http",
        ] {
            assert!(!is_http(line), "{line}");
        }
    }

    #[tokio::test]
    async fn sends_browsers_to_https() {
        let headers = HeaderMap::from_iter([(header::HOST, "192.0.2.1:8999".parse().unwrap())]);
        let response = redirect(Uri::from_static("/?a=b"), headers).await;
        assert_eq!(response.status(), 307);
        assert_eq!(
            response.headers()[header::LOCATION],
            "https://192.0.2.1:8999/?a=b"
        );
        assert_eq!(
            redirect(Uri::from_static("/"), HeaderMap::new())
                .await
                .status(),
            400
        );
    }
}
