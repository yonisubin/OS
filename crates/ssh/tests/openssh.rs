//! Interoperability with OpenSSH: the host's `ssh` client against our
//! server, and our client against the host's `sshd`. Skipped (with a
//! message) when the tools are not installed.

use ssh::conn::{Event, Request};
use ssh::keys::{self, Ed25519Key, PublicKey};
use ssh::{Auth, Client, Server};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

fn have(tool: &str) -> bool {
    Command::new("sh")
        .args(["-c", &format!("command -v {tool}")])
        .output()
        .is_ok_and(|o| o.status.success())
}

fn tmp(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn keygen(dir: &Path, name: &str, args: &[&str]) -> PathBuf {
    let f = dir.join(name);
    let ok = Command::new("ssh-keygen")
        .args(["-q", "-N", "", "-C", name, "-f"])
        .arg(&f)
        .args(args)
        .status()
        .unwrap()
        .success();
    assert!(ok, "ssh-keygen {args:?}");
    f
}

struct AllowKeys(Vec<PublicKey>);

impl Auth for AllowKeys {
    fn password(&mut self, _: &str, _: &str) -> bool {
        false
    }
    fn key_allowed(&mut self, user: &str, key: &PublicKey) -> bool {
        user == "tester" && self.0.contains(key)
    }
}

/// Serves one connection: runs no programs, but answers `exec CMD` with
/// "ran: CMD" (and the requests seen) and exit status 3.
fn serve_one(listener: TcpListener, host: Ed25519Key, keys: Vec<PublicKey>) {
    let (mut sock, _) = listener.accept().unwrap();
    sock.set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    let mut s = Server::new(host, rand_seed());
    let mut auth = AllowKeys(keys);
    let mut buf = vec![0u8; 65536];
    let mut seen = Vec::new();
    loop {
        let out = s.take_output();
        if !out.is_empty() {
            sock.write_all(&out).unwrap();
        }
        let n = match sock.read(&mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => n,
        };
        if s.feed(&buf[..n], &mut auth).is_err() {
            let _ = sock.write_all(&s.take_output());
            return;
        }
        while let Some(e) = s.next_event() {
            if let Event::Request(ch, r) = e {
                match r {
                    Request::Exec(cmd) => {
                        let reply = format!("ran: {cmd} [{}]\n", seen.join(" "));
                        s.data(ch, reply.as_bytes());
                        s.ext_data(ch, b"to stderr\n");
                        s.exit_status(ch, 3);
                        s.eof(ch);
                        s.close(ch);
                    }
                    Request::Pty { term, cols, .. } => seen.push(format!("pty:{term}:{cols}")),
                    Request::Env(k, _) => seen.push(format!("env:{k}")),
                    _ => {}
                }
            }
        }
    }
}

fn rand_seed() -> [u8; 32] {
    let mut s = [0u8; 32];
    std::fs::File::open("/dev/urandom")
        .unwrap()
        .read_exact(&mut s)
        .unwrap();
    s
}

#[test]
fn openssh_client_to_our_server() {
    if !have("ssh") || !have("ssh-keygen") {
        eprintln!("note: OpenSSH client not installed; skipping");
        return;
    }
    let dir = tmp("ssh-client-interop");
    let user_keys = [
        ("ed", vec!["-t", "ed25519"], "ssh-ed25519"),
        ("rsa", vec!["-t", "rsa", "-b", "2048"], "rsa-sha2-512"),
        (
            "ec256",
            vec!["-t", "ecdsa", "-b", "256"],
            "ecdsa-sha2-nistp256",
        ),
        (
            "ec384",
            vec!["-t", "ecdsa", "-b", "384"],
            "ecdsa-sha2-nistp384",
        ),
    ];
    let host = Ed25519Key::from_seed(rand_seed(), "host");
    let ciphers = [
        "chacha20-poly1305@openssh.com",
        "aes256-gcm@openssh.com",
        "aes128-gcm@openssh.com",
    ];
    for (i, (name, args, alg)) in user_keys.iter().enumerate() {
        let f = keygen(&dir, name, args);
        let pubtext = std::fs::read_to_string(f.with_extension("pub")).unwrap();
        let (pk, _) = keys::parse_public_line(&pubtext).unwrap();
        let cipher = ciphers[i % ciphers.len()];
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let h = host.clone();
        let t = std::thread::spawn(move || serve_one(listener, h, vec![pk]));
        let out = Command::new("ssh")
            .args(["-F", "/dev/null", "-p", &port.to_string(), "-i"])
            .arg(&f)
            .args([
                "-o",
                "StrictHostKeyChecking=no",
                "-o",
                "UserKnownHostsFile=/dev/null",
                "-o",
                "BatchMode=yes",
                "-o",
                "IdentitiesOnly=yes",
                "-o",
                if std::env::var("SSH_DEBUG").is_ok() {
                    "LogLevel=DEBUG3"
                } else {
                    "LogLevel=ERROR"
                },
                "-o",
                &format!("PubkeyAcceptedAlgorithms={alg}"),
                "-o",
                "SendEnv=LANG",
                "-c",
                cipher,
                "-tt",
                "tester@127.0.0.1",
                "hello world",
            ])
            .env("LANG", "C.UTF-8")
            .output()
            .unwrap();
        t.join().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            out.status.code(),
            Some(3),
            "{name} {cipher}: {stdout} {stderr}"
        );
        assert!(stdout.contains("ran: hello world"), "{name}: {stdout}");
        assert!(
            stdout.contains("pty:"),
            "{name}: pty request missing: {stdout}"
        );
        assert!(stdout.contains("env:LANG"), "{name}: {stdout}");
        assert!(stderr.contains("to stderr") || stdout.contains("to stderr"));
    }
}

