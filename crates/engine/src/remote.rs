//! Presentations on another computer, read and written through the system's `ssh` program.
//!
//! A path `ssh://[user@]host[:port]/path/to/deck.pptx` names a file on `host`, and
//! `ssh://host/~/deck.pptx` one in the home folder there. `host` may be a `Host` alias from
//! `~/.ssh/config`: the connection is the user's own `ssh`, so the config (aliases, keys,
//! `ProxyJump`), the agent and `known_hosts` all apply. It never asks for a password
//! (`BatchMode=yes`): a server that wants one fails with ssh's own reason.
//!
//! Reading runs `cat` there. Writing streams the bytes into a temporary sibling (a copy of the
//! file first, so it keeps its permissions) and renames it over the file, so a failed save never
//! truncates it. Each read and write also returns the file's *stamp* there (its size and
//! modification time); a write given the stamp it expects refuses to replace a file someone else
//! changed meanwhile. The check and the rename are separate steps on the server, so two saves in
//! the same instant can still both pass it.
//!
//! The commands run by `sh` on the server (whatever the login shell is), with every name passed as
//! an argument, never spliced into the script.

use std::io::{Read, Write};
use std::process::{Command, Stdio};

/// The scheme that marks a path as a file on another computer.
pub const SCHEME: &str = "ssh://";

/// The largest file read from a server, as for local files.
const MAX_FILE_SIZE: u64 = 2 << 30;

/// Is `path` a file on another computer (`ssh://…`)?
pub fn is_remote(path: &str) -> bool {
    path.get(..SCHEME.len()).is_some_and(|p| p.eq_ignore_ascii_case(SCHEME))
}

/// A file on another computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemotePath {
    /// What `ssh` connects to: `host`, `user@host` or a `Host` alias.
    pub destination: String,
    pub port: Option<u16>,
    /// The file as the shell there names it: absolute, or relative to the home folder.
    pub path: String,
}

impl RemotePath {
    /// Read an `ssh://[user@]host[:port]/path` location.
    pub fn parse(location: &str) -> Result<Self, String> {
        let rest = location.get(SCHEME.len()..).filter(|_| is_remote(location)).ok_or_else(|| format!("{location}: not an ssh:// location"))?;
        let (authority, path) = rest.split_once('/').ok_or_else(|| format!("{location}: no file path after the server name"))?;
        let (destination, port) = split_port(authority).map_err(|e| format!("{location}: {e}"))?;
        check_destination(&destination).map_err(|e| format!("{location}: {e}"))?;
        let path = match path.strip_prefix("~/") {
            Some(home) => home.to_string(),
            None => format!("/{path}"),
        };
        if path.is_empty() || path.ends_with('/') || path.rsplit('/').next().is_some_and(|name| name == "." || name == "..") {
            return Err(format!("{location}: names a folder, not a file"));
        }
        if path.chars().any(char::is_control) {
            return Err(format!("{location}: the file path has a control character"));
        }
        Ok(RemotePath { destination, port, path })
    }

    /// The location for `server` (`[user@]host[:port]`) and `path` there (absolute, `~/…` or
    /// relative to the home folder), as typed in a dialog.
    pub fn location(server: &str, path: &str) -> Result<String, String> {
        let server = server.trim();
        let path = path.trim();
        if server.is_empty() {
            return Err("Enter the server to connect to".into());
        }
        if path.is_empty() {
            return Err("Enter the path of the file on the server".into());
        }
        let server = server.strip_prefix(SCHEME).unwrap_or(server).trim_end_matches('/');
        let path = match (path.strip_prefix("~/"), path.starts_with('/')) {
            (Some(home), _) => format!("/~/{home}"),
            (None, true) => path.to_string(),
            (None, false) => format!("/~/{path}"),
        };
        let location = format!("{SCHEME}{server}{path}");
        Self::parse(&location).map(|_| location)
    }

    /// The server part of the location: `[user@]host[:port]`.
    pub fn server(&self) -> String {
        let host = if self.destination.contains(':') && !self.destination.contains('[') {
            match self.destination.rsplit_once('@') {
                Some((user, host)) => format!("{user}@[{host}]"),
                None => format!("[{}]", self.destination),
            }
        } else {
            self.destination.clone()
        };
        match self.port {
            Some(port) => format!("{host}:{port}"),
            None => host,
        }
    }
}

