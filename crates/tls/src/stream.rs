//! Drives a `Client` over a byte transport.

use crate::client::{Client, Error};
use crate::verify::TrustStore;
use alloc::string::String;
use crypto::rand::Rng;

/// A reliable byte stream (a TCP connection).
pub trait Io {
    /// Reads some bytes; 0 means the peer closed.
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, String>;
    fn write_all(&mut self, data: &[u8]) -> Result<(), String>;
}

pub struct TlsStream<T: Io> {
    pub io: T,
    pub client: Client,
    eof: bool,
}

impl<T: Io> TlsStream<T> {
    /// Performs the handshake over `io`.
    pub fn connect(
        io: T,
        host: &str,
        store: Option<&TrustStore>,
        insecure: bool,
        now: i64,
        rng: &mut dyn Rng,
    ) -> Result<TlsStream<T>, Error> {
        let mut s = TlsStream {
            io,
            client: Client::new(host, insecure, now, rng),
            eof: false,
        };
        let mut buf = alloc::vec![0u8; 16 * 1024];
        while !s.client.is_connected() {
            s.flush()?;
            let n = s.io.read(&mut buf).map_err(Error::Io)?;
            if n == 0 {
                return Err(Error::Io(String::from(
                    "the server closed the connection during the TLS handshake",
                )));
            }
            let r = s.client.feed(&buf[..n], store);
            if r.is_err() {
                let _ = s.flush(); // our alert, best effort
            }
            r?;
        }
        s.flush()?;
        Ok(s)
    }

    fn flush(&mut self) -> Result<(), Error> {
        let out = self.client.take_output();
        if !out.is_empty() {
            self.io.write_all(&out).map_err(Error::Io)?;
        }
        Ok(())
    }

    /// Reads decrypted data; 0 at the end of the stream.
    pub fn read(&mut self, buf: &mut [u8]) -> Result<usize, Error> {
        let mut raw = alloc::vec![0u8; 16 * 1024 + 512];
        while self.client.app_pending() == 0 {
            if self.eof || self.client.peer_closed() {
                return Ok(0);
            }
            let n = self.io.read(&mut raw).map_err(Error::Io)?;
            if n == 0 {
                self.eof = true;
                continue;
            }
            self.client.feed(&raw[..n], None)?;
            self.flush()?; // e.g. a KeyUpdate reply
        }
        let data = self.client.take_app(buf.len());
        buf[..data.len()].copy_from_slice(&data);
        Ok(data.len())
    }

    pub fn write_all(&mut self, data: &[u8]) -> Result<(), Error> {
        self.client.write(data)?;
        self.flush()
    }

    /// Sends close_notify.
    pub fn close(&mut self) {
        self.client.close();
        let _ = self.flush();
    }
}
