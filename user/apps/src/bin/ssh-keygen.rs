//! ssh-keygen: create and inspect SSH keys.
//!
//! Usage: ssh-keygen [-t ed25519] [-f FILE] [-N ''] [-C COMMENT] [-q]
//!        ssh-keygen -l -f FILE
//!        ssh-keygen -y -f FILE
//!        ssh-keygen -A
//!
//! Creates an Ed25519 key pair in FILE (default ~/.ssh/id_ed25519) and
//! FILE.pub, in the OpenSSH formats. Keys have no passphrase: -N must be
//! empty. -l prints the fingerprint of a public or private key file, -y
//! prints the public key of a private key file, and -A creates the host
//! key /etc/ssh/ssh_host_ed25519_key if it is missing.
#![no_std]
#![no_main]

use apps::sshutil;
#[allow(unused_imports)]
use apps::*;
use ssh::keys::{self, Ed25519Key};
use ulib::prelude::*;

fn public_of(path: &str) -> Result<(ssh::PublicKey, String), String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    if text.contains("PRIVATE KEY") {
        let k = Ed25519Key::from_pem(&text).map_err(|e| format!("{path}: {e}"))?;
        return Ok((k.public_key(), k.comment.clone()));
    }
    keys::parse_public_line(text.lines().next().unwrap_or(""))
        .ok_or_else(|| format!("{path}: not a public key file"))
}

#[no_mangle]
pub fn main() -> i32 {
    let (opts, _) = match getopt(env::args(), "t:f:N:C:b:lyAq") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("ssh-keygen: {e}");
            return 1;
        }
    };
    let mut file: Option<String> = None;
    let mut comment = format!(
        "{}@{}",
        env::var("USER").unwrap_or("root"),
        sshutil::hostname()
    );
    let (mut list, mut print_pub, mut host, mut quiet) = (false, false, false, false);
    for (o, v) in opts {
        match o {
            't' if v != "ed25519" => {
                eprintln!("ssh-keygen: unsupported key type {v} (only ed25519)");
                return 1;
            }
            'N' if !v.is_empty() => {
                eprintln!("ssh-keygen: passphrases are not supported; use -N ''");
                return 1;
            }
            'f' => file = Some(v),
            'C' => comment = v,
            'l' => list = true,
            'y' => print_pub = true,
            'A' => host = true,
            'q' => quiet = true,
            _ => {}
        }
    }
    if host {
        if fs::exists(sshutil::HOST_KEY) {
            return 0;
        }
        return match sshutil::host_key(sshutil::HOST_KEY) {
            Ok(_) => {
                println!("ssh-keygen: generating new host keys: ED25519");
                0
            }
            Err(e) => {
                eprintln!("ssh-keygen: {e}");
                1
            }
        };
    }
    let home = env::var("HOME").unwrap_or("/");
    let path = file.unwrap_or_else(|| format!("{home}/.ssh/id_ed25519"));
    if list || print_pub {
        let r = if print_pub {
            sshutil::load_key(&path).map(|k| println!("{}", k.public_line()))
        } else {
            public_of(&path).map(|(k, c)| {
                let c = if c.is_empty() {
                    String::from("no comment")
                } else {
                    c
                };
                println!("256 {} {c} (ED25519)", k.fingerprint())
            })
        };
        return match r {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("ssh-keygen: {e}");
                1
            }
        };
    }
    if fs::exists(&path) {
        eprintln!("ssh-keygen: {path} already exists");
        return 1;
    }
    let dir = fs::dirname(&path);
    if !dir.is_empty() && !fs::is_dir(dir) {
        if let Err(e) = fs::mkdir(dir, 0o700) {
            eprintln!("ssh-keygen: {dir}: {e}");
            return 1;
        }
    }
    if !quiet {
        println!("Generating public/private ed25519 key pair.");
    }
    let key = Ed25519Key::from_seed(sshutil::seed(), &comment);
    if let Err(e) = sshutil::save_key(&key, &path) {
        eprintln!("ssh-keygen: {e}");
        return 1;
    }
    if !quiet {
        println!("Your identification has been saved in {path}");
        println!("Your public key has been saved in {path}.pub");
        println!("The key fingerprint is:");
        println!("{} {comment}", key.public_key().fingerprint());
    }
    0
}