impl std::fmt::Display for RemotePath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let path = if self.path.starts_with('/') { self.path.clone() } else { format!("/~/{}", self.path) };
        write!(f, "{SCHEME}{}{path}", self.server())
    }
}

/// `[user@]host[:port]`, with an IPv6 address in brackets, split into what ssh connects to and
/// the port.
fn split_port(authority: &str) -> Result<(String, Option<u16>), String> {
    let (user, hostport) = match authority.rsplit_once('@') {
        Some((user, rest)) => (Some(user), rest),
        None => (None, authority),
    };
    let (host, port) = if let Some(inner) = hostport.strip_prefix('[') {
        let (host, after) = inner.split_once(']').ok_or("an IPv6 address without its closing ]")?;
        match after {
            "" => (host, None),
            p => (host, Some(p.strip_prefix(':').ok_or("unexpected text after the IPv6 address")?)),
        }
    } else {
        match hostport.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (hostport, None),
        }
    };
    let port = match port {
        None => None,
        Some(p) => Some(p.parse::<u16>().ok().filter(|p| *p != 0).ok_or_else(|| format!("“{p}” isn't a port number"))?),
    };
    if host.is_empty() {
        return Err("no server name".into());
    }
    let destination = match user {
        Some("") => return Err("an empty user name before @".into()),
        Some(u) => format!("{u}@{host}"),
        None => host.to_string(),
    };
    Ok((destination, port))
}

/// A destination ssh reads as one: no option (`-…`), no spaces or control characters.
fn check_destination(destination: &str) -> Result<(), String> {
    if destination.starts_with('-') {
        return Err("a server name can't start with -".into());
    }
    if destination.chars().any(|c| c.is_whitespace() || c.is_control() || c == '/') {
        return Err("the server name has a space, a slash or a control character".into());
    }
    Ok(())
}

/// What a save to a server can come to besides success.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteError {
    /// The file there is no longer the one that was read (or last saved): someone else changed,
    /// replaced or deleted it.
    Changed,
    /// Anything else, with the reason.
    Failed(String),
}

impl std::fmt::Display for RemoteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RemoteError::Changed => f.write_str("the file was changed on the server since it was opened or last saved"),
            RemoteError::Failed(e) => f.write_str(e),
        }
    }
}

/// A file read from a server.
#[derive(Debug)]
pub struct Fetched {
    pub bytes: Vec<u8>,
    /// The file's size and modification time there, when the server could tell.
    pub stamp: Option<String>,
}

/// The stamp of the file `$p`: size and modification time (GNU `stat`, then BSD's); nothing when
/// neither works.
const STAMP: &str = r#"{ stat -c '%s %Y' -- "$p" 2>/dev/null || stat -f '%z %m' -- "$p" 2>/dev/null; }"#;

/// `$1`: the file. Prints its stamp on the first line, then the file. Exit 66: not a file.
fn read_script() -> String {
    [
        r#"p=$1"#,
        r#"if [ -f "$p" ]; then :; elif [ -e "$p" ]; then echo "not a regular file" >&2; exit 66; else echo "no such file" >&2; exit 66; fi"#,
        &format!("s=$({STAMP})"),
        r#"echo "$s""#,
        r#"exec cat -- "$p""#,
    ]
    .join("; ")
}

/// `$1`: the file, `$2`: the stamp it must still have when `$3` is `check`. Writes standard input
/// to a sibling, renames it over the file and prints the new stamp. Exit 75: the stamp differs.
fn write_script() -> String {
    [
        r#"p=$1"#,
        &format!("s=$({STAMP})"),
        r#"if [ "$3" = check ] && [ "$s" != "$2" ]; then echo "changed on the server" >&2; exit 75; fi"#,
        r#"d=$(dirname -- "$p") || exit 1"#,
        r#"t="$d/.deckcraft.$$.saving""#,
        r#"trap 'rm -f -- "$t"' EXIT"#,
        r#"if [ -f "$p" ]; then cp -p -- "$p" "$t" || exit 1; fi"#,
        r#"cat > "$t" || exit 1"#,
        r#"mv -f -- "$t" "$p" || exit 1"#,
        STAMP,
        "exit 0",
    ]
    .join("; ")
}

