//! パスワードとセッション。

use std::{
    collections::HashMap,
    hash::Hash,
    net::{IpAddr, Ipv6Addr},
    sync::Mutex,
    time::{Duration, Instant},
};

use anyhow::{Result, anyhow};
use argon2::{Argon2, PasswordHasher, PasswordVerifier, password_hash::phc::PasswordHash};
use tokio::task::spawn_blocking;

use crate::store::lock;

/// 公式のページのログインと同じ長さ。
pub const SESSION_TIME: Duration = Duration::from_secs(31 * 24 * 60 * 60);
const MAX_SESSIONS: usize = 256;

const MAX_ATTEMPTS: u32 = 5;
const WAIT: Duration = Duration::from_secs(5 * 60);
const MAX_CLIENTS: usize = 1024;

/// 乱数32バイトの16進数。
pub type Token = String;

/// ログインした利用者の番号と、そのときのパスワードのハッシュ。パスワードが変わると、前のログインは終わる。
pub type Login = (u32, String);

#[derive(Default)]
pub struct Auth {
    /// ログインと、終わる時刻
    sessions: Mutex<HashMap<Token, (Login, Instant)>>,
    /// 続けて間違えた回数と、忘れる時刻
    attempts: Mutex<HashMap<IpAddr, (u32, Instant)>>,
    /// 1件の計算にメモリーを19MiB使うので、1件ずつにする
    turn: tokio::sync::Mutex<()>,
}

impl Auth {
    /// パスワードを確かめる前に数える。同時にたくさん送っても、決めた回数しか試せない。
    /// 断るときは、待つ時間を返す。
    pub fn attempt(&self, client: IpAddr) -> Result<(), Duration> {
        let now = Instant::now();
        let mut attempts = lock(&self.attempts);
        make_room(&mut attempts, now, MAX_CLIENTS);
        let (count, end) = attempts.entry(network(client)).or_insert((0, now));
        if *count == MAX_ATTEMPTS {
            return Err(*end - now);
        }
        *count += 1;
        *end = now + WAIT;
        Ok(())
    }

    pub fn succeeded(&self, client: IpAddr) {
        lock(&self.attempts).remove(&network(client));
    }

    pub async fn hash(&self, password: String) -> Result<String> {
        let _turn = self.turn.lock().await;
        spawn_blocking(move || hash(&password)).await?
    }

    /// 利用者がいないときも同じだけ計算し、かかる時間で名前の有無がわからないようにする。
    pub async fn verify(&self, password: String, expected: Option<String>) -> Result<bool> {
        let _turn = self.turn.lock().await;
        spawn_blocking(move || {
            let Some(expected) = expected else {
                return hash(&password).map(|_| false);
            };
            let expected = PasswordHash::new(&expected)
                .map_err(|error| anyhow!("保存したパスワードを読めない: {error}"))?;
            Ok(Argon2::default()
                .verify_password(password.as_bytes(), &expected)
                .is_ok())
        })
        .await?
    }

    pub fn log_in(&self, login: Login) -> Result<Token> {
        let mut random = [0; 32];
        getrandom::fill(&mut random)?;
        let token: Token = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let now = Instant::now();
        let mut sessions = lock(&self.sessions);
        make_room(&mut sessions, now, MAX_SESSIONS);
        sessions.insert(token.clone(), (login, now + SESSION_TIME));
        Ok(token)
    }

    pub fn login(&self, token: &str) -> Option<Login> {
        let (login, end) = lock(&self.sessions).get(token)?.clone();
        (Instant::now() < end).then_some(login)
    }

    /// 自分のパスワードを変えたブラウザーだけは、ログインを続ける。
    pub fn renew(&self, token: &str, password: String) {
        if let Some(((_, old), _)) = lock(&self.sessions).get_mut(token) {
            *old = password;
        }
    }

    pub fn log_out(&self, token: &str) {
        lock(&self.sessions).remove(token);
    }
}

fn hash(password: &str) -> Result<String> {
    let hash: PasswordHash = Argon2::default()
        .hash_password(password.as_bytes())
        .map_err(|error| anyhow!("パスワードを計算できない: {error}"))?;
    Ok(hash.to_string())
}

/// 終わったものを消し、それでもいっぱいなら、いちばん早く終わるものを消す。
fn make_room<K: Clone + Eq + Hash, V>(
    map: &mut HashMap<K, (V, Instant)>,
    now: Instant,
    max: usize,
) {
    map.retain(|_, (_, end)| *end > now);
    if map.len() >= max
        && let Some(oldest) = map
            .iter()
            .min_by_key(|(_, (_, end))| *end)
            .map(|(key, _)| key.clone())
    {
        map.remove(&oldest);
    }
}

/// IPv6では1台が/64を丸ごと使えるので、その単位で数える。
fn network(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V6(address) => Ipv6Addr::from_bits(address.to_bits() >> 64 << 64).into(),
        address => address,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_a_client_wait_after_failures() {
        let auth = Auth::default();
        let client = |text: &str| text.parse::<IpAddr>().unwrap();
        for _ in 0..MAX_ATTEMPTS {
            auth.attempt(client("2001:db8::1")).unwrap();
        }
        // 同じ/64の中でアドレスを変えても、続きとして数える
        let wait = auth.attempt(client("2001:db8::2")).unwrap_err();
        assert!(wait > WAIT - Duration::from_secs(10) && wait <= WAIT);
        auth.attempt(client("2001:db8:0:1::1")).unwrap();
        auth.attempt(client("192.0.2.1")).unwrap();

        auth.succeeded(client("2001:db8::1"));
        auth.attempt(client("2001:db8::1")).unwrap();
    }

    #[test]
    fn forgets_old_entries() {
        let now = Instant::now();
        let later = |seconds| now + Duration::from_secs(seconds);
        let mut map = HashMap::from([(1, ((), now)), (2, ((), later(2))), (3, ((), later(3)))]);
        make_room(&mut map, now, 3);
        assert_eq!(map.len(), 2);
        make_room(&mut map, now, 2);
        assert!(map.contains_key(&3) && map.len() == 1);
    }

    #[tokio::test]
    async fn verifies_passwords() {
        let auth = Auth::default();
        let hash = auth.hash("correct horse".into()).await.unwrap();
        assert!(
            hash.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"),
            "{hash}"
        );
        assert!(
            auth.verify("correct horse".into(), Some(hash.clone()))
                .await
                .unwrap()
        );
        assert!(!auth.verify("wrong horse".into(), Some(hash)).await.unwrap());
        assert!(!auth.verify("correct horse".into(), None).await.unwrap());
        assert!(
            auth.verify("x".into(), Some("broken".into()))
                .await
                .is_err()
        );
    }

    #[test]
    fn ends_sessions() {
        let auth = Auth::default();
        let login = |password: &str| (1, password.to_owned());
        let [first, second] = ["a", "a"].map(|password| auth.log_in(login(password)).unwrap());
        assert_eq!(first.len(), 64);
        assert_eq!(auth.login("x"), None);
        auth.renew(&second, "b".into());
        assert_eq!(auth.login(&first), Some(login("a")));
        assert_eq!(auth.login(&second), Some(login("b")));
        auth.log_out(&second);
        assert_eq!(auth.login(&second), None);
    }
}