#[test]
fn openssh_rejects_wrong_key() {
    if !have("ssh") || !have("ssh-keygen") {
        return;
    }
    let dir = tmp("ssh-client-reject");
    let f = keygen(&dir, "ed", &["-t", "ed25519"]);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let host = Ed25519Key::from_seed(rand_seed(), "host");
    let other = Ed25519Key::from_seed([4; 32], "").public_key();
    let t = std::thread::spawn(move || serve_one(listener, host, vec![other]));
    let out = Command::new("ssh")
        .args(["-F", "/dev/null", "-p", &port.to_string(), "-i"])
        .arg(&f)
        .args([
            "-o",
            "StrictHostKeyChecking=no",
            "-o",
            "UserKnownHostsFile=/dev/null",
            "-o",
            "BatchMode=yes",
            "-o",
            "IdentitiesOnly=yes",
            "tester@127.0.0.1",
            "true",
        ])
        .output()
        .unwrap();
    t.join().unwrap();
    assert_eq!(out.status.code(), Some(255));
    assert!(String::from_utf8_lossy(&out.stderr).contains("Permission denied"));
}

/// Drives a client over a TCP stream until `done` says so.
fn drive(sock: &mut TcpStream, c: &mut Client, mut step: impl FnMut(&mut Client, Event) -> bool) {
    let mut buf = vec![0u8; 65536];
    loop {
        let out = c.take_output();
        if !out.is_empty() {
            sock.write_all(&out).unwrap();
        }
        let mut done = false;
        while let Some(e) = c.next_event() {
            done |= step(c, e);
        }
        if done {
            let out = c.take_output();
            let _ = sock.write_all(&out);
            return;
        }
        let out = c.take_output();
        if !out.is_empty() {
            sock.write_all(&out).unwrap();
            continue;
        }
        let n = sock.read(&mut buf).unwrap();
        assert!(n > 0, "server closed the connection");
        c.feed(&buf[..n]).unwrap();
    }
}

#[test]
fn our_client_to_openssh_server() {
    let root = unsafe_is_root();
    if !have("sshd") || !have("ssh-keygen") || !root {
        eprintln!("note: sshd not installed or not running as root; skipping");
        return;
    }
    let dir = tmp("ssh-server-interop");
    let hostkey = keygen(&dir, "host", &["-t", "ed25519"]);
    let me = Ed25519Key::from_seed(rand_seed(), "me");
    let auth_keys = dir.join("authorized_keys");
    std::fs::write(&auth_keys, me.public_line() + "\n").unwrap();
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let config = dir.join("sshd_config");
    std::fs::write(
        &config,
        format!(
            "Port {port}\nListenAddress 127.0.0.1\nHostKey {}\nAuthorizedKeysFile {}\n\
             PermitRootLogin yes\nStrictModes no\nUsePAM no\nPidFile none\n\
             PasswordAuthentication no\nKbdInteractiveAuthentication no\n",
            hostkey.display(),
            auth_keys.display()
        ),
    )
    .unwrap();
    let _ = std::fs::create_dir_all("/run/sshd");
    let mut sshd = Command::new(which("sshd"))
        .args(["-D", "-e", "-f"])
        .arg(&config)
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let mut sock = None;
    for _ in 0..50 {
        if let Ok(s) = TcpStream::connect(("127.0.0.1", port)) {
            sock = Some(s);
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut sock = sock.expect("sshd did not start");
    sock.set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    let user = std::env::var("USER").unwrap_or_else(|_| "root".into());
    let mut c = Client::new(&user, rand_seed());
    let mut out = Vec::new();
    let mut status = None;
    let mut ch = 0;
    drive(&mut sock, &mut c, |c, e| {
        match e {
            Event::AuthReady => c.auth_publickey(&me),
            Event::AuthOk => {
                ch = c.open_session();
                c.request(ch, &Request::Exec("echo interop; exit 4".into()), true);
            }
            Event::AuthFailed(m) => panic!("authentication failed: {m:?}"),
            Event::Data(_, d) => out.extend(d),
            Event::ExitStatus(_, code) => status = Some(code),
            Event::Eof(id) => c.close(id),
            Event::Closed(_) => return true,
            _ => {}
        }
        false
    });
    let _ = sshd.kill();
    let _ = sshd.wait();
    // The host key the client saw is the one in the sshd key file.
    let pubtext = std::fs::read_to_string(hostkey.with_extension("pub")).unwrap();
    let (hk, _) = keys::parse_public_line(&pubtext).unwrap();
    assert_eq!(c.host_key(), Some(hk));
    assert_eq!(String::from_utf8_lossy(&out), "interop\n");
    assert_eq!(status, Some(4));
}

fn which(tool: &str) -> String {
    let o = Command::new("sh")
        .args(["-c", &format!("command -v {tool}")])
        .output()
        .unwrap();
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

fn unsafe_is_root() -> bool {
    Command::new("id")
        .arg("-u")
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "0")
}
