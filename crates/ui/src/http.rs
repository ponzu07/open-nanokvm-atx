//! 公式のサーバー(server/service/ui)が呼ぶHTTP。本体の中からしかつなげない。

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::Sender,
    },
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

use crate::{Event, deadline::Deadline, settings::Settings, status::Status};

pub const ADDRESS: (Ipv4Addr, u16) = (Ipv4Addr::LOCALHOST, 65501);

/// 要求が届き終わるまで待つ長さ。答えを書くときは、1回ごとに待つ長さ。
const LIMIT: Duration = Duration::from_secs(1);

/// 画面が消えている。
pub static DARK: AtomicBool = AtomicBool::new(false);

/// 呼ぶのは本体のサーバーだけなので、1件ずつ答える。設定のファイルが置き換えられたら終わる。
pub fn serve(listener: &TcpListener, mut settings: Settings, events: &Sender<Event>) {
    while !settings.replaced() {
        if let Err(error) = listener
            .accept()
            .context("accept")
            .and_then(|(stream, _)| serve_one(&stream, &mut settings, events))
        {
            eprintln!("http: {error:#}");
        }
    }
}

fn serve_one(
    mut stream: &TcpStream,
    settings: &mut Settings,
    events: &Sender<Event>,
) -> Result<()> {
    stream.set_write_timeout(Some(LIMIT))?;
    let mut input = BufReader::new(Deadline::new(stream, LIMIT).take(8192));
    let mut request = String::new();
    input.read_line(&mut request)?;
    let mut length = 0;
    loop {
        let mut header = String::new();
        input.read_line(&mut header)?;
        let Some((name, value)) = header.split_once(':') else {
            break;
        };
        if name.eq_ignore_ascii_case("content-length") {
            length = value.trim().parse()?;
        }
    }
    let mut body = Vec::new();
    input.take(length).read_to_end(&mut body)?;

    let request = request.rsplit_once(' ').map_or("", |(request, _)| request);
    let (code, answer) = match answer(request, &body, settings, events) {
        Ok(Some(answer)) => ("200 OK", answer),
        // 公式のサーバーは、404を「この機種にはない」と読む
        Ok(None) => ("404 Not Found", json!({"error": "invalid path"})),
        Err(error) => {
            eprintln!("http: {request}: {error:#}");
            let message = format!("{error:#}");
            (
                "400 Bad Request",
                json!({"status": "error", "message": message}),
            )
        }
    };
    let answer = answer.to_string();
    write!(
        stream,
        "HTTP/1.1 {code}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
        answer.len()
    )?;
    Ok(())
}

