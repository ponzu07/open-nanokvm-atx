//! 画面を1枚だけ撮るための取り決め。Sipeedが公開している姉妹機NanoKVM-Goのものに合わせてある。
//! 1行のJSONで頼まれ、1行のJSONとJPEGを返す。

use std::{
    process,
    time::{Duration, SystemTime},
};

use serde_json::{Value, json};

use crate::signal::Mode;

/// 要求の長さの上限。
const LONGEST: usize = 16 * 1024;

const UNSUPPORTED: i32 = -2;
const NOT_JSON: i32 = -3;
const INVALID: i32 = -4;
const OUT_OF_RANGE: i32 = -11;
const BAD_AREA: i32 = -12;
pub const TIMEOUT: i32 = -13;

pub struct Request {
    pub quality: u32,
    pub timeout: Duration,
}

impl Request {
    /// 届いた分を読む。1行が揃うまではNoneを返す。
    pub fn parse(data: &[u8]) -> Result<Option<Self>, (i32, &'static str)> {
        let Some(end) = data.iter().position(|byte| *byte == b'\n') else {
            return if data.len() > LONGEST {
                Err((INVALID, "request header too large"))
            } else {
                Ok(None)
            };
        };
        let (line, rest) = data.split_at(end);
        if !rest.trim_ascii().is_empty() {
            return Err((INVALID, "multiple requests are not supported"));
        }
        let request: Value = serde_json::from_slice(line)
            .ok()
            .filter(Value::is_object)
            .ok_or((NOT_JSON, "invalid JSON"))?;
        if request["version"] != 1 {
            return Err((INVALID, "missing or unsupported version"));
        }
        if request["cmd"] != "capture_fresh" {
            return Err((UNSUPPORTED, "unsupported cmd"));
        }
        let number = |name: &str, default: i64| match &request[name] {
            Value::Null => Ok(default),
            value => value.as_i64().ok_or((INVALID, "invalid parameters")),
        };
        let quality = number("quality", 85)?;
        if !(1..=100).contains(&quality) {
            return Err((OUT_OF_RANGE, "invalid quality"));
        }
        for name in ["x", "y", "w", "h"] {
            // 切り抜きは、頼む側のサーバーがする
            if number(name, 0)? != 0 {
                return Err((BAD_AREA, "cropping is not supported"));
            }
        }
        let timeout = match number("timeout_ms", 1000)? {
            ..=0 => 500,
            timeout => timeout.min(30_000),
        };
        Ok(Some(Self {
            quality: quality as u32,
            timeout: Duration::from_millis(timeout as u64),
        }))
    }
}

/// 撮れたときの1行。後ろに`size`バイトのJPEGが続く。
pub fn success(mode: Mode, size: usize) -> Vec<u8> {
    let session = process::id().to_string();
    let time = humantime::format_rfc3339_nanos(SystemTime::now()).to_string();
    line(json!({
        "version": 1,
        "ok": true,
        "ret_code": 0,
        "message": "ok",
        "width": mode.width,
        "height": mode.height,
        "size": size,
        "session_id": session,
        "capture_id": format!("{session}:{time}"),
        "captured_at": time,
        "source": "mcp",
    }))
}

pub fn failure(code: i32, message: &str) -> Vec<u8> {
    line(json!({
        "version": 1,
        "ok": false,
        "ret_code": code,
        "message": message,
        "width": 0,
        "height": 0,
        "size": 0,
    }))
}

fn line(value: Value) -> Vec<u8> {
    format!("{value}\n").into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 読めた画質と待つミリ秒数か、エラーの番号。
    fn parse(text: &str) -> Result<Option<(u32, u128)>, i32> {
        let request = Request::parse(text.as_bytes()).map_err(|(code, _)| code)?;
        Ok(request.map(|request| (request.quality, request.timeout.as_millis())))
    }

    #[test]
    fn reads_requests() {
        for (rest, expected) in [
            ("", (85, 1000)),
            (r#","quality":40,"timeout_ms":-1,"x":0"#, (40, 500)),
            (r#","timeout_ms":99999"#, (85, 30_000)),
        ] {
            let text = format!(r#"{{"version":1,"cmd":"capture_fresh"{rest}}}"#);
            assert_eq!(parse(&text), Ok(None));
            assert_eq!(parse(&(text + "\r\n")), Ok(Some(expected)));
        }
    }

    #[test]
    fn refuses_what_it_does_not_understand() {
        for (text, code) in [
            ("hello", -3),
            ("[1]", -3),
            (r#"{"cmd":"capture_fresh"}"#, -4),
            (r#"{"version":2,"cmd":"capture_fresh"}"#, -4),
            (r#"{"version":1,"cmd":"get_latest"}"#, -2),
            (r#"{"version":1,"cmd":"capture_fresh","quality":0}"#, -11),
            (r#"{"version":1,"cmd":"capture_fresh","quality":"a"}"#, -4),
            (r#"{"version":1,"cmd":"capture_fresh","w":100}"#, -12),
            ("{}\n{}", -4),
        ] {
            assert_eq!(parse(&format!("{text}\n")), Err(code), "{text}");
        }
        assert_eq!(parse(&"x".repeat(LONGEST)), Ok(None));
        assert_eq!(parse(&"x".repeat(LONGEST + 1)), Err(-4));
    }

    #[test]
    fn answers_like_the_sister_product() {
        let mode = Mode {
            width: 2560,
            height: 1440,
            fps: 60,
        };
        let answer: Value = serde_json::from_slice(&success(mode, 1234)).unwrap();
        assert_eq!(answer["ret_code"], 0);
        assert_eq!(
            (&answer["width"], &answer["size"]),
            (&json!(2560), &json!(1234))
        );
        for name in ["session_id", "capture_id", "captured_at", "source"] {
            assert!(answer[name].as_str().is_some_and(|text| !text.is_empty()));
        }
        let answer: Value = serde_json::from_slice(&failure(TIMEOUT, "no signal")).unwrap();
        assert_eq!(
            (&answer["ok"], &answer["ret_code"]),
            (&json!(false), &json!(-13))
        );
    }
}
