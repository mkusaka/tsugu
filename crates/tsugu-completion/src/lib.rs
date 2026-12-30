#![forbid(unsafe_code)]
use rustix::event::{poll, PollFd, PollFlags, Timespec};
use serde::{Deserialize, Serialize};
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    time::{Duration, Instant},
};

pub fn state_dir() -> io::Result<PathBuf> {
    std::env::var_os("TSUGU_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".tsugu")))
        .ok_or(io::ErrorKind::NotFound.into())
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Request {
    pub op: String,
    pub scope: String,
    pub language: String,
    pub prefix: String,
    pub suffix: String,
    pub value: String,
    pub symbols: String,
    pub context: String,
}
pub fn frame(stream: &UnixStream) -> io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    BufReader::new(stream.take(FRAME_LIMIT as u64)).read_until(b'\n', &mut buf)?;
    if buf.pop() != Some(b'\n') {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(buf)
}
pub fn call(req: &Request) -> io::Result<String> {
    call_with_timeout(req, Duration::from_secs(3))
}
pub fn call_with_timeout(req: &Request, timeout: Duration) -> io::Result<String> {
    call_cancellable(req, timeout, &|| false)
}

const FRAME_LIMIT: usize = 65536;
const POLL_INTERVAL: Duration = Duration::from_millis(10);

fn budget(deadline: Instant, cancelled: &dyn Fn() -> bool) -> io::Result<Duration> {
    if cancelled() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(io::ErrorKind::TimedOut.into());
    }
    Ok(left.min(POLL_INTERVAL))
}

/// One request per socket. Dropping the stream on cancellation also signals
/// disconnect to the daemon. The deadline never restarts on partial I/O.
/// A full listener queue must not pin the sole IME worker. Bound connection
/// setup to one cancellation interval and drop any unfinished connection.
pub fn call_cancellable(
    req: &Request,
    timeout: Duration,
    cancelled: &dyn Fn() -> bool,
) -> io::Result<String> {
    let deadline = Instant::now()
        .checked_add(timeout)
        .ok_or(io::ErrorKind::InvalidInput)?;
    budget(deadline, cancelled)?;
    let mut bytes = serde_json::to_vec(req)?;
    bytes.push(b'\n');
    if bytes.len() > FRAME_LIMIT {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let address = socket2::SockAddr::unix(state_dir()?.join("tsugu.sock"))?;
    let socket = socket2::Socket::new(socket2::Domain::UNIX, socket2::Type::STREAM, None)?;
    socket.connect_timeout(&address, budget(deadline, cancelled)?)?;
    let stream = UnixStream::from(std::os::fd::OwnedFd::from(socket));
    exchange(&stream, &bytes, deadline, cancelled)
}

// Poll only on backpressure. A peer can close after writing a complete
// response while unread bytes are still queued. In particular, do not set
// socket timeout options between reads on a disconnected Darwin stream.
fn wait_io(
    stream: &UnixStream,
    events: PollFlags,
    error: io::Error,
    deadline: Instant,
    cancelled: &dyn Fn() -> bool,
) -> io::Result<()> {
    match error.kind() {
        io::ErrorKind::Interrupted => return Ok(()),
        io::ErrorKind::WouldBlock => {}
        _ => return Err(error),
    }
    let wait = budget(deadline, cancelled)?;
    let timeout = Timespec::try_from(wait).map_err(|_| io::ErrorKind::InvalidInput)?;
    // A hangup can accompany data. Always retry the original operation
    // after checking cancellation, including on timeout or interrupt.
    match poll(&mut [PollFd::new(stream, events)], Some(&timeout)) {
        Ok(_) | Err(rustix::io::Errno::INTR) => Ok(()),
        Err(e) => Err(e.into()),
    }
}

fn exchange(
    mut stream: &UnixStream,
    mut remaining: &[u8],
    deadline: Instant,
    cancelled: &dyn Fn() -> bool,
) -> io::Result<String> {
    stream.set_nonblocking(true)?;
    let write_deadline = deadline.min(Instant::now() + Duration::from_millis(100));
    while !remaining.is_empty() {
        budget(write_deadline, cancelled)?;
        match stream.write(remaining) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => remaining = &remaining[n..],
            Err(e) => wait_io(stream, PollFlags::OUT, e, write_deadline, cancelled)?,
        }
    }
    let frame = read_frame(stream, deadline, cancelled)?;
    let response: Option<String> = serde_json::from_slice(&frame)?;
    budget(deadline, cancelled)?;
    response.ok_or(io::ErrorKind::InvalidData.into())
}

/// Read one request within the absolute budget measured from accept,
/// including time spent waiting for a server worker. Leave the socket
/// nonblocking for cancellation checks during inference.
pub fn request_frame(stream: &UnixStream, deadline: Instant) -> io::Result<Vec<u8>> {
    stream.set_nonblocking(true)?;
    read_frame(stream, deadline, &|| false)
}

fn read_frame(
    mut stream: &UnixStream,
    deadline: Instant,
    cancelled: &dyn Fn() -> bool,
) -> io::Result<Vec<u8>> {
    let mut chunk = [0; 4096];
    let mut frame = Vec::new();
    while frame.len() < FRAME_LIMIT {
        budget(deadline, cancelled)?;
        let limit = chunk.len().min(FRAME_LIMIT - frame.len());
        let n = match stream.read(&mut chunk[..limit]) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                wait_io(stream, PollFlags::IN, e, deadline, cancelled)?;
                continue;
            }
        };
        if let Some(end) = chunk[..n].iter().position(|b| *b == b'\n') {
            if end + 1 != n {
                return Err(io::ErrorKind::InvalidData.into());
            }
            frame.extend_from_slice(&chunk[..end]);
            budget(deadline, cancelled)?;
            return Ok(frame);
        }
        frame.extend_from_slice(&chunk[..n]);
    }
    Err(io::ErrorKind::InvalidData.into())
}

