//! PCで動くSipeedのアプリ(kvmhostinfo)への応答。
//!
//! アプリは2秒ごとに報告を送り、100ミリ秒以内に「HB」が返ると、PCのカーソルを隠す。
//! 最後のHBから10秒たつと戻す。誰かが映像を見ている間だけ返せば、使っている間だけ隠れる。
//!
//! LANの誰でも送れるので、報告の中身は使わず、正しい形のものにだけ答える。
//! 相手に分かるのは、誰かが見ているかどうかだけになる。

use std::{
    io,
    net::{Ipv4Addr, UdpSocket},
    time::{Duration, Instant},
};

pub const ADDRESS: (Ipv4Addr, u16) = (Ipv4Addr::UNSPECIFIED, 65502);

const MAGIC: u32 = 0x4b56_4d10;

/// 多く届いても、見ている人がいるかを映像プログラムに聞くのは、この間隔までにする。
const REFRESH: Duration = Duration::from_secs(1);

pub fn serve(socket: &UdpSocket, watched: impl Fn() -> bool) -> io::Result<()> {
    let mut packet = [0; 2048];
    let mut known: Option<(Instant, bool)> = None;
    loop {
        let (length, application) = socket.recv_from(&mut packet)?;
        if !is_report(&packet[..length]) {
            continue;
        }
        let fresh = known.filter(|(at, _)| at.elapsed() < REFRESH);
        let (_, watched) = *known.insert(fresh.unwrap_or_else(|| (Instant::now(), watched())));
        if watched {
            // 届かなくても、次の報告にまた答える
            let _ = socket.send_to(b"HB", application);
        }
    }
}

/// 目印、番号、長さ、JSON、JSONのCRC-32。数はどれも32ビットのビッグエンディアン。
fn is_report(packet: &[u8]) -> bool {
    let Some((header, rest)) = packet.split_first_chunk::<12>() else {
        return false;
    };
    let Some((json, crc)) = rest.split_last_chunk::<4>() else {
        return false;
    };
    let number = |at: usize| u32::from_be_bytes([0, 1, 2, 3].map(|i| header[at + i]));
    number(0) == MAGIC
        && number(8) as usize == json.len()
        && u32::from_be_bytes(*crc) == crc32fast::hash(json)
}

#[cfg(test)]
mod tests {
    use std::{
        cell::Cell,
        sync::atomic::{AtomicBool, Ordering},
        thread,
    };

    use super::*;

    /// アプリの1.0.0-alphaと同じ形の報告。
    fn report() -> Vec<u8> {
        let json = br#"{"factor":100,"cpu_usage":1234,"gpu_usage":0,"mem_usage":5678}"#;
        let mut packet = Vec::new();
        packet.extend(MAGIC.to_be_bytes());
        packet.extend(0_u32.to_be_bytes());
        packet.extend((json.len() as u32).to_be_bytes());
        packet.extend(json);
        packet.extend(crc32fast::hash(json).to_be_bytes());
        packet
    }

    /// 答えるプログラムを動かし、その番地につないだソケットを返す。
    fn start(watched: impl Fn() -> bool + Send + 'static) -> UdpSocket {
        let program = UdpSocket::bind("127.0.0.1:0").unwrap();
        let application = UdpSocket::bind("127.0.0.1:0").unwrap();
        application.connect(program.local_addr().unwrap()).unwrap();
        application
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        thread::spawn(move || serve(&program, watched));
        application
    }

    fn answer(application: &UdpSocket, packet: &[u8]) -> Option<Vec<u8>> {
        application.send(packet).unwrap();
        let mut answer = [0; 64];
        let length = application.recv(&mut answer).ok()?;
        Some(answer[..length].to_vec())
    }

    #[test]
    fn answers_only_while_somebody_watches() {
        static WATCHED: AtomicBool = AtomicBool::new(false);
        let application = start(|| WATCHED.load(Ordering::Relaxed));
        assert_eq!(answer(&application, &report()), None);
        WATCHED.store(true, Ordering::Relaxed);
        thread::sleep(REFRESH);
        assert_eq!(answer(&application, &report()).unwrap(), b"HB");
    }

    #[test]
    fn anything_else_gets_no_answer() {
        let application = start(|| true);
        let good = report();
        let mut wrong = vec![
            Vec::new(),
            b"HB".to_vec(),
            vec![0; 2000],
            [&good[..], b"x"].concat(),
        ];
        wrong.extend((0..good.len()).map(|length| good[..length].to_vec()));
        // 番号(4から7)のほかは、どこが1ビット違っても受け付けない
        for at in (0..4).chain(8..good.len()) {
            let mut packet = good.clone();
            packet[at] ^= 1;
            wrong.push(packet);
        }
        for packet in wrong {
            assert!(!is_report(&packet), "{packet:02x?}");
        }
        assert_eq!(answer(&application, &[0; 81]), None);
        assert_eq!(answer(&application, &good).unwrap(), b"HB");
    }

    #[test]
    fn a_flood_asks_the_video_program_once() {
        let asked = Cell::new(0);
        let program = UdpSocket::bind("127.0.0.1:0").unwrap();
        program
            .set_read_timeout(Some(Duration::from_millis(50)))
            .unwrap();
        let application = UdpSocket::bind("127.0.0.1:0").unwrap();
        for _ in 0..100 {
            application
                .send_to(&report(), program.local_addr().unwrap())
                .unwrap();
        }
        let watched = || {
            asked.set(asked.get() + 1);
            true
        };
        assert!(serve(&program, watched).is_err());
        assert_eq!(asked.get(), 1);
    }
}
