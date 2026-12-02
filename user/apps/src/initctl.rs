//! Talking to init over its control socket (/run/initctl).

use alloc::string::String;
use ulib::net::{self, Addr, Stream};

pub const CONTROL: &str = "/run/initctl";

/// The reply's status line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Ok,
    Err,
    /// `status` of a service that is not running.
    Stopped,
}

/// Sends one request; returns the status and the rest of the reply.
pub fn request(req: &str) -> Result<(Status, String), String> {
    let s = Stream::connect(&Addr::Unix(String::from(CONTROL)))
        .map_err(|e| alloc::format!("cannot reach init ({CONTROL}): {e}"))?;
    s.write_all(alloc::format!("{req}\n").as_bytes())
        .map_err(|e| alloc::format!("{e}"))?;
    let _ = net::shutdown(s.0, abi::net::SHUT_WR);
    let data = s.read_to_end().map_err(|e| alloc::format!("{e}"))?;
    let text = String::from_utf8_lossy(&data).into_owned();
    let (head, rest) = text.split_once('\n').unwrap_or((text.as_str(), ""));
    let st = match head {
        "OK" => Status::Ok,
        "STOPPED" => Status::Stopped,
        _ => Status::Err,
    };
    Ok((st, String::from(rest)))
}
