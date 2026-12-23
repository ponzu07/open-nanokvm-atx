//! パスワードとセッション。

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Result, anyhow};
use argon2::{Argon2, PasswordVerifier, password_hash::phc::PasswordHash};
use rustix::rand::{GetRandomFlags, getrandom};
use tokio::{task::spawn_blocking, time::sleep};

const SESSION_TIME: Duration = Duration::from_secs(12 * 60 * 60);
const MAX_SESSIONS: usize = 16;

pub type Token = [u8; 32];

pub struct Auth {
    password: Arc<PasswordHash>,
    sessions: Mutex<HashMap<Token, Instant>>,
    turn: Arc<tokio::sync::Mutex<()>>,
    used: AtomicBool,
}

pub enum Login {
    Accepted(Token),
    Refused,
}

impl Auth {
    pub fn new(password: &str) -> Result<Self> {
        Ok(Self {
            password: Arc::new(
                PasswordHash::new(password).map_err(|error| anyhow!("パスワード: {error}"))?,
            ),
            sessions: Mutex::default(),
            turn: Arc::default(),
            used: AtomicBool::new(false),
        })
    }

    /// 総当たりを遅らせるため、1件ずつ確かめ、間違いなら1秒おく。
    pub async fn log_in(&self, password: String) -> Result<Login> {
        let turn = self.turn.clone().lock_owned().await;
        let expected = self.password.clone();
        // 接続を切っても待ち時間を飛ばせないように、接続とは別のタスクで確かめる
        let accepted = tokio::spawn(async move {
            let _turn = turn;
            let accepted = spawn_blocking(move || {
                Argon2::default()
                    .verify_password(password.as_bytes(), &*expected)
                    .is_ok()
            })
            .await
            .unwrap_or(false);
            if !accepted {
                sleep(Duration::from_secs(1)).await;
            }
            accepted
        })
        .await?;
        if !accepted {
            return Ok(Login::Refused);
        }

        let mut token = Token::default();
        getrandom(&mut token, GetRandomFlags::empty())?;
        self.used.store(true, Ordering::Relaxed);
        let mut sessions = self.sessions();
        if sessions.len() >= MAX_SESSIONS
            && let Some(oldest) = sessions
                .iter()
                .min_by_key(|(_, end)| **end)
                .map(|(key, _)| *key)
        {
            sessions.remove(&oldest);
        }
        sessions.insert(token, Instant::now() + SESSION_TIME);
        Ok(Login::Accepted(token))
    }

    pub fn log_out(&self, token: &Token) {
        self.sessions().remove(token);
    }

    pub fn valid(&self, token: &Token) -> bool {
        self.sessions()
            .get(token)
            .is_some_and(|end| Instant::now() < *end)
    }

    /// 起動してから誰かがログインしたか。
    pub fn used(&self) -> bool {
        self.used.load(Ordering::Relaxed)
    }

    fn sessions(&self) -> MutexGuard<'_, HashMap<Token, Instant>> {
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub fn encode(token: &Token) -> String {
    token.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn decode(text: &str) -> Option<Token> {
    let mut token = Token::default();
    if text.len() != 2 * token.len() || !text.is_ascii() {
        return None;
    }
    for (byte, digits) in token.iter_mut().zip(text.as_bytes().chunks(2)) {
        *byte = u8::from_str_radix(str::from_utf8(digits).ok()?, 16).ok()?;
    }
    Some(token)
}
