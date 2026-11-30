//! Secure by default (#401, decision record 0004): `tripletrail serve` on an address other
//! machines reach refuses to start when anyone could change data or manage datasets there,
//! unless `--open` says so; loopback binds start as before.

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// `tripletrail serve` in memory on `bind` with `args`, without any `TRIPLETRAIL_` setting of
/// the environment.
fn serve(bind: &str, args: &[&str]) -> Child {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tripletrail"));
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("TRIPLETRAIL_") {
            command.env_remove(name);
        }
    }
    command
        .args(["serve", "--no-warm-up", "--bind", bind])
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

/// What `serve` printed on standard error until it listened, or until it ended (`Err` with its
/// exit code and output).
fn started(mut child: Child) -> Result<String, (Option<i32>, String)> {
    let stderr = child.stderr.take().unwrap();
    let (send, lines) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if send.send(line).is_err() {
                break;
            }
        }
    });
    let mut seen = String::new();
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        match lines.recv_timeout(Duration::from_millis(100)) {
            Ok(line) => {
                seen.push_str(&line);
                seen.push('\n');
                if line.starts_with("listening on ") {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Ok(seen);
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                let status = child.wait().unwrap();
                return Err((status.code(), seen));
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        }
        assert!(
            Instant::now() < deadline,
            "neither listening nor ended: {seen}"
        );
    }
}

const EVERYWHERE: &str = "0.0.0.0:0";

#[test]
fn a_server_reachable_from_other_machines_refuses_to_start_open_for_changes() {
    for (args, open) in [
        (&[][..], "writes and admin changes"),
        (
            &["--update-token", "u"][..],
            "admin changes (no --admin-token)",
        ),
        (&["--admin-token", "a"][..], "writes (no --update-token)"),
        // An empty token is no token.
        (
            &["--admin-token", "", "--update-token", "u"][..],
            "admin changes",
        ),
    ] {
        let (code, out) = started(serve(EVERYWHERE, args)).expect_err(&format!("{args:?}"));
        assert_eq!(code, Some(2), "{args:?}: {out}");
        assert!(out.starts_with("error: "), "{args:?}: {out}");
        assert!(out.contains(open), "{args:?}: {out}");
        for way in [
            "--auth-config",
            "both --update-token and --admin-token",
            "--open",
        ] {
            assert!(out.contains(way), "{args:?}: {out}");
        }
        // Refused before it opens any dataset or says it listens.
        assert!(!out.contains("listening on"), "{out}");
        assert!(!out.contains("opened"), "{out}");
    }
}

#[test]
fn open_both_tokens_or_auth_config_start_on_every_interface() {
    // --open, as asked: one warning saying what is open.
    let out = started(serve(EVERYWHERE, &["--open"])).unwrap();
    let warnings: Vec<&str> = out
        .lines()
        .filter(|l| l.starts_with("warning: --open"))
        .collect();
    assert_eq!(warnings.len(), 1, "{out}");
    assert!(warnings[0].contains("writes and admin changes"), "{out}");
    // As TRIPLETRAIL_OPEN, as a container sets it.
    let mut child = Command::new(env!("CARGO_BIN_EXE_tripletrail"));
    child
        .args(["serve", "--no-warm-up", "--bind", EVERYWHERE])
        .env("TRIPLETRAIL_OPEN", "true")
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let out = started(child.spawn().unwrap()).unwrap();
    assert!(out.contains("warning: --open"), "{out}");

    // Both tokens: reads stay public, which a note says.
    let out = started(serve(
        EVERYWHERE,
        &["--update-token", "u", "--admin-token", "a"],
    ))
    .unwrap();
    assert!(
        out.contains("note: reads are public; use --auth-config to limit who may read"),
        "{out}"
    );
    assert!(!out.contains("warning: --open"), "{out}");

    // --auth-config identifies every caller: no note, no warning.
    let dir = tripletrail_testdir::tempdir("secure-default");
    let auth = dir.join("auth.json");
    std::fs::write(&auth, r#"{"auth": {"anonymous": true, "apiKeys": []}}"#).unwrap();
    let out = started(serve(
        EVERYWHERE,
        &["--auth-config", auth.to_str().unwrap()],
    ))
    .unwrap();
    assert!(!out.contains("note: reads are public"), "{out}");
    assert!(!out.contains("warning: --open"), "{out}");
}

#[test]
fn a_loopback_server_starts_as_before() {
    for bind in ["127.0.0.1:0", "localhost:0"] {
        let out = started(serve(bind, &[])).unwrap_or_else(|e| panic!("{bind}: {e:?}"));
        for said in ["error: ", "warning: --open", "note: reads are public"] {
            assert!(!out.contains(said), "{bind}: {out}");
        }
    }
}

/// The DNS-rebinding warning a server reachable from other machines, without `--auth-config`
/// or `--allowed-host`, prints after it listens: of `serve` with `args`.
fn rebinding_warning(args: &[&str]) -> String {
    let mut child = serve(EVERYWHERE, args);
    let stderr = child.stderr.take().unwrap();
    let (send, lines) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if send.send(line).is_err() {
                break;
            }
        }
    });
    let mut seen = String::new();
    let found = loop {
        match lines.recv_timeout(Duration::from_secs(60)) {
            Ok(line) if line.contains("every host name is answered") => break Some(line),
            Ok(line) => {
                seen.push_str(&line);
                seen.push('\n');
            }
            Err(_) => break None,
        }
    };
    let _ = child.kill();
    let _ = child.wait();
    found.unwrap_or_else(|| panic!("{args:?}: no rebinding warning: {seen}"))
}

#[test]
fn the_rebinding_warning_says_what_has_no_authentication() {
    // Both tokens guard writes and admin changes: only reads go without (#579).
    let warning = rebinding_warning(&["--update-token", "u", "--admin-token", "a"]);
    assert!(
        warning.starts_with("warning: reads need no authentication, and every host name"),
        "{warning}"
    );
    // --open with no token: nothing is authenticated.
    let warning = rebinding_warning(&["--open"]);
    assert!(
        warning.starts_with("warning: no authentication, and every host name"),
        "{warning}"
    );
}
