//! 可唤醒的流：让 imap 库的 IDLE 能被外部打断。
//!
//! imap 库进入 IDLE 时会把 socket 读超时设成 IDLE 时长，期间什么都做不了。
//! 这里把底层的读超时换成短轮询：平时和普通阻塞读一样；有命令要处理
//! （`WakeFlag` 被置位）或 IDLE 到期时返回 WouldBlock，imap 库就会结束 IDLE。
//! 一行数据只读到一半时不会中断，避免把服务器的响应切坏。

use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// 底层连接需要支持设置读超时
pub trait SockTimeout: Read + Write {
    fn sock_read_timeout(&mut self, d: Option<Duration>) -> io::Result<()>;
}

/// IDLE 期间的轮询间隔
const POLL: Duration = Duration::from_millis(250);
/// 一行读到一半时最多等多久（400 × 250ms = 100 秒）
const MAX_MID_LINE_STALL: u32 = 400;

#[derive(Clone, Default)]
pub struct WakeFlag(Arc<AtomicBool>);

impl WakeFlag {
    pub fn set(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    /// 取走标志（读并清零）
    pub fn take(&self) -> bool {
        self.0.swap(false, Ordering::SeqCst)
    }
}

pub struct WakeStream<T> {
    inner: T,
    wake: WakeFlag,
    idle: bool,
    deadline: Option<Instant>,
    mid_line: bool,
    stall: u32,
    command_timeout: Duration,
}

impl<T: SockTimeout> WakeStream<T> {
    pub fn new(inner: T, wake: WakeFlag) -> Self {
        Self {
            inner,
            wake,
            idle: false,
            deadline: None,
            mid_line: false,
            stall: 0,
            command_timeout: super::tls::COMMAND_TIMEOUT,
        }
    }

    pub fn wake(&self) {
        self.wake.set();
    }

    pub fn into_inner(self) -> T {
        self.inner
    }
}

impl<T: SockTimeout> Read for WakeStream<T> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if !self.idle {
            return self.inner.read(buf);
        }
        loop {
            match self.inner.read(buf) {
                Ok(0) => return Ok(0),
                Ok(n) => {
                    self.mid_line = buf[n - 1] != b'\n';
                    self.stall = 0;
                    return Ok(n);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock || e.kind() == io::ErrorKind::TimedOut => {
                    if self.mid_line {
                        // 行没读完，继续等
                        self.stall += 1;
                        if self.stall > MAX_MID_LINE_STALL {
                            return Err(io::Error::new(io::ErrorKind::TimedOut, "响应中断"));
                        }
                    } else {
                        if self.wake.take() {
                            return Err(io::Error::new(io::ErrorKind::WouldBlock, "woken"));
                        }
                        if self.deadline.is_some_and(|d| Instant::now() >= d) {
                            return Err(io::Error::new(io::ErrorKind::TimedOut, "idle deadline"));
                        }
                    }
                }
                Err(e) => return Err(e),
            }
        }
    }
}

impl<T: SockTimeout> Write for WakeStream<T> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

impl<T: SockTimeout> imap::extensions::idle::SetReadTimeout for WakeStream<T> {
    fn set_read_timeout(&mut self, timeout: Option<Duration>) -> imap::Result<()> {
        match timeout {
            Some(d) => {
                self.idle = true;
                self.deadline = Some(Instant::now() + d);
                self.mid_line = false;
                self.stall = 0;
                self.inner.sock_read_timeout(Some(POLL)).map_err(imap::Error::Io)
            }
            None => {
                self.idle = false;
                self.deadline = None;
                let t = self.command_timeout;
                self.inner.sock_read_timeout(Some(t)).map_err(imap::Error::Io)
            }
        }
    }
}
