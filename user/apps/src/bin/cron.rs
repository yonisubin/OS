//! cron: run scheduled commands.
//!
//! Usage: cron [-f] [-s SECONDS]
//!
//! Runs the jobs of /etc/crontab (`MIN HOUR DAY MONTH WEEKDAY USER
//! COMMAND`) and of each user's crontab in /var/spool/cron (`crontab -e`;
//! no user field) when their schedule matches, and the one-shot jobs
//! queued with `at`. Commands run with /bin/sh as their user; their output
//! is appended to /var/log/cron.log and each start is logged to syslog.
//! Times are UTC. -s makes a minute last SECONDS seconds (for testing).
//! -f is accepted for compatibility (cron always stays in the foreground;
//! init runs it as a service).
#![no_std]
#![no_main]

use apps::cronspec::{parse_crontab, Job};
#[allow(unused_imports)]
use apps::*;
use apps::{atspool, syslog, users};
use ulib::prelude::*;
use ulib::time;

const SPOOL: &str = "/var/spool/cron";
const LOG: &str = "/var/log/cron.log";

/// The (possibly accelerated) clock.
struct Clock {
    start_real: i64,
    start_ms: u64,
    secs_per_minute: Option<u64>,
}

impl Clock {
    /// Real milliseconds until clock time `t` (clock time `now`).
    fn real_ms_until(&self, t: i64, now: i64) -> u64 {
        let secs = (t - now).max(0) as u64;
        match self.secs_per_minute {
            Some(s) => secs * s * 1000 / 60,
            None => secs * 1000,
        }
    }

    fn now(&self) -> i64 {
        let ms = time::uptime_ms() - self.start_ms;
        match self.secs_per_minute {
            Some(s) => self.start_real + (ms * 60 / (s * 1000).max(1)) as i64,
            None => time::now(),
        }
    }
}

fn load_jobs() -> (Vec<Job>, Vec<(String, String)>) {
    let mut jobs = Vec::new();
    let mut vars = Vec::new();
    if let Ok(t) = fs::read_to_string("/etc/crontab") {
        let (j, v, errs) = parse_crontab(&t, None);
        for (n, e) in errs {
            syslog::log(
                syslog::CRON | syslog::ERR,
                "cron",
                &format!("/etc/crontab:{n}: {e}"),
            );
        }
        jobs.extend(j);
        vars.extend(v);
    }
    for e in fs::read_dir(SPOOL).unwrap_or_default() {
        if e.name.starts_with('.') || users::by_name(&e.name).is_none() {
            continue;
        }
        if let Ok(t) = fs::read_to_string(&format!("{SPOOL}/{}", e.name)) {
            let (j, _, errs) = parse_crontab(&t, Some(&e.name));
            for (n, err) in errs {
                syslog::log(
                    syslog::CRON | syslog::ERR,
                    "cron",
                    &format!("{}:{n}: {err}", e.name),
                );
            }
            jobs.extend(j);
        }
    }
    (jobs, vars)
}

/// Starts `/bin/sh -c command` (or a script file with `-s`) as `user`.
fn run(user: &str, command: &str, script: Option<&str>, vars: &[(String, String)]) {
    let Some(u) = users::by_name(user) else {
        syslog::log(
            syslog::CRON | syslog::ERR,
            "cron",
            &format!("unknown user '{user}'"),
        );
        return;
    };
    syslog::log(
        syslog::CRON | syslog::INFO,
        "cron",
        &format!("({user}) CMD ({command})"),
    );
    match process::fork() {
        Ok(0) => {
            let _ = sys::setsid();
            if let Ok(f) = fs::File::open_with("/dev/null", abi::fcntl::O_RDWR, 0) {
                let _ = sys::dup2(f.fd(), 0);
            }
            if let Ok(f) = fs::File::append(LOG) {
                let _ = sys::dup2(f.fd(), 1);
                let _ = sys::dup2(f.fd(), 2);
            }
            if u.uid != 0 && users::become_user(&u).is_err() {
                process::exit(126);
            }
            let _ = fs::chdir(&u.home);
            let mut env = vec![
                format!("HOME={}", u.home),
                format!("USER={}", u.name),
                format!("LOGNAME={}", u.name),
                String::from("SHELL=/bin/sh"),
                String::from("PATH=/bin:/sbin"),
            ];
            for (k, v) in vars {
                env.retain(|e| !e.starts_with(&format!("{k}=")));
                env.push(format!("{k}={v}"));
            }
            let env: Vec<&str> = env.iter().map(|s| s.as_str()).collect();
            let e = match script {
                Some(path) => process::exec_env("/bin/sh", &["sh", path], &env),
                None => process::exec_env("/bin/sh", &["sh", "-c", command], &env),
            };
            eprintln!("cron: /bin/sh: {e}");
            process::exit(127);
        }
        Ok(_) => {}
        Err(e) => syslog::log(syslog::CRON | syslog::ERR, "cron", &format!("fork: {e}")),
    }
}

