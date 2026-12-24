//! ブラウザーとの通信を受け持つサーバー。rootではないユーザーで動く。
//!
//! 開発用のPCで動かすときは、環境変数のROOTに/devと/runの代わりを置いたディレクトリーを、
//! LISTENに待ち受けるアドレスを指定する。

mod atx;
mod audio;
mod auth;
mod hid;
mod media;
mod video;
mod web;

use std::{
    env,
    fs::{self, OpenOptions},
    io::Write,
    net::{Ipv4Addr, SocketAddr},
    path::PathBuf,
    process,
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result};
use common::{EXIT_REBOOT, setting};
use hyper::server::conn::http1;
use hyper_util::{
    rt::{TokioIo, TokioTimer},
    service::TowerToHyperService,
};
use rustls::{
    ServerConfig,
    crypto::aws_lc_rs,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
    version::TLS13,
};
use tokio::{
    net::TcpListener,
    sync::Semaphore,
    time::{sleep, timeout},
};
use tokio_rustls::TlsAcceptor;

const MAX_CONNECTIONS: usize = 64;

#[tokio::main]
async fn main() -> Result<()> {
    let root = PathBuf::from(env::var_os("ROOT").unwrap_or_else(|| "/".into()));
    let listen: SocketAddr = match env::var("LISTEN") {
        Ok(address) => address.parse().context("LISTEN")?,
        Err(_) => (Ipv4Addr::UNSPECIFIED, 443).into(),
    };

    let settings = fs::read_to_string(root.join("run/settings")).context("設定を読めない")?;
    let password = setting(&settings, "password").context("設定にpasswordがない")?;
    let atx = atx::Atx::open()
        .inspect_err(|error| println!("server: ATXの線を使えない: {error:#}"))
        .ok()
        .map(Arc::new);
    let app = Arc::new(web::App {
        auth: auth::Auth::new(password)?,
        hid: hid::Hid::new(&root),
        atx,
        video: video::Video::new(),
        audio: audio::Audio::new(),
        media: media::Media::new(root.join("run/media")),
    });
    let tls = tls(&settings)?;
    let listener = TcpListener::bind(listen)
        .await
        .with_context(|| listen.to_string())?;

    tokio::spawn(watchdog(root.join("dev/watchdog0")));
    tokio::spawn(return_unless_used(app.clone()));
    tokio::spawn({
        let (app, path) = (app.clone(), root.join("run/video"));
        async move { app.video.run(&path).await }
    });
    tokio::spawn({
        let (app, path) = (app.clone(), root.join("run/audio"));
        async move { app.audio.run(&path).await }
    });

    let service = TowerToHyperService::new(web::router(app));
    let connections = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    loop {
        let permit = connections.clone().acquire_owned().await?;
        let Ok((stream, _)) = listener.accept().await else {
            sleep(Duration::from_millis(100)).await;
            continue;
        };
        let (tls, service) = (tls.clone(), service.clone());
        tokio::spawn(async move {
            let _permit = permit;
            let _ = stream.set_nodelay(true);
            let Ok(Ok(stream)) = timeout(Duration::from_secs(10), tls.accept(stream)).await else {
                return;
            };
            let _ = http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(Duration::from_secs(10))
                .serve_connection(TokioIo::new(stream), service)
                .with_upgrades()
                .await;
        });
    }
}

fn tls(settings: &str) -> Result<TlsAcceptor> {
    let key = PrivateKeyDer::from_pem_slice(settings.as_bytes()).context("TLSの鍵")?;
    let certificates = CertificateDer::pem_slice_iter(settings.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .context("TLSの証明書")?;
    let config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_protocol_versions(&[&TLS13])?
        .with_no_client_auth()
        .with_single_cert(certificates, key)?;
    Ok(TlsAcceptor::from(Arc::new(config)))
}

/// このサーバーが止まったら、ウォッチドッグが2分ほどで基板を再起動する。
async fn watchdog(path: PathBuf) {
    let Ok(mut device) = OpenOptions::new().write(true).open(&path) else {
        println!("server: {}を使えない", path.display());
        return;
    };
    while device.write_all(b"\0").is_ok() {
        sleep(Duration::from_secs(10)).await;
    }
}

/// 誰もログインできない状態に陥っても戻れるように、ログインがないまま15分たったら再起動する。
async fn return_unless_used(app: Arc<web::App>) {
    sleep(Duration::from_secs(15 * 60)).await;
    if !app.auth.used() {
        println!("server: ログインがないので再起動する");
        process::exit(EXIT_REBOOT);
    }
}
