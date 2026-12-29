#![forbid(unsafe_code)]
use serde::{Deserialize, Serialize};
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    time::Duration,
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
    BufReader::new(stream.take(65536)).read_until(b'\n', &mut buf)?;
    if buf.pop() != Some(b'\n') {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(buf)
}
pub fn call(req: &Request) -> io::Result<String> {
    call_with_timeout(req, Duration::from_secs(3))
}
pub fn call_with_timeout(req: &Request, timeout: Duration) -> io::Result<String> {
    let mut s = UnixStream::connect(state_dir()?.join("tsugu.sock"))?;
    s.set_read_timeout(Some(timeout))?;
    s.set_write_timeout(Some(Duration::from_millis(100)))?;
    let mut bytes = serde_json::to_vec(req)?;
    bytes.push(b'\n');
    if bytes.len() > 65536 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    s.write_all(&bytes)?;
    let response: Option<String> = serde_json::from_slice(&frame(&s)?)?;
    response.ok_or(io::ErrorKind::InvalidData.into())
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