pub fn request(scope: &str, language: &str, prefix: &str, suffix: &str) -> io::Result<String> {
    call(&Request {
        op: "complete".into(),
        scope: scope.into(),
        language: language.into(),
        prefix: prefix.into(),
        suffix: suffix.into(),
        ..Default::default()
    })
}
#[cfg(feature = "daemon")]
pub mod code;
#[cfg(feature = "daemon")]
pub mod memory;

#[cfg(test)]
mod ipc_tests {
    use super::*;
    use std::cell::Cell;
    use std::thread;

    #[test]
    fn request_budget_includes_queue_time_and_partial_reads() {
        let (stream, mut peer) = UnixStream::pair().unwrap();
        peer.write_all(b"part").unwrap();
        let deadline = Instant::now() + Duration::from_millis(30);
        let err = request_frame(&stream, deadline).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(Instant::now() >= deadline);
        peer.write_all(b"late\n").unwrap();
        let err = request_frame(&stream, deadline).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn request_frame_enforces_wire_limit_and_preserves_utf8() {
        for size in [FRAME_LIMIT - 1, FRAME_LIMIT] {
            let (stream, mut peer) = UnixStream::pair().unwrap();
            let mut data = vec![b'a'; size];
            data[4095..4098].copy_from_slice("字".as_bytes());
            let mut message = data.clone();
            message.push(b'\n');
            let writer = thread::spawn(move || peer.write_all(&message));
            let got = request_frame(&stream, Instant::now() + Duration::from_secs(3));
            drop(stream);
            let sent = writer.join().unwrap();
            if size == FRAME_LIMIT {
                assert_eq!(got.unwrap_err().kind(), io::ErrorKind::InvalidData);
            } else {
                sent.unwrap();
                assert_eq!(got.unwrap(), data);
            }
        }
    }

    #[test]
    fn reject_before_connect() {
        let mut req = Request::default();
        let call = |r: &Request, ms, cancelled| {
            call_cancellable(r, Duration::from_millis(ms), &|| cancelled)
                .unwrap_err()
                .kind()
        };
        assert_eq!(call(&req, 100, true), io::ErrorKind::Interrupted);
        assert_eq!(call(&req, 0, false), io::ErrorKind::TimedOut);
        req.prefix = "x".repeat(FRAME_LIMIT);
        assert_eq!(call(&req, 100, false), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn abort_stalled_response_and_disconnect() {
        let (stream, mut peer) = UnixStream::pair().unwrap();
        peer.write_all(b"\"incomplete").unwrap();
        let start = Instant::now();
        let error = exchange(&stream, b"q", start + Duration::from_secs(5), &|| {
            start.elapsed() >= Duration::from_millis(25)
        })
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert!(start.elapsed() < Duration::from_secs(2));
        drop(stream);
        let mut request = Vec::new();
        peer.read_to_end(&mut request).unwrap();
        assert_eq!(request, b"q");
    }

    #[test]
    fn abort_write_to_full_socket() {
        let (mut stream, _peer) = UnixStream::pair().unwrap();
        stream.set_nonblocking(true).unwrap();
        loop {
            match stream.write(&[0; 4096]) {
                Ok(n) if n > 0 => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                _ => panic!("could not saturate the socket"),
            }
        }
        stream.set_nonblocking(false).unwrap();
        let start = Instant::now();
        let error = exchange(
            &stream,
            &[1; FRAME_LIMIT],
            start + Duration::from_secs(5),
            &|| start.elapsed() >= Duration::from_millis(25),
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn cancellation_after_read_rejects_complete_response() {
        let (stream, mut peer) = UnixStream::pair().unwrap();
        peer.write_all(b"\"late\"\n").unwrap();
        let calls = Cell::new(0);
        let error = exchange(
            &stream,
            b"",
            Instant::now() + Duration::from_secs(2),
            &|| {
                calls.set(calls.get() + 1);
                calls.get() > 1
            },
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    }

    #[test]
    fn slow_progress_does_not_extend_deadline() {
        let (stream, mut peer) = UnixStream::pair().unwrap();
        let writer = thread::spawn(move || {
            while peer.write_all(b"x").is_ok() {
                thread::sleep(Duration::from_millis(4));
            }
        });
        let error = exchange(
            &stream,
            b"",
            Instant::now() + Duration::from_millis(50),
            &|| false,
        )
        .unwrap_err();
        drop(stream);
        writer.join().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn drain_buffered_reply_after_peer_exit() {
        for bytes in [b"\"ok\"\n".as_slice(), b"\"ok"] {
            let (stream, mut peer) = UnixStream::pair().unwrap();
            peer.write_all(bytes).unwrap();
            drop(peer);
            let reply = exchange(
                &stream,
                b"",
                Instant::now() + Duration::from_secs(1),
                &|| false,
            );
            if bytes.ends_with(b"\n") {
                assert_eq!(reply.unwrap(), "ok");
            } else {
                assert_eq!(reply.unwrap_err().kind(), io::ErrorKind::InvalidData);
            }
        }
    }

    #[test]
    fn bounded_frame_survives_fragmented_utf8() {
        let roundtrip = |bytes: Vec<u8>| {
            let (stream, mut peer) = UnixStream::pair().unwrap();
            let writer = thread::spawn(move || {
                for chunk in bytes.chunks(1024) {
                    if peer.write_all(chunk).is_err() {
                        break;
                    }
                }
            });
            let result = exchange(
                &stream,
                b"",
                Instant::now() + Duration::from_secs(5),
                &|| false,
            );
            drop(stream);
            writer.join().unwrap();
            result
        };
        // Including the opening quote puts the first UTF-8 byte at offset
        // 4095, across both the writer and reader chunk boundaries.
        let expected = format!("{}語{}", "x".repeat(4094), "y".repeat(FRAME_LIMIT - 4100));
        let bytes = format!("\"{expected}\"\n").into_bytes();
        assert_eq!(bytes.len(), FRAME_LIMIT);
        assert_eq!(roundtrip(bytes).unwrap(), expected);
        for bytes in [
            b"\"partial".to_vec(),
            b"null\n".to_vec(),
            vec![b'x'; FRAME_LIMIT + 1],
        ] {
            assert_eq!(
                roundtrip(bytes).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
        }
    }
}
