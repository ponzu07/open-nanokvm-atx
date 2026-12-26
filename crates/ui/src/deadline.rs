//! ソケットを読む期限。1回ごとの長さだけを決めると、少しずつ送る相手をいつまでも待ってしまう。

use std::{
    io::{self, ErrorKind, Read},
    os::fd::AsFd,
    time::{Duration, Instant},
};

use rustix::net::sockopt::{Timeout, set_socket_timeout};

pub struct Deadline<S> {
    socket: S,
    end: Instant,
}

impl<S> Deadline<S> {
    pub fn new(socket: S, limit: Duration) -> Self {
        let end = Instant::now() + limit;
        Self { socket, end }
    }
}

impl<S: Read + AsFd> Read for Deadline<S> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let left = self.end.saturating_duration_since(Instant::now());
        // カーネルは、0を「いつまでも待つ」と読む
        if left.is_zero() {
            return Err(ErrorKind::TimedOut.into());
        }
        set_socket_timeout(&self.socket, Timeout::Recv, Some(left))?;
        self.socket.read(buffer)
    }
}
