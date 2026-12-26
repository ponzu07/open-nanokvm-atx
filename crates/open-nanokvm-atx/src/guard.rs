//! 起動したリリースが使えるかを見届け、次に起動する側を決める。systemdのサービスとして動く。
//!
//! まだログインのないリリースは、15分以内にログインがなければ、前に動いていたものに戻す。
//! ログインのあったリリースは、15分たったときにサーバーが応答し、LANがつながったかログインが
//! あれば、そのあと落ちても、もう一度起動させる。そうでなければ純正に移る。

use std::{
    fs::{self, File, Permissions},
    io::{self, Read, Write},
    net::{Ipv4Addr, TcpStream},
    os::unix::{
        fs::{PermissionsExt, chown},
        net::UnixStream,
    },
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use layout::image::Kind;

use crate::{
    flags::{Next, Slot},
    machine::{Machine, RUN},
};

const LIMIT: f64 = 15.0 * 60.0;
/// サーバーの応答を待つ長さ。
const PATIENCE: Option<Duration> = Some(Duration::from_secs(5));
/// PiKVMのポート。公式のサーバーも、変えなければこれを使う。テストでは、手元で動いているものに当たらない番号にする。
const PORT: u16 = if cfg!(test) { 9 } else { 80 };

impl Machine {
    pub fn guard(&self) -> Result<()> {
        self.make_login_mark()?;
        while self.uptime()? < LIMIT {
            self.watch()?;
            thread::sleep(Duration::from_secs(1));
        }
        self.judge()
    }

    /// 空のファイル。サーバーが、最初のログインのときに1バイト書く。
    pub fn make_login_mark(&self) -> Result<()> {
        let mark = self.login_mark();
        // もうログインがあったなら、見張りを起動し直しても、その印を残す
        let mut open = File::options();
        open.create(true)
            .append(true)
            .open(&mark)
            .context("login")?;
        // PiKVMのログインは、kvmdという利用者で動く
        let groups = self.text("/etc/group")?;
        let kvmd = groups.lines().find_map(|line| line.strip_prefix("kvmd:"));
        if let Some(id) = kvmd.and_then(|line| line.split(':').nth(1)) {
            chown(&mark, None, Some(id.parse().context("/etc/group")?))?;
        }
        Ok(fs::set_permissions(&mark, Permissions::from_mode(0o660))?)
    }

    pub fn watch(&self) -> Result<()> {
        if self.has_login()? {
            self.confirm()?;
        }
        if !self.answered().exists() && self.server_answers() {
            File::create(self.answered())?;
        }
        Ok(())
    }

    /// 15分たったときに、一度だけ決める。
    pub fn judge(&self) -> Result<()> {
        let logged_in = self.has_login()?;
        if logged_in {
            self.confirm()?;
        }
        if !self.is_confirmed()? {
            println!("15分以内にログインがなかった。前に動いていたものに戻る");
            return self.restart();
        }
        let links = self.text("/sys/class/net/eth0/carrier_up_count");
        let was_linked = links.is_ok_and(|links| links.trim() != "0");
        if (logged_in || was_linked) && self.server_answers_soon() {
            return self.set_next(Next {
                slot: self.own_slot()?,
                trial: false,
            });
        }
        println!("LANにつながらないか、サーバーが応答しない。純正に移る");
        self.leave_for(Next {
            slot: self.stock_slot()?,
            trial: false,
        })?;
        self.restart()
    }

    /// 再起動の前に、次に起動する側をレジスターに書く。`guard`が失敗したときは呼ばれないので、
    /// 起動の途中で落ちたときと同じになる。
    pub fn guard_stop(&self) -> Result<()> {
        if let Some(next) = self.next()? {
            return self.set_next(next);
        }
        let slot = if !self.is_confirmed()? {
            // 前に動いていたもの。ほかにログインのあったリリースがなければ、純正
            if self.tf_a(Slot::A)? == Some(Kind::Ours) && self.usual()?.is_some() {
                Slot::A
            } else {
                self.stock_slot()?
            }
        } else if self.answered().exists() {
            self.own_slot()?
        } else {
            // サーバーが動く前に再起動した。落ちたときと同じに扱い、これを繰り返すリリースに居続けない
            return Ok(());
        };
        self.set_next(Next { slot, trial: false })
    }

    fn login_mark(&self) -> PathBuf {
        self.path(RUN).join("login")
    }

    fn has_login(&self) -> Result<bool> {
        Ok(fs::metadata(self.login_mark()).context("login")?.len() > 0)
    }

    /// サーバーが、起動してから一度は応答した印。
    fn answered(&self) -> PathBuf {
        self.path(RUN).join("answered")
    }

    fn uptime(&self) -> Result<f64> {
        let text = self.text("/proc/uptime")?;
        let seconds = text.split(' ').next().unwrap_or_default();
        seconds.parse().context("/proc/uptime")
    }

    /// ちょうど再起動しているだけのサーバーを、1分まで待つ。
    fn server_answers_soon(&self) -> bool {
        let limit = Duration::from_secs(if cfg!(test) { 0 } else { 60 });
        let start = Instant::now();
        while !self.server_answers() {
            if start.elapsed() > limit {
                return false;
            }
            thread::sleep(Duration::from_secs(1));
        }
        true
    }

    /// 公式のサーバーは、httpsだけを使う設定でも、httpsに案内するためにhttpのポートを開ける。
    fn server_answers(&self) -> bool {
        let settings = self.text("/etc/kvm/server.yaml").unwrap_or_default();
        let mut ports = settings
            .lines()
            .filter_map(|line| line.trim().strip_prefix("http:"));
        let port = ports.next().and_then(|port| port.trim().parse().ok());
        let port_answers = [port.unwrap_or(PORT), PORT]
            .into_iter()
            .any(|port| port_answers(port).unwrap_or(false));
        let choice = self.text("/etc/open-nanokvm-atx/server.txt");
        let is_pikvm = choice.is_ok_and(|choice| choice.trim() == "pikvm");
        // PiKVMのnginxは、中のkvmdが止まっていても、httpsへの案内だけはする
        port_answers && (!is_pikvm || self.kvmd_answers().unwrap_or(false))
    }

    fn kvmd_answers(&self) -> io::Result<bool> {
        let kvmd = UnixStream::connect(self.path("/run/kvmd/kvmd.sock"))?;
        kvmd.set_read_timeout(PATIENCE)?;
        kvmd.set_write_timeout(PATIENCE)?;
        answers(kvmd)
    }
}

fn port_answers(port: u16) -> io::Result<bool> {
    let server = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
    server.set_read_timeout(PATIENCE)?;
    server.set_write_timeout(PATIENCE)?;
    answers(server)
}

/// 5xxは、中のプログラムが動いていないときの、中継の応答。
fn answers(mut server: impl Read + Write) -> io::Result<bool> {
    server.write_all(b"GET / HTTP/1.0\r\n\r\n")?;
    let mut start = [0; 10];
    server.read_exact(&mut start)?;
    Ok(start.starts_with(b"HTTP/1.") && start[9] != b'5')
}