/// `s` quoted for a POSIX shell (and csh and fish, which the login shell there may be).
fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// The command line the login shell on the server runs: `sh -c script` with `args`.
fn remote_command(script: &str, args: &[&str]) -> String {
    let mut line = format!("sh -c {} deckcraft", quote(script));
    for a in args {
        line.push(' ');
        line.push_str(&quote(a));
    }
    line
}

/// `ssh` running `script` with `args` on the server: never prompting, giving up on a server that
/// doesn't answer.
fn ssh(target: &RemotePath, script: &str, args: &[&str]) -> Command {
    let mut c = Command::new("ssh");
    c.args(["-T", "-o", "BatchMode=yes", "-o", "ConnectTimeout=15", "-o", "ServerAliveInterval=10", "-o", "ServerAliveCountMax=3"]);
    if let Some(port) = target.port {
        c.arg("-p").arg(port.to_string());
    }
    c.arg("--").arg(&target.destination).arg(remote_command(script, args));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c
}

/// How a command ended: its exit code (`None`: killed), what it printed and its error output.
struct Ran {
    code: Option<i32>,
    stdout: Vec<u8>,
    stderr: String,
}

/// Run `cmd`, feeding it `stdin` and keeping at most `max_stdout` bytes of its output (it is
/// stopped past that).
fn run(mut cmd: Command, stdin: Option<&[u8]>, max_stdout: u64) -> Result<Ran, String> {
    cmd.stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => "the ssh program wasn't found: install OpenSSH to open files on other computers".to_string(),
        _ => format!("couldn't start ssh: {e}"),
    })?;
    let input = child.stdin.take();
    let mut out = child.stdout.take().ok_or("ssh gave no output")?;
    let mut err = child.stderr.take().ok_or("ssh gave no error output")?;
    let (stdout, stderr, too_big) = std::thread::scope(|scope| {
        if let (Some(mut input), Some(bytes)) = (input, stdin) {
            // A server that stops early (the file changed) closes its end: the rest isn't needed.
            scope.spawn(move || {
                let _ = input.write_all(bytes);
            });
        }
        let errors = scope.spawn(move || {
            let mut e = Vec::new();
            let _ = (&mut err).take(64 * 1024).read_to_end(&mut e);
            // Keep draining so ssh never blocks on a full pipe.
            let _ = std::io::copy(&mut err, &mut std::io::sink());
            e
        });
        let mut stdout = Vec::new();
        let read = (&mut out).take(max_stdout + 1).read_to_end(&mut stdout);
        let too_big = stdout.len() as u64 > max_stdout;
        if too_big {
            let _ = child.kill();
        }
        drop(out);
        let stderr = errors.join().unwrap_or_default();
        (read.map(|_| stdout), stderr, too_big)
    });
    let status = child.wait().map_err(|e| format!("ssh: {e}"))?;
    if too_big {
        return Err("the file is larger than 2 GiB".into());
    }
    let stdout = stdout.map_err(|e| format!("reading from ssh: {e}"))?;
    Ok(Ran { code: status.code(), stdout, stderr: String::from_utf8_lossy(&stderr).trim().to_string() })
}

/// The reason ssh or the server gave for a failure with `code`.
fn failure(target: &RemotePath, ran: &Ran) -> String {
    let said = ran.stderr.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    match ran.code {
        Some(255) if said.is_empty() => format!("{target}: couldn't connect to {}", target.server()),
        Some(255) => format!("{target}: couldn't connect to {}: {said}", target.server()),
        _ if said.is_empty() => format!("{target}: the server reported an error"),
        _ => format!("{target}: {said}"),
    }
}

fn first_line(stdout: &[u8]) -> (Option<String>, &[u8]) {
    let (line, rest) = match stdout.iter().position(|b| *b == b'\n') {
        Some(i) => (&stdout[..i], &stdout[i + 1..]),
        None => (stdout, &[][..]),
    };
    let stamp = String::from_utf8_lossy(line).trim().to_string();
    ((!stamp.is_empty()).then_some(stamp), rest)
}

/// Read the file at `target`.
pub fn read(target: &RemotePath) -> Result<Fetched, String> {
    read_with(target, ssh(target, &read_script(), &[&target.path]))
}