fn answer(
    request: &str,
    body: &[u8],
    settings: &mut Settings,
    events: &Sender<Event>,
) -> Result<Option<Value>> {
    let body = || serde_json::from_slice::<Value>(body).context("JSONではない");
    let done = || Some(json!({"status": "ok"}));
    Ok(match request {
        "GET /api/ui/get" => {
            let oled = settings.oled();
            let status = Status::read();
            Some(json!({
                "sleep_s": oled.sleep.as_secs(),
                "sleep": DARK.load(Ordering::Relaxed),
                "dir": oled.turned,
                "deprecated": [],
                "status": {
                    "eth": status.eth,
                    "hdmi": status.hdmi,
                    "hid": status.hid,
                    "wifi": status.wifi == Some(true),
                },
                "ui_type": "0.91 OLED",
            }))
        }
        "POST /api/ui/set" => {
            let old = settings.oled();
            let sleep = body()?["sleep_s"].as_u64();
            let sleep = sleep.and_then(|sleep| u32::try_from(sleep).ok());
            let sleep = i64::from(sleep.context("sleep_sが秒数ではない")?);
            settings.change("oled", [("sleep", sleep.into())])?;
            if settings.oled() != old {
                events.send(Event::Settings(settings.oled()))?;
            }
            done()
        }
        "GET /api/lvtime/get" => {
            Some(json!({"format": settings.text("time", "format").unwrap_or("12h")}))
        }
        "POST /api/lvtime/set" => {
            let body = body()?;
            let format = body["format"].as_str().unwrap_or_default();
            ensure!(
                ["12h", "24h"].contains(&format),
                "formatが12hでも24hでもない"
            );
            settings.change("time", [("format", format.into())])?;
            done()
        }
        // この本体に帯状のLEDはない。公式のサーバーが呼ぶので、値だけ覚える
        "GET /api/ledstrip/get" => {
            let number = |key, default| settings.number("strip", key).unwrap_or(default);
            Some(json!({
                "on": settings.flag("strip", "state").unwrap_or(false),
                "hor": number("hor", 5),
                "ver": number("ver", 5),
                "brightness": number("value", 100),
                "deprecated": [],
            }))
        }
        "POST /api/ledstrip/set" => {
            let body = body()?;
            let number = |key: &str| {
                let number = body[key].as_u64().and_then(|n| u32::try_from(n).ok());
                Ok::<_, anyhow::Error>(
                    i64::from(number.context(format!("{key}が数ではない"))?).into(),
                )
            };
            let on = body["on"].as_bool().context("onが真偽ではない")?;
            let values = [
                ("state", on.into()),
                ("hor", number("hor")?),
                ("ver", number("ver")?),
                ("value", number("brightness")?),
            ];
            settings.change("strip", values)?;
            done()
        }
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use std::{
        env, fs, io,
        net::{Shutdown, SocketAddr},
        path::PathBuf,
        process,
        sync::mpsc::{self, Receiver},
        thread,
        time::Instant,
    };

    use super::*;

    const STOCK: &str =
        "# 純正の書き方\n[http_server]\nport = 65501\n\n[oled]\ndir = true\nsleep = 3600\n";

    struct Program {
        address: SocketAddr,
        file: PathBuf,
        events: Receiver<Event>,
    }

    impl Program {
        fn start(name: &str) -> Self {
            let file = env::temp_dir().join(format!("nanokvm-ui-{name}-{}", process::id()));
            fs::write(&file, STOCK).unwrap();
            let settings = Settings::load(&file);
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let (sender, events) = mpsc::channel();
            thread::spawn(move || serve(&listener, settings, &sender));
            Self {
                address,
                file,
                events,
            }
        }

        fn ask(&self, method: &str, path: &str, body: &str) -> (u32, Value) {
            ask(self.address, method, path, body)
        }

        fn stored(&self) -> String {
            fs::read_to_string(&self.file).unwrap()
        }
    }

    impl Drop for Program {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.file);
        }
    }

    /// 長すぎれば、相手は読み残したまま切断する。
    fn send(address: SocketAddr, bytes: &[u8]) -> String {
        let mut stream = TcpStream::connect(address).unwrap();
        let mut answer = String::new();
        let _ = stream
            .write_all(bytes)
            .and_then(|()| stream.shutdown(Shutdown::Write))
            .and_then(|()| stream.read_to_string(&mut answer));
        answer
    }

    fn ask(address: SocketAddr, method: &str, path: &str, body: &str) -> (u32, Value) {
        let length = body.len();
        let answer = send(
            address,
            format!(
                "{method} /api{path} HTTP/1.1\r\nHost: x\r\ncontent-length: {length}\r\n\r\n{body}"
            )
            .as_bytes(),
        );
        let (head, body) = answer.split_once("\r\n\r\n").unwrap();
        let code = head.split(' ').nth(1).unwrap().parse().unwrap();
        (code, serde_json::from_str(body).unwrap())
    }

    #[test]
    fn sleep_time_is_stored_and_told_to_the_display() {
        let program = Program::start("sleep");
        assert_eq!(program.ask("GET", "/ui/get", "").1["sleep_s"], 3600);

        let ok = (200, json!({"status": "ok"}));
        assert_eq!(program.ask("POST", "/ui/set", r#"{"sleep_s":0}"#), ok);
        assert_eq!(program.stored(), STOCK.replace("3600", "0") + "\n\n\n");
        let Ok(Event::Settings(oled)) = program.events.try_recv() else {
            panic!("伝わっていない");
        };
        assert_eq!((oled.turned, oled.sleep), (true, Duration::ZERO));

        // 同じ値なら、消えている画面を点けない
        assert_eq!(program.ask("POST", "/ui/set", r#"{"sleep_s":0}"#), ok);
        assert!(program.events.try_recv().is_err());
        assert_eq!(program.ask("GET", "/ui/get", "").1["sleep_s"], 0);
    }

    #[test]
    fn clock_and_led_strip_are_stored() {
        let program = Program::start("clock");
        let get = |path| program.ask("GET", path, "").1;
        assert_eq!(get("/lvtime/get"), json!({"format": "12h"}));
        assert_eq!(
            program.ask("POST", "/lvtime/set", r#"{"format":"24h"}"#).0,
            200
        );
        assert_eq!(get("/lvtime/get"), json!({"format": "24h"}));

        assert_eq!(
            get("/ledstrip/get"),
            json!({"on": false, "hor": 5, "ver": 5, "brightness": 100, "deprecated": []})
        );
        let strip = r#"{"on":true,"hor":7,"ver":8,"brightness":9}"#;
        assert_eq!(program.ask("POST", "/ledstrip/set", strip).0, 200);
        assert_eq!(
            get("/ledstrip/get"),
            json!({"on": true, "hor": 7, "ver": 8, "brightness": 9, "deprecated": []})
        );
        assert!(program.stored().starts_with(STOCK.trim_end()));
        assert!(program.events.try_recv().is_err());
    }

    #[test]
    fn what_this_model_lacks_is_not_found() {
        let program = Program::start("lacks");
        for (method, path) in [
            ("GET", "/screenoff/get"),
            ("POST", "/screenoff/set"),
            ("POST", "/ui/get"),
            ("GET", "/ui/set"),
            ("GET", "/ui/get/"),
            ("GET", ""),
        ] {
            let not_found = (404, json!({"error": "invalid path"}));
            assert_eq!(program.ask(method, path, ""), not_found, "{method} {path}");
        }
    }

    #[test]
    fn wrong_values_change_nothing() {
        let program = Program::start("wrong");
        for (path, body) in [
            ("/ui/set", ""),
            ("/ui/set", "{"),
            ("/ui/set", "[]"),
            ("/ui/set", "{}"),
            ("/ui/set", r#"{"sleep_s":-1}"#),
            ("/ui/set", r#"{"sleep_s":1.5}"#),
            ("/ui/set", r#"{"sleep_s":"60"}"#),
            ("/ui/set", r#"{"sleep_s":4294967296}"#),
            ("/lvtime/set", r#"{"format":"13h"}"#),
            ("/lvtime/set", r#"{"format":12}"#),
            ("/ledstrip/set", r#"{"on":true}"#),
            (
                "/ledstrip/set",
                r#"{"on":1,"hor":1,"ver":1,"brightness":1}"#,
            ),
        ] {
            let (code, answer) = program.ask("POST", path, body);
            assert_eq!((code, &answer["status"]), (400, &json!("error")), "{body}");
            assert_ne!(answer["message"].as_str().unwrap(), "");
        }
        assert_eq!(program.stored(), STOCK);
        assert!(program.events.try_recv().is_err());
    }

    #[test]
    fn garbage_and_stalled_clients_do_not_stop_the_server() {
        let program = Program::start("garbage");
        for garbage in [
            &b""[..],
            b"\n",
            b"\xff\xfe\0\0",
            b"GET /api/ui/get",
            b"POST /api/ui/set HTTP/1.1\r\nContent-Length: -1\r\n\r\n",
            b"POST /api/ui/set HTTP/1.1\r\nContent-Length: 99999999999\r\n\r\n{\"sleep_s\":60}",
            &[b'a'; 20_000],
        ] {
            send(program.address, garbage);
        }
        let _stalled: Vec<_> = [&b""[..], b"GET /api/ui/get HTTP/1.1\r\n"]
            .iter()
            .map(|bytes| {
                let mut stream = TcpStream::connect(program.address).unwrap();
                stream.write_all(bytes).unwrap();
                stream
            })
            .collect();
        let mut dripping = TcpStream::connect(program.address).unwrap();
        thread::spawn(move || {
            for _ in 0..300 {
                dripping.write_all(b"x")?;
                thread::sleep(LIMIT / 10);
            }
            io::Result::Ok(())
        });
        let start = Instant::now();
        assert_eq!(program.ask("GET", "/ui/get", "").0, 200);
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn parallel_requests_leave_a_whole_file() {
        let program = Program::start("parallel");
        let address = program.address;
        thread::scope(|scope| {
            for number in 0..20 {
                scope.spawn(move || {
                    let body = json!({"sleep_s": 7_u32.pow(number % 10)}).to_string();
                    assert_eq!(ask(address, "POST", "/ui/set", &body).0, 200);
                    assert_eq!(ask(address, "GET", "/ui/get", "").0, 200);
                });
            }
        });
        let stored = Settings::load(&program.file).oled().sleep.as_secs();
        assert_eq!(program.ask("GET", "/ui/get", "").1["sleep_s"], stored);
        assert!(
            program
                .stored()
                .starts_with("# 純正の書き方\n[http_server]\nport = 65501\n")
        );
    }
}