/// Runs `at` jobs that are due (each in a child that removes its file).
fn run_at_jobs(now: i64) {
    for j in atspool::jobs().into_iter().filter(|j| j.time <= now) {
        // Move the job aside first so it runs only once.
        let running = format!("{}/.run.{}", atspool::DIR, j.id);
        if fs::rename(&j.path, &running).is_err() {
            continue;
        }
        let desc = format!("at job {}", j.id);
        let script = running.clone();
        match process::fork() {
            Ok(0) => {
                run(&j.user, &desc, Some(&script), &[]);
                // Wait for the job, then remove its file.
                let _ = sys::wait4(-1, 0);
                let _ = fs::remove_file(&script);
                process::exit(0);
            }
            Ok(_) => {}
            Err(_) => {
                let _ = fs::rename(&running, &j.path);
            }
        }
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let (opts, _) = match getopt(args, "fs:") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("cron: {e}");
            return 2;
        }
    };
    let clock = Clock {
        start_real: time::now(),
        start_ms: time::uptime_ms(),
        secs_per_minute: opts
            .iter()
            .find(|o| o.0 == 's')
            .and_then(|o| o.1.parse().ok()),
    };
    for d in ["/var", "/var/log", "/var/spool", SPOOL, atspool::DIR] {
        let _ = fs::mkdir(d, 0o755);
    }
    let _ = fs::chmod(SPOOL, 0o700);
    let _ = fs::chmod(atspool::DIR, 0o700);
    syslog::log(syslog::CRON | syslog::INFO, "cron", "started");
    let (jobs, vars) = load_jobs();
    for j in jobs.iter().filter(|j| j.spec.reboot) {
        run(&j.user, &j.command, None, &vars);
    }
    let mut last_minute = clock.now().div_euclid(60);
    loop {
        // Reap finished jobs.
        while let Ok((pid, _)) = sys::wait4(-1, abi::wait::WNOHANG) {
            if pid == 0 {
                break;
            }
        }
        let now = clock.now();
        let minute = now.div_euclid(60);
        if minute != last_minute {
            // Crontabs are re-read every minute, so edits take effect.
            let (jobs, vars) = load_jobs();
            // Catch up at most one hour of missed minutes (e.g. after a
            // pause), never more.
            let from = (last_minute + 1).max(minute - 59);
            for m in from..=minute {
                for j in jobs.iter().filter(|j| j.spec.matches(m * 60)) {
                    run(&j.user, &j.command, None, &vars);
                }
            }
            last_minute = minute;
        }
        run_at_jobs(now);
        // Sleep until the next minute or the next due `at` job (new `at`
        // jobs are noticed within a minute, their granularity anyway).
        let now = clock.now();
        let next_minute = (now.div_euclid(60) + 1) * 60;
        let next_at = atspool::jobs()
            .iter()
            .map(|j| j.time)
            .min()
            .unwrap_or(i64::MAX);
        let wake = next_minute.min(next_at.max(now + 1));
        let _ = time::sleep_ms(clock.real_ms_until(wake, now).clamp(50, 60_000));
    }
}