fn read_with(target: &RemotePath, cmd: Command) -> Result<Fetched, String> {
    let ran = run(cmd, None, MAX_FILE_SIZE + 64).map_err(|e| format!("{target}: {e}"))?;
    if ran.code != Some(0) {
        return Err(failure(target, &ran));
    }
    let (stamp, bytes) = first_line(&ran.stdout);
    Ok(Fetched { bytes: bytes.to_vec(), stamp })
}

/// Write `bytes` to the file at `target`, replacing it whole. With `expect`, only while the file
/// there still has that stamp ([`RemoteError::Changed`] otherwise). Returns the new stamp.
pub fn write(target: &RemotePath, bytes: &[u8], expect: Option<&str>) -> Result<Option<String>, RemoteError> {
    let (stamp, check) = match expect {
        Some(s) => (s, "check"),
        None => ("", ""),
    };
    write_with(target, ssh(target, &write_script(), &[&target.path, stamp, check]), bytes)
}

fn write_with(target: &RemotePath, cmd: Command, bytes: &[u8]) -> Result<Option<String>, RemoteError> {
    let ran = run(cmd, Some(bytes), 64 * 1024).map_err(|e| RemoteError::Failed(format!("{target}: {e}")))?;
    match ran.code {
        Some(0) => Ok(first_line(&ran.stdout).0),
        Some(75) => Err(RemoteError::Changed),
        _ => Err(RemoteError::Failed(failure(target, &ran))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locations_name_a_server_and_a_file() {
        let p = RemotePath::parse("ssh://me@build.example:2222/srv/decks/Q3 plan.pptx").unwrap();
        assert_eq!((p.destination.as_str(), p.port, p.path.as_str()), ("me@build.example", Some(2222), "/srv/decks/Q3 plan.pptx"));
        let home = RemotePath::parse("SSH://box/~/talk.pptx").unwrap();
        assert_eq!((home.destination.as_str(), home.port, home.path.as_str()), ("box", None, "talk.pptx"));
        let v6 = RemotePath::parse("ssh://root@[::1]:22/tmp/a.pptx").unwrap();
        assert_eq!((v6.destination.as_str(), v6.port), ("root@::1", Some(22)));
        // Written back the way it was read.
        for loc in ["ssh://me@build.example:2222/srv/decks/Q3 plan.pptx", "ssh://box/~/talk.pptx", "ssh://root@[::1]:22/tmp/a.pptx"] {
            assert_eq!(RemotePath::parse(loc).unwrap().to_string(), loc);
        }
    }

    #[test]
    fn what_isnt_a_file_on_a_server_is_refused() {
        for bad in [
            "ssh://host",
            "ssh:///a.pptx",
            "ssh://-oProxyCommand=x/a.pptx",
            "ssh://host:0/a.pptx",
            "ssh://host:ssh/a.pptx",
            "ssh://ho st/a.pptx",
            "ssh://@host/a.pptx",
            "ssh://host/dir/",
            "ssh://host/~/",
            "ssh://host/a/..",
            "ssh://host/a\nb.pptx",
            "ssh://[::1/a.pptx",
            "/local/a.pptx",
        ] {
            assert!(RemotePath::parse(bad).is_err(), "{bad:?}");
        }
        assert!(!is_remote("/home/a.pptx") && !is_remote("ssh:/x") && !is_remote("é"));
    }

    #[test]
    fn a_typed_server_and_path_make_a_location() {
        assert_eq!(RemotePath::location(" me@box ", "/srv/a.pptx").unwrap(), "ssh://me@box/srv/a.pptx");
        assert_eq!(RemotePath::location("box:2200", "~/a.pptx").unwrap(), "ssh://box:2200/~/a.pptx");
        assert_eq!(RemotePath::location("ssh://box/", "decks/a.pptx").unwrap(), "ssh://box/~/decks/a.pptx");
        assert!(RemotePath::location("", "/a.pptx").is_err());
        assert!(RemotePath::location("box", " ").is_err());
        assert!(RemotePath::location("-x", "/a.pptx").is_err());
    }

    /// Every name reaches the server as one argument, whatever it holds.
    #[test]
    fn quoting_keeps_names_whole() {
        assert_eq!(quote("it's"), r"'it'\''s'");
        let line = remote_command("printf '%s|' \"$@\"", &["a b", "it's", "$(x)", ""]);
        #[cfg(unix)]
        {
            let out = Command::new("sh").arg("-c").arg(&line).output().unwrap();
            assert_eq!(String::from_utf8_lossy(&out.stdout), "a b|it's|$(x)||");
        }
        assert!(line.starts_with("sh -c "));
    }

    /// The scripts run by a local `sh` in place of the server's: the same commands, no ssh.
    #[cfg(unix)]
    mod on_this_computer {
        use super::super::*;

        fn local(script: &str, args: &[&str]) -> Command {
            let mut c = Command::new("sh");
            c.arg("-c").arg(remote_command(script, args));
            c
        }

        fn folder(name: &str) -> std::path::PathBuf {
            let dir = std::env::temp_dir().join(format!("deckcraft-remote-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            dir
        }

        fn target(path: &std::path::Path) -> RemotePath {
            RemotePath { destination: "localhost".into(), port: None, path: path.to_string_lossy().into() }
        }

        fn read_local(t: &RemotePath) -> Result<Fetched, String> {
            read_with(t, local(&read_script(), &[&t.path]))
        }

        fn write_local(t: &RemotePath, bytes: &[u8], expect: Option<&str>) -> Result<Option<String>, RemoteError> {
            let (stamp, check) = expect.map_or(("", ""), |s| (s, "check"));
            write_with(t, local(&write_script(), &[&t.path, stamp, check]), bytes)
        }

        #[test]
        fn a_file_reads_with_its_stamp_and_writes_back_whole() {
            let dir = folder("roundtrip");
            let file = dir.join("it's a deck.pptx");
            let content: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
            std::fs::write(&file, &content).unwrap();
            let t = target(&file);
            let got = read_local(&t).unwrap();
            assert_eq!(got.bytes, content, "binary content survives, newlines included");
            let stamp = got.stamp.expect("stat works here");

            let new = b"new\ncontent".to_vec();
            let after = write_local(&t, &new, Some(&stamp)).unwrap();
            assert_eq!(std::fs::read(&file).unwrap(), new);
            assert!(after.is_some_and(|s| s != stamp), "the size changed, so the stamp did");
            let names: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
            assert_eq!(names.len(), 1, "no temporary file is left: {names:?}");
            let _ = std::fs::remove_dir_all(dir);
        }

        #[test]
        fn a_file_changed_since_it_was_read_is_not_replaced() {
            let dir = folder("changed");
            let file = dir.join("a.pptx");
            std::fs::write(&file, b"theirs, v1").unwrap();
            let t = target(&file);
            let stamp = read_local(&t).unwrap().stamp.unwrap();
            std::fs::write(&file, b"theirs, version 2").unwrap();
            assert_eq!(write_local(&t, b"mine", Some(&stamp)), Err(RemoteError::Changed));
            assert_eq!(std::fs::read(&file).unwrap(), b"theirs, version 2");
            // Deleted there counts as changed too; without an expectation it is written.
            std::fs::remove_file(&file).unwrap();
            assert_eq!(write_local(&t, b"mine", Some(&stamp)), Err(RemoteError::Changed));
            write_local(&t, b"mine", None).unwrap();
            assert_eq!(std::fs::read(&file).unwrap(), b"mine");
            let _ = std::fs::remove_dir_all(dir);
        }

        #[test]
        fn a_save_keeps_the_file_permissions() {
            use std::os::unix::fs::PermissionsExt;
            let dir = folder("perms");
            let file = dir.join("a.pptx");
            std::fs::write(&file, b"old").unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o640)).unwrap();
            write_local(&target(&file), b"new", None).unwrap();
            assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o640);
            let _ = std::fs::remove_dir_all(dir);
        }

        #[test]
        fn failures_say_why() {
            let dir = folder("missing");
            let e = read_local(&target(&dir.join("nope.pptx"))).unwrap_err();
            assert!(e.contains("no such file"), "{e}");
            let e = read_local(&target(&dir)).unwrap_err();
            assert!(e.contains("not a regular file"), "{e}");
            let e = write_local(&target(&dir.join("no/such/folder/a.pptx")), b"x", None).unwrap_err();
            assert!(matches!(e, RemoteError::Failed(_)), "{e:?}");
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}
