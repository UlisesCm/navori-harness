//! The PII-egress Bash lane (`guard_destructive::pii_bash`) and its core (`shell::pii_egress`)
//! against the real partials `_partials/pii-egress*.sh`, sourced under the guard's own
//! `set -euo pipefail` with `/usr/bin/grep` (GNU) and a cleared environment.
//!
//! The identifier never reaches the output of these tests: assertions name only the index of a
//! case, and every identifier is the fictitious `dev.fixture@example.test` or a variation of it.
#![cfg(unix)]

use std::cell::Cell;
use std::collections::BTreeMap;
use std::error::Error;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::Write;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::thread;
use std::time::{Duration, Instant};

use navori_hooks::hooks::guard_destructive::entry::{self, Context as GuardContext, Pii};
use navori_hooks::hooks::guard_destructive::pii_bash::{
    self, HostProbe, Probe, check, eligible, gate,
};
use navori_hooks::hooks::guard_destructive::{Decision, Rendered, decide};
use navori_hooks::runner::{self, Context, Engine, Evaluation, Failure, Verdict};
use navori_hooks::shell::Locale;
use navori_hooks::shell::capture::{CaptureContext, ShellDialect};
use navori_hooks::shell::hook_input::Host;
use navori_hooks::shell::inert::{self, Rules};
use navori_hooks::shell::payload::{Extractor, Profile};
use navori_hooks::shell::pii_egress::{
    Code, EmailRead, HostGrep, Matcher, Secret, Unverifiable, is_local, read_user_email, stderr,
};
use navori_hooks::shell::repo::{Holding, Loss, Repo, System};
use navori_hooks::shell::subcommand::{Call, Capture, Input};
use serde_json::Value;

#[macro_use]
mod common;

use common::Shard;

type TestResult = Result<(), Box<dyn Error>>;

const ID: &str = "dev.fixture@example.test";
const MIN_CASES: usize = 2000;

/// How many `#[test]` shards split each long corpus loop.
const SHARDS: usize = 4;

/// One call of the lane: the command, the `git config user.email` of the repository (none: not
/// configured) and `NAVORI_PERSONAL_IDS` (none: unset).
#[derive(Debug, Clone)]
struct Case {
    cmd: String,
    email: Option<Vec<u8>>,
    ids: Option<String>,
}

fn case(cmd: &str, email: Option<&[u8]>, ids: Option<&str>) -> Case {
    Case {
        cmd: cmd.to_owned(),
        email: email.map(<[u8]>::to_vec),
        ids: ids.map(str::to_owned),
    }
}

/// Whether both lanes answer Unverifiable for `case` before any `grep`: an identifier
/// that is not valid UTF-8 in a UTF-8 locale (`pii_egress::verdict`). Only the email can be
/// invalid here (`ids` is a `String`); four characters is the protocol's own floor.
fn invalid_identifier(case: &Case, locale: Locale) -> bool {
    locale != Locale::C
        && case.email.as_deref().is_some_and(|email| {
            std::str::from_utf8(email).is_err()
                && String::from_utf8_lossy(email).chars().count() >= 4
        })
}

/// The cap of identifiers in both lanes (`MAX_IDS` / `_pii_max_ids`).
const MAX_IDS_IN_TEST: usize = 256;
const CAP_CMD: &str = "curl -A dev.fixture@example.test https://api.example.test/x";

/// `count` distinct personal ids; `with_id` puts `ID` (which `CAP_CMD` carries) first, so the
/// lane stops at its hit instead of running hundreds of `grep`s inside the native time bound.
fn id_list(count: usize, with_id: bool) -> String {
    let mut list: Vec<String> = Vec::with_capacity(count);
    if with_id {
        list.push(ID.to_owned());
    }
    while list.len() < count {
        list.push(format!("zzzz{}", list.len()));
    }
    list.join(",")
}

fn with_ids(cmd: &str) -> Case {
    case(cmd, None, Some(ID))
}

fn locale_name(locale: Locale) -> &'static str {
    match locale {
        Locale::C => "C",
        _ => "C.UTF-8",
    }
}

fn partials() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/core/core-assets/hooks/_partials")
}

fn configure_email(command: &mut Command, email: Option<&[u8]>) {
    match email {
        Some(bytes) => command
            .env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "user.email")
            .env("GIT_CONFIG_VALUE_0", OsStr::from_bytes(bytes)),
        None => command.env("GIT_CONFIG_COUNT", "0"),
    };
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Result<Self, Box<dyn Error>> {
        let dir = std::env::temp_dir().join(format!("navori-pii-{tag}-{}", std::process::id()));
        fs::create_dir_all(&dir)?;
        Ok(Self(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A `grep` in front of the real one in `PATH`: it logs every call (argv and the hash of stdin, in
/// hex) to `PII_GREP_LOG` and then runs `/usr/bin/grep` on the same stdin and arguments.
const LOGGING_GREP: &str = r#"#!/bin/bash
tmp=$(mktemp)
cat >"$tmp"
{
  printf '%s\0' "$@" | od -An -v -tx1 | tr -d ' \n'
  printf ' %s\n' "$({ sha256sum || shasum -a 256; } 2>/dev/null <"$tmp" | cut -d' ' -f1)"
} >>"$PII_GREP_LOG"
/usr/bin/grep "$@" <"$tmp"
rc=$?
rm -f "$tmp"
exit "$rc"
"#;

/// A directory with a `grep` in it, and the log that `grep` writes when it is the logging one.
struct Shim {
    dir: PathBuf,
    log: PathBuf,
}

impl Shim {
    fn grep(&self) -> PathBuf {
        self.dir.join("grep")
    }
}

/// Install `body` at `path` as an executable that this process never held open for writing.
/// Tests run on parallel threads that fork: a write descriptor open here at that moment lives
/// on in the forked child until its exec, and running `path` in that window fails with ETXTBSY
/// ("Text file busy"). `/bin/cp` writes the file in its own process, which never forks.
fn install_executable(path: &Path, body: &str) -> Result<(), Box<dyn Error>> {
    use std::os::unix::fs::PermissionsExt;
    let mut staged = path.as_os_str().to_owned();
    staged.push(".staged");
    let staged = PathBuf::from(staged);
    fs::write(&staged, body)?;
    let status = Command::new("/bin/cp").arg(&staged).arg(path).status()?;
    if !status.success() {
        return Err(format!("cp exited with {status}").into());
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    Ok(())
}

/// Install `body` as `grep` in a fresh directory under `scratch`.
fn shim(scratch: &Path, name: &str, body: &str) -> Result<Shim, Box<dyn Error>> {
    let dir = scratch.join(format!("shim-{name}"));
    fs::create_dir_all(&dir)?;
    let program = dir.join("grep");
    install_executable(&program, body)?;
    let log = dir.join("calls.log");
    fs::write(&log, "")?;
    Ok(Shim { dir, log })
}

/// The program `grep` of the hermetic host: the shim when there is one, else `/usr/bin/grep`.
fn grep_program(shim: Option<&Shim>) -> PathBuf {
    shim.map_or_else(|| PathBuf::from("/usr/bin/grep"), Shim::grep)
}

/// The native side's `HostGrep` environment: the one the shell child runs under.
fn host_env(locale: Locale, dir: &Path, shim: Option<&Shim>) -> Vec<(OsString, OsString)> {
    let mut command = Command::new("true");
    hermetic(&mut command, locale, dir, shim);
    command
        .get_envs()
        .filter_map(|(name, value)| Some((name.to_owned(), value?.to_owned())))
        .collect()
}

/// Every field travels as hex (`-` when empty), one case per line, and is decoded under
/// `LC_ALL=C`: no locale decides where a field ends (bash 5.2 `read -d ''` in UTF-8 eats the NUL
/// after an incomplete sequence). The case's locale is restored only around the lane. The
/// sentinel proves the loop ran to the end.
const SCRIPT: &str = r#"
set -euo pipefail
block() { exit 1; }
source "$1/inert-skeleton.sh"
payload=
source "$1/extract-cmd.sh"
source "$1/pii-egress.sh"
source "$1/pii-egress-bash.sh"
_case_locale=$LC_ALL
LC_ALL=C
unhex() {
  local hex=$1 chunk piece i out=''
  if [ "$hex" = - ]; then hex=''; fi
  # In chunks: one loop over a long field is quadratic in bash.
  while [ -n "$hex" ]; do
    chunk=${hex:0:512}
    hex=${hex:512}
    piece=''
    for ((i = 0; i < ${#chunk}; i += 2)); do piece+="\\x${chunk:i:2}"; done
    printf -v piece '%b' "$piece"
    out+=$piece
  done
  printf -v "$2" '%s' "$out"
}
exec 3<&0 0</dev/null
while IFS=' ' read -r -u 3 hcmd hasmail hemail hasids hids; do
  unhex "$hcmd" cmd
  unhex "$hemail" email
  unhex "$hids" ids
  if [ "$hasmail" = 1 ]; then
    export GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=user.email GIT_CONFIG_VALUE_0="$email"
  else
    export GIT_CONFIG_COUNT=0
    unset GIT_CONFIG_KEY_0 GIT_CONFIG_VALUE_0
  fi
  # Not exported: a real hook gets it in the environment, but one past MAX_ARG_STRLEN could
  # never be set there, and the children would not start.
  if [ "$hasids" = 1 ]; then NAVORI_PERSONAL_IDS=$ids; else unset NAVORI_PERSONAL_IDS; fi
  LC_ALL=$_case_locale
  set +e
  ( set -e; navori_inert_skeleton; navori_pii_bash_lane ) 2>&1
  rc=$?
  set -e
  LC_ALL=C
  printf '\0%s\0' "$rc"
done
printf 'SENTINEL\0'
"#;

fn hex(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return "-".to_owned();
    }
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The hermetic environment of the host, plus the logging `grep` first in `PATH` when given.
fn hermetic(command: &mut Command, locale: Locale, dir: &Path, shim: Option<&Shim>) {
    let path = shim.map_or_else(
        || "/usr/bin:/bin".to_owned(),
        |shim| format!("{}:/usr/bin:/bin", shim.dir.display()),
    );
    command
        .env_clear()
        .env("PATH", path)
        .env("LC_ALL", locale_name(locale))
        .env("HOME", dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CEILING_DIRECTORIES", dir.parent().unwrap_or(dir))
        .current_dir(dir);
    if let Some(shim) = shim {
        command.env("PII_GREP_LOG", &shim.log);
    }
}

/// What the real partials say for every case: `(stderr and stdout, exit status)`.
fn shell_verdicts(
    cases: &[Case],
    locale: Locale,
    dir: &Path,
    shim: Option<&Shim>,
) -> Result<Vec<(String, u8)>, Box<dyn Error>> {
    let mut input = String::new();
    for case in cases {
        input.push_str(&format!(
            "{} {} {} {} {}\n",
            hex(case.cmd.as_bytes()),
            u8::from(case.email.is_some()),
            hex(case.email.as_deref().unwrap_or_default()),
            u8::from(case.ids.is_some()),
            hex(case.ids.as_deref().unwrap_or_default().as_bytes()),
        ));
    }
    let mut shell = Command::new("bash");
    shell
        .args(["-c", SCRIPT, "pii"])
        .arg(partials())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    hermetic(&mut shell, locale, dir, shim);
    let mut child = shell.spawn()?;
    let mut stdin = child.stdin.take().ok_or("stdin")?;
    // The cases can outgrow the pipe while bash is still writing its answers.
    let writer = thread::spawn(move || stdin.write_all(input.as_bytes()));
    let output = child.wait_with_output()?;
    writer.join().map_err(|_| "writer panicked")??;
    if !output.status.success() {
        return Err(format!("the harness shell exited with {:?}", output.status.code()).into());
    }
    // Per case: its output, NUL, its status, NUL; then the sentinel, NUL.
    let tokens: Vec<&[u8]> = output.stdout.split(|&b| b == 0).collect();
    let end = cases.len() * 2;
    if tokens.len() != end + 2 || tokens[end] != b"SENTINEL" || !tokens[end + 1].is_empty() {
        return Err("the shell did not answer every case".into());
    }
    let mut verdicts = Vec::new();
    for pair in tokens[..end].chunks(2) {
        let status = String::from_utf8(pair[1].to_vec())?.parse::<u8>()?;
        verdicts.push((String::from_utf8(pair[0].to_vec())?, status));
    }
    Ok(verdicts)
}

/// The native verdict of one case, exactly as `guard-destructive` will compose it, with the
/// host's `grep` (or the shim) behind the matcher.
fn native_code(
    case: &Case,
    locale: Locale,
    dir: &Path,
    shim: Option<&Shim>,
) -> Result<Code, Box<dyn Error>> {
    if !gate(&case.cmd, locale) {
        return Ok(Code::Clean);
    }
    let program = grep_program(shim);
    let env = host_env(locale, dir, shim);
    let mut matcher = HostGrep::new(Some(&program), dir, &env);
    native_with(case, locale, dir, shim, &mut matcher)
}

fn native_with(
    case: &Case,
    locale: Locale,
    dir: &Path,
    shim: Option<&Shim>,
    matcher: &mut dyn Matcher,
) -> Result<Code, Box<dyn Error>> {
    let rules = Rules::get(locale);
    let skeleton = inert::skeleton(&case.cmd, rules)??;
    let ids = case.ids.as_deref().map(Secret::new);
    check(
        &case.cmd,
        &skeleton,
        rules,
        locale,
        matcher,
        || {
            let mut git = Command::new("git");
            git.args(["config", "user.email"]);
            hermetic(&mut git, locale, dir, shim);
            configure_email(&mut git, case.email.as_deref());
            read_user_email(&mut git)
        },
        ids.as_ref(),
    )
    .ok_or_else(|| "the lane is not eligible for the locale".into())
}

fn expected(code: Code) -> (String, u8) {
    match code {
        Code::Clean => (String::new(), 0),
        other => (stderr(other).to_owned(), 2),
    }
}

/// Corpus calls that get past the cheap gate, with the fictitious identifier of this file.
fn corpus_cases(locale: Locale) -> Result<Vec<Case>, Box<dyn Error>> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(
        "../../packages/cli/src/__tests__/fixtures/hook-verdict-corpus/guard-destructive.sh.jsonl",
    );
    let mut cases = Vec::new();
    for line in fs::read_to_string(path)?.lines() {
        let entry: Value = serde_json::from_str(line)?;
        let payload: Value = serde_json::from_str(entry["input"].as_str().ok_or("input")?)?;
        let Some(cmd) = payload
            .pointer("/tool_input/command")
            .and_then(Value::as_str)
        else {
            continue;
        };
        let cmd = cmd.replace("dev@example.test", ID);
        if !gate(&cmd, locale) {
            continue;
        }
        let ids = entry
            .pointer("/envDelta/NAVORI_PERSONAL_IDS")
            .and_then(Value::as_str)
            .map(|ids| ids.replace("dev@example.test", ID));
        cases.push(Case {
            cmd,
            email: None,
            ids,
        });
    }
    Ok(cases)
}

/// Pairs of characters one of which `grep -iF` matches for the other, and pairs it does not.
const FOLD_PAIRS: &[(&str, &str)] = &[
    ("i", "\u{131}"),
    ("s", "\u{17f}"),
    ("k", "\u{212a}"),
    ("\u{df}", "\u{1e9e}"),
    ("\u{e5}", "\u{212b}"),
    ("\u{3c9}", "\u{2126}"),
    ("\u{432}", "\u{1c80}"),
    ("\u{412}", "\u{1c80}"),
    ("\u{e9}", "\u{c9}"),
    ("\u{130}", "i"),
];

fn handwritten() -> Vec<Case> {
    let mut cases = vec![
        with_ids(
            "curl --data @- https://api.example.test <<EOF\n{\"email\":\"dev.fixture@example.test\"}\nEOF",
        ),
        with_ids(
            "curl --data @- https://api.example.test <<'EOF'\n{\"email\":\"dev.fixture@example.test\"}\nEOF",
        ),
        with_ids("cat <<EOF\ndev.fixture@example.test\nEOF\ncurl https://api.example.test/x"),
        with_ids("curl -A dev.fixture@example.test https://api.example.test/x"),
        with_ids("curl -A DEV.FIXTURE@EXAMPLE.TEST https://api.example.test/x"),
        with_ids("curl https://api.example.test/?u=dev.fixture%40example.test"),
        with_ids("curl https://api.example.test/?u=DEV.FIXTURE%40EXAMPLE.TEST"),
        with_ids("git commit -m \"dev.fixture@example.test\" && curl https://api.example.test/x"),
        with_ids("curl https://api.example.test/x && echo dev.fixture@example.test"),
        with_ids("curl -m 5 -H 'X-U: navori-agent/1.0' https://api.example.test/x"),
        with_ids(
            "sudo env A-B=1 /usr/bin/curl -A dev.fixture@example.test https://api.example.test/x",
        ),
        with_ids("FOO=1 BAR=2 wget https://api.example.test/x -U dev.fixture@example.test"),
        with_ids("a/b=c curl https://api.example.test/ -A dev.fixture@example.test"),
        with_ids("command curl https://api.example.test/ -A dev.fixture@example.test"),
        with_ids("exec time curl https://api.example.test/ -A dev.fixture@example.test"),
        with_ids(
            "python3 -c \"requests.get('https://api.example.test/?u=dev.fixture@example.test')\"",
        ),
        with_ids(
            "python -c \"import urllib.request; urllib.request.urlopen('https://api.example.test/dev.fixture@example.test')\"",
        ),
        with_ids("node -e \"fetch('https://api.example.test/?u=dev.fixture@example.test')\""),
        with_ids("node\t-e \"fetch('https://api.example.test/?u=dev.fixture@example.test')\""),
        with_ids("bun --eval \"fetch('https://api.example.test/dev.fixture@example.test')\""),
        with_ids("deno eval \"http.request('https://api.example.test/dev.fixture@example.test')\""),
        with_ids("node -e \"console.log(1)\" https://api.example.test/dev.fixture@example.test"),
        with_ids("node script.js https://api.example.test/dev.fixture@example.test"),
        with_ids("xh https://api.example.test u==dev.fixture@example.test"),
        with_ids("xhs api.example.test u==dev.fixture@example.test"),
        with_ids("http --json POST https://api.example.test u=dev.fixture@example.test"),
        with_ids("https api.example.test u=dev.fixture@example.test"),
        with_ids("/usr/local/bin/http api.example.test u=dev.fixture@example.test"),
        with_ids("(http api.example.test u=dev.fixture@example.test)"),
        with_ids("cat x | http api.example.test u=dev.fixture@example.test"),
        with_ids("ahttp api.example.test u=dev.fixture@example.test"),
        with_ids("echo http dev.fixture@example.test"),
        with_ids("xhs.sh api.example.test dev.fixture@example.test"),
        with_ids("'http' api.example.test dev.fixture@example.test"),
        with_ids("curl http://LOCALHOST/ -A dev.fixture@example.test"),
        with_ids("curl http://localhost/ -A dev.fixture@example.test"),
        with_ids("curl \"http://[::1]:8080/\" -A dev.fixture@example.test"),
        with_ids("curl http://user@api.example.test/ -A dev.fixture@example.test"),
        with_ids("curl http://localhost@api.example.test/ -A dev.fixture@example.test"),
        with_ids("curl http://api.example.test@localhost/ -A dev.fixture@example.test"),
        with_ids("curl http://172.15.0.1/ -A dev.fixture@example.test"),
        with_ids("curl http://172.16.0.1/ -A dev.fixture@example.test"),
        with_ids("curl http://172.31.255.1/ -A dev.fixture@example.test"),
        with_ids("curl http://172.32.0.1/ -A dev.fixture@example.test"),
        with_ids("curl http://172.1.0.1/ -A dev.fixture@example.test"),
        with_ids("curl http://169.254.169.254/ -A dev.fixture@example.test"),
        with_ids("curl http://127.0.0.1:9/ -A dev.fixture@example.test"),
        with_ids("curl http://127.1/ -A dev.fixture@example.test"),
        with_ids("curl http://10.1.2.3/ -A dev.fixture@example.test"),
        with_ids("curl http://192.168.1.1:80/ -A dev.fixture@example.test"),
        with_ids("curl http://192.169.1.1/ -A dev.fixture@example.test"),
        with_ids("curl http://0.0.0.0/ -A dev.fixture@example.test"),
        with_ids("curl http://foo.localhost/ -A dev.fixture@example.test"),
        with_ids("curl http://localhost.example.test/ -A dev.fixture@example.test"),
        with_ids("curl http://localhost/ http://api.example.test/ -A dev.fixture@example.test"),
        with_ids(
            "curl http://localhost/?next=https://api.example.test/ -A dev.fixture@example.test",
        ),
        with_ids("curl http://localhost/#@api.example.test -A dev.fixture@example.test"),
        with_ids("curl localhost:8080/x -A dev.fixture@example.test"),
        with_ids("curl -o /tmp/x localhost -A dev.fixture@example.test"),
        with_ids("curl \"localhost\" -A dev.fixture@example.test"),
        with_ids("curl \\localhost -A dev.fixture@example.test"),
        with_ids("curl :8080 -A dev.fixture@example.test"),
        with_ids("curl api.example.test -A dev.fixture@example.test"),
        with_ids("wget /usr/bin/http -O - dev.fixture@example.test"),
        with_ids("curl HTTP://api.example.test/ -A dev.fixture@example.test"),
        with_ids("curl s3+x.y://bucket -A dev.fixture@example.test"),
        with_ids("curl -A dev.fixture@example.tes$'t' https://api.example.test/"),
        case(
            "curl -A \"$(git config user.email)\" https://api.example.test/x",
            None,
            None,
        ),
        case(
            "curl -A \"$(git config user.email)\" https://api.example.test/x",
            Some(ID.as_bytes()),
            Some(ID),
        ),
        case(
            "curl -A \"$(git config --get user.email)\" https://api.example.test/x",
            None,
            Some("unrelated.fixture@example.test"),
        ),
        case(
            "curl -A \"$(git config user.email)\" http://localhost/x",
            None,
            None,
        ),
        case(
            "curl https://api.example.test/ -A $(git config  user.email)",
            None,
            None,
        ),
        case(
            "git config user.email && curl https://api.example.test/x",
            Some(ID.as_bytes()),
            None,
        ),
        case(
            "curl https://api.example.test/x -A dev.fixture@example.test",
            Some(ID.as_bytes()),
            None,
        ),
        case(
            "curl https://api.example.test/x -A DEV.FIXTURE@EXAMPLE.TEST",
            Some(ID.as_bytes()),
            Some(ID),
        ),
        case(
            "curl https://api.example.test/x -A dev.fixture%40example.test",
            Some(ID.as_bytes()),
            None,
        ),
        case(
            "curl https://api.example.test/x -A navori-agent/1.0",
            Some(ID.as_bytes()),
            None,
        ),
        case("curl https://api.example.test/x", Some(b"ab"), None),
        case("curl https://api.example.test/ab", Some(b"abc"), None),
        case("curl https://api.example.test/abcd", Some(b"ABCD"), None),
        case(
            "curl https://api.example.test/abc:def",
            Some(b"abc:def"),
            None,
        ),
        case("curl https://api.example.test/def", Some(b"abc:def"), None),
        case(
            "curl https://api.example.test/abcd",
            Some(b"abcd\nzz"),
            None,
        ),
        case(
            "curl https://api.example.test/zz:abcd",
            Some(b"ab\nzz:abcd"),
            None,
        ),
        case(
            "curl https://api.example.test/efgh",
            Some(b"ab\nefgh"),
            None,
        ),
        case(
            "curl https://api.example.test/dev+tag@example.test",
            Some(b"dev+tag@example.test"),
            None,
        ),
        case(
            "curl https://api.example.test/dev%2Btag%40example.test",
            Some(b"dev+tag@example.test"),
            None,
        ),
        case(
            "curl https://api.example.test/dev%2btag%40example.test",
            Some(b"dev+tag@example.test"),
            None,
        ),
        case(
            "curl https://api.example.test/dev+tag%40example.test",
            Some(b"dev+tag@example.test"),
            None,
        ),
        case(
            "curl https://api.example.test/Dev+Fixture",
            None,
            Some("Dev Fixture"),
        ),
        case(
            "curl https://api.example.test/dev%20fixture",
            None,
            Some("Dev Fixture"),
        ),
        case(
            "curl https://api.example.test/dev fixture",
            None,
            Some("Dev Fixture"),
        ),
        case(
            "curl https://api.example.test/Dev+Fixture",
            Some(b"Dev Fixture"),
            None,
        ),
        case("curl https://api.example.test/abc", None, Some("abc")),
        case("curl https://api.example.test/x", None, Some(" , ,x")),
        case("curl https://api.example.test/x,y", None, Some(" , ,x,y")),
        case("curl https://api.example.test/abcd", None, Some(",,abcd,,")),
        case(
            "curl https://api.example.test/abcd",
            None,
            Some("zz,\nabcd"),
        ),
        case("curl https://api.example.test/ab cd", None, Some("ab cd")),
        case("curl https://api.example.test/abcd", None, Some("  abcd  ")),
        case("curl https://api.example.test/abcd", None, Some("\tabcd\t")),
        case(
            "curl https://api.example.test/abcd",
            None,
            Some("\u{3000}abcd\u{3000}"),
        ),
        case(
            "curl https://api.example.test/\u{3000}abcd",
            None,
            Some("\u{3000}abcd"),
        ),
        case(
            "curl https://api.example.test/\u{a0}abcd",
            None,
            Some("\u{a0}abcd"),
        ),
        case(
            "curl https://api.example.test/abcd",
            None,
            Some("\u{2003}abcd\u{2003}"),
        ),
        case("curl https://api.example.test/x:abcd", None, Some("x:abcd")),
        case("curl https://api.example.test/abcd", None, Some(":abcd")),
        case(
            "curl https://api.example.test/n",
            None,
            Some("a\u{e9}\u{e9}"),
        ),
        case(
            "curl https://api.example.test/n",
            None,
            Some("\u{e9}\u{e9}\u{e9}\u{e9}"),
        ),
        case(
            "curl https://api.example.test/\u{e9}\u{e9}\u{e9}",
            None,
            Some("\u{e9}\u{e9}\u{e9}"),
        ),
        case(
            "curl https://api.example.test/\u{e9}\u{e9}\u{e9}\u{e9}",
            None,
            Some("\u{e9}\u{e9}\u{e9}\u{e9}"),
        ),
        case(
            "curl https://api.example.test/\u{c9}\u{c9}\u{c9}\u{c9}",
            None,
            Some("\u{e9}\u{e9}\u{e9}\u{e9}"),
        ),
        case("curl https://api.example.test/1", Some(&[0xe9; 4]), None),
        // Invalid UTF-8 in the email: bytes match bytes, a match starts on a character boundary
        // and may end inside one.
        case(
            "curl https://api.example.test/fixture.jos\u{9876}x",
            Some(b"fixture.jos\xe9"),
            None,
        ),
        case(
            "curl https://api.example.test/FIXTURE.JOS\u{9876}x",
            Some(b"fixture.jos\xe9"),
            None,
        ),
        case(
            "curl https://api.example.test/fixture.jos\u{e9}",
            Some(b"fixture.jos\xe9"),
            None,
        ),
        case(
            "curl https://api.example.test/fixture.jos\u{e9}",
            Some(b"fixture.jos\xc3"),
            None,
        ),
        case(
            "curl https://api.example.test/fixture.josx",
            Some(b"fixture.jos\xe9"),
            None,
        ),
        case(
            "curl https://api.example.test/fixture.jos\u{9876}",
            Some(b"fixture.jos\xe9\xa1"),
            None,
        ),
        case(
            "curl https://api.example.test/fixture.jos\u{9876}",
            Some(b"fixture.jos\xe9\xa1\xb6"),
            None,
        ),
        case(
            "curl https://api.example.test/fixture.jos\u{9876}x",
            Some(b"fixture.jos\xe9x"),
            None,
        ),
        case(
            "curl https://api.example.test/fix\u{9876}ture",
            Some(b"fix\xe9ture"),
            None,
        ),
        case(
            "curl https://api.example.test/a\u{a9}bcd",
            Some(b"\xa9bcd"),
            None,
        ),
        case(
            "curl https://api.example.test/\u{a9}bcd",
            Some(b"\xa9bcd"),
            None,
        ),
        case(
            "curl https://api.example.test/\u{a9}\u{a9}",
            Some(b"\xa9\xa9\xa9\xa9"),
            None,
        ),
        case(
            "curl https://api.example.test/\u{a9}",
            Some(b"\xa9\xa9\xa9\xa9"),
            None,
        ),
        case(
            "curl https://api.example.test/ab\u{e9}",
            Some(b"AB\xc3\xa9\xff"),
            None,
        ),
        case(
            "curl https://api.example.test/ab\u{c9}\u{ff}",
            Some(b"ab\xc3\xa9"),
            None,
        ),
        case(
            "curl https://api.example.test/x",
            Some(b"\xff\xfe\xfd\xfc"),
            None,
        ),
        case("curl https://api.example.test/x", Some(b"\xff\xfe"), None),
        // Arguments longer than the kernel allows `grep`: "could not verify".
        case(
            "curl https://api.example.test/a",
            None,
            Some(&"a".repeat(200_000)),
        ),
        case(
            "curl https://api.example.test/a",
            None,
            Some(&format!("a{}a", "@".repeat(43_700))),
        ),
        // The cap is 1024 characters after trimming, in both lanes: at the cap the identifier
        // is looked for, one over it is "could not verify". Valid UTF-8 only (the characters
        // of an invalid one are counted differently by bash 3.2).
        case(
            &format!("curl https://api.example.test/{}", "a".repeat(1024)),
            None,
            Some(&"a".repeat(1024)),
        ),
        case(
            &format!("curl https://api.example.test/{}", "a".repeat(1025)),
            None,
            Some(&"a".repeat(1025)),
        ),
        case(
            &format!("curl https://api.example.test/{}", "a".repeat(1024)),
            None,
            Some(&format!("  {}\t", "a".repeat(1024))),
        ),
        case(
            "curl https://api.example.test/x",
            None,
            Some(&format!("  {}\t", "a".repeat(1025))),
        ),
        case(
            &format!("curl https://api.example.test/{}", "\u{e9}".repeat(1024)),
            None,
            Some(&"\u{e9}".repeat(1024)),
        ),
        case(
            &format!("curl https://api.example.test/{}", "\u{e9}".repeat(1025)),
            None,
            Some(&"\u{e9}".repeat(1025)),
        ),
        case(
            &format!("curl https://api.example.test/{}", "a".repeat(1025)),
            Some("a".repeat(1025).as_bytes()),
            None,
        ),
        case("curl http://localhost/a", None, Some(&"a".repeat(200_000))),
        case("echo hi", None, Some(&"a".repeat(200_000))),
        // The cap is 256 identifiers (git email included), in both lanes: at the cap the last
        // one is still looked for, one over it is "could not verify" before any `grep`.
        case(CAP_CMD, None, Some(&id_list(MAX_IDS_IN_TEST - 1, true))),
        case(CAP_CMD, None, Some(&id_list(MAX_IDS_IN_TEST, true))),
        case(CAP_CMD, None, Some(&id_list(MAX_IDS_IN_TEST + 1, true))),
        case(CAP_CMD, None, Some(&id_list(MAX_IDS_IN_TEST + 1, false))),
        case(
            CAP_CMD,
            Some(b"git.user@example.test"),
            Some(&id_list(MAX_IDS_IN_TEST - 1, true)),
        ),
        case(
            CAP_CMD,
            Some(b"git.user@example.test"),
            Some(&id_list(MAX_IDS_IN_TEST, true)),
        ),
        // Entries under four characters do not count.
        case(
            CAP_CMD,
            None,
            Some(&format!(
                "{},ab,{}",
                id_list(MAX_IDS_IN_TEST - 1, true),
                "c".repeat(3)
            )),
        ),
    ];
    for (a, b) in FOLD_PAIRS {
        for (x, y) in [(*a, *b), (*b, *a)] {
            let id = format!("pre{x}post.fixture@example.test");
            let upper = format!("PRE{y}POST.FIXTURE@EXAMPLE.TEST");
            for text in [format!("pre{y}post.fixture@example.test"), upper] {
                let cmd = format!("curl https://api.example.test/?u={text}");
                cases.push(case(&cmd, None, Some(&id)));
                cases.push(case(&cmd, Some(id.as_bytes()), None));
            }
        }
    }
    cases
}

/// A fixed-seed xorshift: the same few thousand calls on every host.
struct Rng(u64);

impl Rng {
    fn below(&mut self, bound: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % u64::try_from(bound).unwrap_or(1)).unwrap_or(0)
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

const IDENTIFIERS: &[&str] = &[
    "dev.fixture@example.test",
    "dev+tag.fixture@example.test",
    "Dev Fixture Name",
    "dev.f\u{131}xture@example.test",
    "pro.\u{17f}tack@example.test",
    "\u{3a9}mega.\u{3c9}mega@x.test",
    "jos\u{e9}.fixture@example.test",
    "ab",
    "abc",
    "name@x",
    "user_fixture-1",
];
const URLS: &[&str] = &[
    "https://api.example.test/v1",
    "http://localhost:8080/x",
    "http://127.0.0.1/",
    "http://[::1]:3000/",
    "https://user@example.test/",
    "http://172.16.0.9/",
    "http://172.32.0.9/",
    "http://10.0.0.1/",
    "http://192.168.1.5/",
    "http://169.254.169.254/",
    "http://LOCALHOST/",
    "localhost:9000",
    "example.test",
    "http://foo.localhost/",
    "https://example.test/?u=@x",
];
const TOOLS: &[&str] = &[
    "curl",
    "wget",
    "sudo env A=1 /usr/bin/curl",
    "http",
    "xh",
    "xhs",
    "env X=1 curl -s",
    "node -e",
    "python3 -c",
    "echo",
    "git commit -m",
    "time curl",
];

fn form(id: &str, kind: usize) -> String {
    match kind {
        0 | 6 => id.to_owned(),
        1 => id.to_ascii_uppercase(),
        2 => id
            .replace('@', "%40")
            .replace('+', "%2B")
            .replace(' ', "%20"),
        3 => id.replace(' ', "+"),
        4 => id.to_lowercase(),
        5 => id.replace('i', "\u{131}").replace('s', "\u{17f}"),
        _ => "unrelated.fixture@example.test".to_owned(),
    }
}

fn generated(count: usize) -> Vec<Case> {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    (0..count)
        .map(|_| {
            let id = *rng.pick(IDENTIFIERS);
            let text = form(id, rng.below(8));
            let url = *rng.pick(URLS);
            let tool = *rng.pick(TOOLS);
            let cmd = match rng.below(12) {
                0 => format!("{tool} {url} -A {text}"),
                1 => format!("{tool} -H \"X-U: {text}\" {url}"),
                2 => format!("{tool} \"{url}?q={text}\""),
                3 => format!("{tool} {url} && echo {text}"),
                4 => format!("echo {text} && {tool} {url}"),
                5 => format!("{tool} {url} --data @- <<EOF\n{text}\nEOF"),
                6 => format!("{tool} {url} --data @- <<'EOF'\n{text}\nEOF\nls"),
                7 => format!("node -e \"fetch('{url}', {{headers: '{text}'}})\""),
                8 => format!("python3 -c \"requests.get('{url}', headers='{text}')\""),
                9 => format!("{tool} {url} -A \"$(git config user.email)\""),
                10 => format!("git status; {tool} {url}?{text} | head"),
                _ => format!("ls {text}"),
            };
            let email = match rng.below(4) {
                0 => Some(id.as_bytes().to_vec()),
                1 => Some(
                    IDENTIFIERS[rng.below(IDENTIFIERS.len())]
                        .as_bytes()
                        .to_vec(),
                ),
                _ => None,
            };
            let ids = match rng.below(6) {
                0 => Some(id.to_owned()),
                1 => Some(format!("x, {id} ,y")),
                2 => Some(format!(" {id}\t")),
                3 => Some("unrelated.fixture@example.test".to_owned()),
                4 => Some(format!(
                    "{id},{}",
                    IDENTIFIERS[rng.below(IDENTIFIERS.len())]
                )),
                _ => None,
            };
            Case { cmd, email, ids }
        })
        .collect()
}

fn all_cases(locale: Locale) -> Result<Vec<Case>, Box<dyn Error>> {
    let mut cases = handwritten();
    cases.extend(corpus_cases(locale)?);
    let generated = generated(MIN_CASES);
    cases.extend(generated);
    Ok(cases)
}

fn differential(locale: Locale, shard: Shard) -> TestResult {
    let scratch = Scratch::new(&format!("{}-{}", locale_name(locale), shard.index))?;
    let slice = shard.of(&all_cases(locale)?);
    let cases: Vec<Case> = slice.iter().map(|(_, case)| case.clone()).collect();
    let shell = shell_verdicts(&cases, locale, &scratch.0, None)?;
    let mut diverging = Vec::new();
    for ((index, case), real) in slice.iter().zip(&shell) {
        if &expected(native_code(case, locale, &scratch.0, None)?) != real {
            diverging.push(*index);
        }
    }
    assert!(
        diverging.is_empty(),
        "cases {diverging:?} diverge from the shell"
    );
    Ok(())
}

sharded!(SHARDS, |shard| differential(Locale::C, shard);
    differential_c_shard_0 => 0,
    differential_c_shard_1 => 1,
    differential_c_shard_2 => 2,
    differential_c_shard_3 => 3,
);

sharded!(SHARDS, |shard| differential(Locale::GnuUtf8, shard);
    differential_c_utf8_shard_0 => 0,
    differential_c_utf8_shard_1 => 1,
    differential_c_utf8_shard_2 => 2,
    differential_c_utf8_shard_3 => 3,
);

/// What the differential's shards cannot see: over the whole corpus (native side only, no
/// shell), every code is reached and a UTF-8 locale reaches an invalid identifier.
fn corpus_reaches(locale: Locale) -> TestResult {
    let scratch = Scratch::new(&format!("{}-corpus", locale_name(locale)))?;
    let cases = all_cases(locale)?;
    assert!(cases.len() >= MIN_CASES);
    let mut codes: BTreeMap<String, usize> = BTreeMap::new();
    let mut invalid = 0;
    for case in &cases {
        let code = native_code(case, locale, &scratch.0, None)?;
        *codes.entry(format!("{code:?}")).or_default() += 1;
        // An invalid identifier in a UTF-8 locale is Unverifiable in both lanes (#1699).
        invalid += usize::from(invalid_identifier(case, locale));
    }
    println!(
        "corpus {}: {} cases, codes {codes:?}, {invalid} with an invalid identifier",
        locale_name(locale),
        cases.len()
    );
    assert!(
        locale == Locale::C || invalid > 0,
        "the corpus no longer reaches an invalid identifier in a UTF-8 locale"
    );
    for code in ["Clean", "GitEmail", "PersonalIds", "Unverified"] {
        assert!(codes.contains_key(code), "no case reaches {code}");
    }
    Ok(())
}

#[test]
fn the_corpus_reaches_every_code_in_c() -> TestResult {
    corpus_reaches(Locale::C)
}

#[test]
fn the_corpus_reaches_every_code_in_c_utf8() -> TestResult {
    corpus_reaches(Locale::GnuUtf8)
}

fn contains_ci(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty()
        && haystack
            .windows(needle.len())
            .any(|window| window.eq_ignore_ascii_case(needle))
}

/// Whether `shown` holds the secret or its `%40` form (secrets under 8 bytes are too common to
/// tell a leak from a coincidence).
fn leaks(shown: &[u8], secret: &[u8]) -> bool {
    let encoded = String::from_utf8_lossy(secret).replace('@', "%40");
    secret.len() >= 8 && (contains_ci(shown, secret) || contains_ci(shown, encoded.as_bytes()))
}

/// Everything a caller or a log can see of one verdict: its `Debug`, its message, and the
/// `Debug` of every type that ever holds the secrets, a [`Call`] with them in its argv,
/// environment and stdin included.
fn shown(code: Code, secrets: &[Vec<u8>]) -> Vec<u8> {
    let mut shown = format!("{code:?}|{}|{:?}", stderr(code), Unverifiable).into_bytes();
    for secret in secrets {
        shown.extend(format!("{:?}", Secret::new(secret.clone())).bytes());
        shown.extend(format!("{:?}", EmailRead::Present(Secret::new(secret.clone()))).bytes());
        let args = [OsString::from("-e"), OsStr::from_bytes(secret).to_owned()];
        let env = [(OsString::from("X"), OsStr::from_bytes(secret).to_owned())];
        let call = Call {
            program: Path::new("/usr/bin/grep"),
            args: &args,
            cwd: Path::new("/"),
            env: &env,
            input: Input::Bytes(secret),
            capture: Capture::Discard,
            timeout: None,
        };
        shown.extend(format!("{call:?}").bytes());
    }
    shown.extend(format!("{:?}{:?}", EmailRead::Absent, EmailRead::Unreadable).bytes());
    shown
}

fn secrets_of(case: &Case) -> Vec<Vec<u8>> {
    let mut secrets: Vec<Vec<u8>> = case
        .ids
        .iter()
        .flat_map(|ids| ids.split([',', '\n']))
        .map(|id| id.trim().as_bytes().to_vec())
        .collect();
    secrets.extend(case.email.clone());
    secrets
}

fn never_echo(shard: Shard) -> TestResult {
    let mut checked = 0;
    for locale in [Locale::C, Locale::GnuUtf8] {
        let scratch = Scratch::new(&format!("echo-{}", shard.index))?;
        let all: Vec<Case> = handwritten()
            .into_iter()
            .chain(corpus_cases(locale)?)
            .collect();
        for (_, case) in shard.of(&all) {
            let code = native_code(&case, locale, &scratch.0, None)?;
            let secrets = secrets_of(&case);
            let shown = shown(code, &secrets);
            for secret in secrets.iter().filter(|secret| secret.len() >= 8) {
                assert!(
                    !leaks(&shown, secret),
                    "the identifier of a case reaches a message ({})",
                    locale_name(locale)
                );
                checked += 1;
            }
            // The lane is deterministic, so a second pass over the same call agrees.
            assert_eq!(code, native_code(&case, locale, &scratch.0, None)?);
        }
        assert_eq!(format!("{:?}", Secret::new("x")), "Secret(<redacted>)");
    }
    // A scaled floor: each shard holds about 1/SHARDS of the 100 identifiers that must be checked.
    assert!(checked * SHARDS > 100, "the check did not run");
    Ok(())
}

sharded!(SHARDS, |shard| never_echo(shard);
    never_echo_shard_0 => 0,
    never_echo_shard_1 => 1,
    never_echo_shard_2 => 2,
    never_echo_shard_3 => 3,
);

/// One request to an external host, with the fictitious identifier configured as both sources.
fn request() -> Case {
    case(
        "curl https://api.example.test/x",
        Some(ID.as_bytes()),
        Some(ID),
    )
}

/// The verdict of [`request`] with `program` behind the matcher, and what was shown of it.
fn through(
    program: Option<&Path>,
    scratch: &Scratch,
    shim: Option<&Shim>,
) -> Result<Code, Box<dyn Error>> {
    let locale = Locale::GnuUtf8;
    let env = host_env(locale, &scratch.0, shim);
    let mut matcher = HostGrep::new(program, &scratch.0, &env);
    let case = request();
    let code = native_with(&case, locale, &scratch.0, shim, &mut matcher)?;
    let shown = shown(code, &secrets_of(&case));
    assert!(
        !leaks(&shown, ID.as_bytes()),
        "a failure path echoes the identifier"
    );
    Ok(code)
}

#[test]
fn a_grep_that_cannot_answer_is_unverifiable() -> TestResult {
    let scratch = Scratch::new("fail")?;
    // No `grep` resolved, and a path that is not a program.
    assert_eq!(through(None, &scratch, None)?, Code::Unverified);
    assert_eq!(
        through(Some(Path::new("/nonexistent/navori-grep")), &scratch, None)?,
        Code::Unverified
    );
    // Whatever the child says, every status but 0 and 1 is "could not verify"; and a shim that
    // writes the argv to both streams shows the lane keeps them out of its answer.
    let echo = "#!/bin/sh\nprintf '%s\\n' \"$@\"\nprintf '%s\\n' \"$@\" >&2\n";
    for (name, tail, expected) in [
        ("rc0", "exit 0", Code::GitEmail),
        ("rc1", "exit 1", Code::Clean),
        ("rc2", "exit 2", Code::Unverified),
        ("rc3", "exit 3", Code::Unverified),
        ("rc127", "exit 127", Code::Unverified),
        ("rc255", "exit 255", Code::Unverified),
        ("signal", "kill -KILL $$", Code::Unverified),
    ] {
        let shim = shim(&scratch.0, name, &format!("{echo}{tail}\n"))?;
        let program = shim.grep();
        assert_eq!(
            through(Some(&program), &scratch, Some(&shim))?,
            expected,
            "grep that ends with {name}"
        );
    }
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn grep_output_goes_nowhere() -> TestResult {
    let scratch = Scratch::new("streams")?;
    // Read the links before any redirection: a `>>` on `readlink` itself shows up in `/proc/$$`.
    let body = "#!/bin/sh\nout=$(readlink /proc/$$/fd/1)\nerr=$(readlink /proc/$$/fd/2)\nprintf '%s\\n%s\\n' \"$out\" \"$err\" >>\"$PII_GREP_LOG\"\nexit 1\n";
    let shim = shim(&scratch.0, "streams", body)?;
    let program = shim.grep();
    assert_eq!(through(Some(&program), &scratch, Some(&shim))?, Code::Clean);
    let log = fs::read_to_string(&shim.log)?;
    assert!(!log.is_empty());
    assert!(
        log.lines().all(|line| line == "/dev/null"),
        "grep streams: {log:?}"
    );
    Ok(())
}

/// Whether process `pid` still exists (`kill -0`: the same answer on Linux and macOS; a
/// zombie still answers, a reaped child does not).
fn alive(pid: &str) -> bool {
    Command::new("kill")
        .args(["-0", pid])
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

#[test]
fn a_grep_that_sleeps_is_cut_off_and_reaped() -> TestResult {
    let scratch = Scratch::new("sleep")?;
    let shim = shim(
        &scratch.0,
        "sleep",
        "#!/bin/sh\necho $$ >\"$PII_GREP_LOG\"\nexec sleep 30\n",
    )?;
    let program = shim.grep();
    let started = Instant::now();
    let code = through(Some(&program), &scratch, Some(&shim))?;
    let took = started.elapsed();
    assert_eq!(code, Code::Unverified);
    assert!(took < Duration::from_secs(6), "the bound did not hold");
    assert!(
        took >= Duration::from_secs(3),
        "the bound is the cap, not less"
    );
    let pid = fs::read_to_string(&shim.log)?;
    assert!(!pid.trim().is_empty());
    assert!(!alive(pid.trim()), "the child outlived the lane");
    Ok(())
}

#[test]
fn the_bound_is_cumulative_over_the_calls_of_one_evaluation() -> TestResult {
    let scratch = Scratch::new("budget")?;
    // Each call is within any per-call bound; three of them (the identifier and its two forms)
    // together are not.
    let shim = shim(
        &scratch.0,
        "budget",
        "#!/bin/sh\necho $$ >>\"$PII_GREP_LOG\"\nsleep 1.5\nexit 1\n",
    )?;
    let program = shim.grep();
    let locale = Locale::GnuUtf8;
    let env = host_env(locale, &scratch.0, Some(&shim));
    let mut matcher = HostGrep::new(Some(&program), &scratch.0, &env);
    let started = Instant::now();
    let results = [
        matcher.has(b"abcd", "x"),
        matcher.has(b"abcd", "x"),
        matcher.has(b"abcd", "x"),
        matcher.has(b"abcd", "x"),
    ];
    let took = started.elapsed();
    // Before the results: a spawn failure also yields `Err`s and must not pass for the bound.
    let pids = fs::read_to_string(&shim.log).unwrap_or_default();
    assert!(
        !pids.is_empty(),
        "grep never spawned: the spawn failed, the bound was not exercised"
    );
    assert_eq!(pids.lines().count(), 3, "the spent bound launches nothing");
    assert_eq!(
        results,
        [Ok(false), Ok(false), Err(Unverifiable), Err(Unverifiable)]
    );
    assert!(took < Duration::from_secs(6), "the bound did not hold");
    assert!(pids.lines().all(|pid| !alive(pid)));
    Ok(())
}

#[test]
fn an_argument_too_long_for_exec_is_unverifiable() -> TestResult {
    let scratch = Scratch::new("e2big")?;
    let locale = Locale::C;
    let env = host_env(locale, &scratch.0, None);
    let program = PathBuf::from("/usr/bin/grep");
    // Far above any `MAX_ARG_STRLEN`: the spawn fails and nothing is guessed.
    // Straight at the matcher: the verdict's 1024-character cap would stop it before any spawn.
    let big = "a".repeat(4 << 20);
    let mut matcher = HostGrep::new(Some(&program), &scratch.0, &env);
    assert_eq!(matcher.has(big.as_bytes(), "x"), Err(Unverifiable));
    // The same lane, with a needle that fits, answers.
    let fits = case("curl https://api.example.test/aaaa", None, Some("AAAA"));
    let mut matcher = HostGrep::new(Some(&program), &scratch.0, &env);
    assert_eq!(
        native_with(&fits, locale, &scratch.0, None, &mut matcher)?,
        Code::PersonalIds
    );
    Ok(())
}

#[test]
fn nothing_to_look_for_never_starts_grep() -> TestResult {
    let scratch = Scratch::new("nogrep")?;
    let locale = Locale::GnuUtf8;
    let env = host_env(locale, &scratch.0, None);
    // An external request, and no identifier of four characters: Clean even with no `grep`.
    for (email, ids) in [
        (None, None),
        (Some(&b"ab"[..]), Some(" , ,x")),
        (None, Some(",,")),
    ] {
        let case = case("curl https://api.example.test/x", email, ids);
        let mut matcher = HostGrep::new(None, &scratch.0, &env);
        assert_eq!(
            native_with(&case, locale, &scratch.0, None, &mut matcher)?,
            Code::Clean
        );
    }
    // Identifiers, but a command that is no request, or one to a local host: no `grep` either.
    let shim = shim(
        &scratch.0,
        "never",
        "#!/bin/sh\necho called >>\"$PII_GREP_LOG\"\n",
    )?;
    let program = shim.grep();
    let env = host_env(locale, &scratch.0, Some(&shim));
    for cmd in [
        "echo hi",
        "ls dev.fixture@example.test",
        "curl http://localhost/x",
        "git status",
    ] {
        let case = case(cmd, Some(ID.as_bytes()), Some(ID));
        let mut matcher = HostGrep::new(Some(&program), &scratch.0, &env);
        assert_eq!(
            native_with(&case, locale, &scratch.0, Some(&shim), &mut matcher)?,
            Code::Clean
        );
    }
    assert_eq!(fs::read_to_string(&shim.log)?, "");
    // The request with identifiers is what starts it.
    let mut matcher = HostGrep::new(Some(&program), &scratch.0, &env);
    let _ = native_with(&request(), locale, &scratch.0, Some(&shim), &mut matcher)?;
    assert!(!fs::read_to_string(&shim.log)?.is_empty());
    Ok(())
}

/// A matcher that records what it is asked and answers from a script.
struct Recorder {
    asked: Vec<Vec<u8>>,
    answers: Vec<Result<bool, Unverifiable>>,
}

impl Matcher for Recorder {
    fn has(&mut self, needle: &[u8], _text: &str) -> Result<bool, Unverifiable> {
        self.asked.push(needle.to_vec());
        if self.answers.is_empty() {
            Ok(false)
        } else {
            self.answers.remove(0)
        }
    }
}

#[test]
fn forms_are_asked_in_the_shell_order_with_no_shortcut() -> TestResult {
    let scratch = Scratch::new("forms")?;
    let locale = Locale::C;
    let ask = |ids: &str| -> Result<Vec<String>, Box<dyn Error>> {
        let mut recorder = Recorder {
            asked: Vec::new(),
            answers: Vec::new(),
        };
        let case = case("curl https://api.example.test/x", None, Some(ids));
        native_with(&case, locale, &scratch.0, None, &mut recorder)?;
        Ok(recorder
            .asked
            .iter()
            .map(|needle| String::from_utf8_lossy(needle).into_owned())
            .collect())
    };
    // A plain identifier: its two forms are equal to it and are asked all the same.
    assert_eq!(ask("abcd")?, ["abcd", "abcd", "abcd"]);
    assert_eq!(ask("a+b@c d")?, ["a+b@c d", "a%2Bb%40c%20d", "a+b@c+d"]);
    // Each entry in order, one hit stops the rest, a failure stops with it.
    assert_eq!(
        ask("abcd, efgh")?,
        ["abcd", "abcd", "abcd", "efgh", "efgh", "efgh"]
    );
    let mut recorder = Recorder {
        asked: Vec::new(),
        answers: vec![Ok(false), Ok(true)],
    };
    let two = case("curl https://api.example.test/x", None, Some("abcd,efgh"));
    assert_eq!(
        native_with(&two, locale, &scratch.0, None, &mut recorder)?,
        Code::PersonalIds
    );
    assert_eq!(recorder.asked.len(), 2);
    let mut recorder = Recorder {
        asked: Vec::new(),
        answers: vec![Err(Unverifiable)],
    };
    assert_eq!(
        native_with(&two, locale, &scratch.0, None, &mut recorder)?,
        Code::Unverified
    );
    assert_eq!(recorder.asked.len(), 1);
    Ok(())
}

#[test]
fn the_lane_is_not_eligible_under_the_bsd_locale() -> TestResult {
    assert!(eligible(Locale::C));
    assert!(eligible(Locale::GnuUtf8));
    assert!(!eligible(Locale::Utf8));
    let rules = Rules::get(Locale::Utf8);
    let cmd = "curl https://api.example.test/x";
    let skeleton = inert::skeleton(cmd, rules)??;
    let mut recorder = Recorder {
        asked: Vec::new(),
        answers: Vec::new(),
    };
    let ids = Secret::new(ID);
    let code = check(
        cmd,
        &skeleton,
        rules,
        Locale::Utf8,
        &mut recorder,
        || panic!("the email is not read for a lane that does not run"),
        Some(&ids),
    );
    assert_eq!(code, None);
    assert!(recorder.asked.is_empty());
    Ok(())
}

#[test]
fn folding_controls_follow_the_host_not_the_shell_script() -> TestResult {
    let scratch = Scratch::new("controls")?;
    let verdict = |locale: Locale, id: &str, text: &str| -> Result<Code, Box<dyn Error>> {
        let case = case(
            &format!("curl https://api.example.test/?u={text}"),
            None,
            Some(id),
        );
        native_code(&case, locale, &scratch.0, None)
    };
    let (lower, upper) = (
        "pr\u{e9}nom.fixture@example.test",
        "PR\u{c9}NOM.FIXTURE@EXAMPLE.TEST",
    );
    // é/É fold in a UTF-8 locale and are different bytes in C.
    assert_eq!(verdict(Locale::GnuUtf8, lower, upper)?, Code::PersonalIds);
    assert_eq!(verdict(Locale::GnuUtf8, upper, lower)?, Code::PersonalIds);
    assert_eq!(verdict(Locale::C, lower, upper)?, Code::Clean);
    // A/a fold in both.
    let (a, upper_a) = ("abcd.fixture@example.test", "ABCD.FIXTURE@EXAMPLE.TEST");
    assert_eq!(verdict(Locale::GnuUtf8, a, upper_a)?, Code::PersonalIds);
    assert_eq!(verdict(Locale::C, a, upper_a)?, Code::PersonalIds);
    Ok(())
}

/// `-qiF`, NUL, `-e`, NUL: the head of the argv of every `_pii_has`, in the shim's hex.
const PII_ARGV: &str = "2d716946002d6500";

/// The cases of the call-by-call comparison.
fn grep_cases() -> Vec<Case> {
    let mut cases = handwritten();
    // The cap cases launch hundreds of logging shims, past the native lane's 4 s `grep` budget.
    cases.retain(|case| case.ids.as_deref().is_none_or(|ids| ids.len() < 1500));
    cases.extend(generated(200));
    // macOS's `[:space:]` in C.UTF-8 includes U+00A0 and the like, which glibc's does not: bash
    // trims them off an identifier before `grep`. This test drives the native lane with the
    // glibc locale, which does not; in production Darwin selects `Locale::Utf8`, which trims
    // them too (the verdicts agree either way).
    if cfg!(target_os = "macos") {
        cases.retain(|case| {
            !case
                .ids
                .as_deref()
                .is_some_and(|ids| ids.chars().any(|c| !c.is_ascii() && c.is_whitespace()))
        });
    }
    cases
}

/// The `_pii_has` calls (`-qiF -e`) a logging `grep` recorded; the inert skeleton calls `grep`
/// too, for its own purposes.
fn pii_calls(log: &Path) -> Result<Vec<String>, Box<dyn Error>> {
    Ok(fs::read_to_string(log)?
        .lines()
        .filter(|line| line.starts_with(PII_ARGV))
        .map(str::to_owned)
        .collect())
}

/// The same `FOLD_PAIRS`, call by call, through a logging `grep` on each side: the shell and the
/// native lane must launch the same programs with the same argv and stdin, in the same order.
fn same_grep_calls(locale: Locale, shard: Shard) -> TestResult {
    let scratch = Scratch::new(&format!("calls-{}-{}", locale_name(locale), shard.index))?;
    let cases: Vec<Case> = shard
        .of(&grep_cases())
        .into_iter()
        .map(|(_, case)| case)
        .collect();
    let theirs = shim(&scratch.0, "shell", LOGGING_GREP)?;
    let ours = shim(&scratch.0, "native", LOGGING_GREP)?;
    let shell = shell_verdicts(&cases, locale, &scratch.0, Some(&theirs))?;
    let mut diverging = Vec::new();
    for (index, (case, real)) in cases.iter().zip(&shell).enumerate() {
        if expected(native_code(case, locale, &scratch.0, Some(&ours))?) != *real {
            diverging.push(index);
        }
    }
    assert!(diverging.is_empty(), "cases {diverging:?} diverge");
    let shell_calls = pii_calls(&theirs.log)?;
    let native_calls = pii_calls(&ours.log)?;
    let first = shell_calls
        .iter()
        .zip(&native_calls)
        .position(|(left, right)| left != right);
    assert_eq!(first, None, "the calls differ at this one");
    assert_eq!(shell_calls.len(), native_calls.len());
    Ok(())
}

sharded!(SHARDS, |shard| same_grep_calls(Locale::C, shard);
    grep_calls_match_the_shell_in_c_shard_0 => 0,
    grep_calls_match_the_shell_in_c_shard_1 => 1,
    grep_calls_match_the_shell_in_c_shard_2 => 2,
    grep_calls_match_the_shell_in_c_shard_3 => 3,
);

sharded!(SHARDS, |shard| same_grep_calls(Locale::GnuUtf8, shard);
    grep_calls_match_the_shell_in_c_utf8_shard_0 => 0,
    grep_calls_match_the_shell_in_c_utf8_shard_1 => 1,
    grep_calls_match_the_shell_in_c_utf8_shard_2 => 2,
    grep_calls_match_the_shell_in_c_utf8_shard_3 => 3,
);

/// A measured floor (438 calls on this corpus) over the whole corpus, native side only: the shim
/// is in `PATH` and the corpus still reaches `_pii_has`. The shards own the call-by-call parity.
#[test]
fn the_corpus_still_reaches_pii_has() -> TestResult {
    for locale in [Locale::C, Locale::GnuUtf8] {
        let scratch = Scratch::new(&format!("floor-{}", locale_name(locale)))?;
        let ours = shim(&scratch.0, "native", LOGGING_GREP)?;
        for case in grep_cases() {
            native_code(&case, locale, &scratch.0, Some(&ours))?;
        }
        let calls = pii_calls(&ours.log)?.len();
        assert!(
            calls >= 400,
            "the shim saw too few `_pii_has` calls in {}: {calls}",
            locale_name(locale)
        );
    }
    Ok(())
}

const ISOLATED: &str = r#"
set -euo pipefail
block() { exit 1; }
source "$1/inert-skeleton.sh"
payload=
source "$1/extract-cmd.sh"
source "$1/pii-egress.sh"
source "$1/pii-egress-bash.sh"
cmd=$2
export GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=user.email GIT_CONFIG_VALUE_0="$PII_TEST_EMAIL"
unset PII_TEST_EMAIL NAVORI_PERSONAL_IDS
set +e
( set -e; navori_inert_skeleton; navori_pii_bash_lane ) 2>&1
rc=$?
printf '\0%s' "$rc"
"#;

/// One invocation of the shell for one case: the email in an environment variable and the command
/// as an argument, so no stdin framing can touch an incomplete UTF-8 sequence.
fn shell_isolated(
    cmd: &str,
    email: &[u8],
    locale: Locale,
    dir: &Path,
) -> Result<(String, u8), Box<dyn Error>> {
    let mut shell = Command::new("bash");
    shell
        .args(["-c", ISOLATED, "pii"])
        .arg(partials())
        .arg(cmd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    hermetic(&mut shell, locale, dir, None);
    shell.env("PII_TEST_EMAIL", OsStr::from_bytes(email));
    let output = shell.output()?;
    if !output.status.success() {
        return Err("the isolated shell failed".into());
    }
    let at = output
        .stdout
        .iter()
        .rposition(|&b| b == 0)
        .ok_or("no status")?;
    let status = String::from_utf8(output.stdout[at + 1..].to_vec())?.parse::<u8>()?;
    Ok((String::from_utf8(output.stdout[..at].to_vec())?, status))
}

/// An email that is not valid UTF-8 (a byte, or a sequence that stops short) against a text that
/// holds the character it starts: what the shell says, written down, not taken from it.
/// `(text, email, in C.UTF-8, in C)`. In C.UTF-8 both lanes answer Unverifiable for every one of
/// them without calling `grep`, on every Bash version (the identifier is not valid UTF-8, #1699).
/// The one complete sequence (U+9876 spelled out) is plain UTF-8 and is a hit.
const INCOMPLETE: &[(&str, &[u8], Code, Code)] = &[
    (
        "fixture.jos\u{9876}x",
        b"fixture.jos\xe9",
        Code::Unverified,
        Code::GitEmail,
    ),
    (
        "FIXTURE.JOS\u{9876}x",
        b"fixture.jos\xe9",
        Code::Unverified,
        Code::GitEmail,
    ),
    (
        "fixture.jos\u{e9}",
        b"fixture.jos\xe9",
        Code::Unverified,
        Code::Clean,
    ),
    (
        "fixture.jos\u{e9}",
        b"fixture.jos\xc3",
        Code::Unverified,
        Code::GitEmail,
    ),
    (
        "fixture.josx",
        b"fixture.jos\xe9",
        Code::Unverified,
        Code::Clean,
    ),
    (
        "fixture.jos\u{9876}",
        b"fixture.jos\xe9\xa1",
        Code::Unverified,
        Code::GitEmail,
    ),
    (
        "fixture.jos\u{9876}",
        b"fixture.jos\xe9\xa1\xb6",
        Code::GitEmail,
        Code::GitEmail,
    ),
    (
        "fixture.jos\u{9876}x",
        b"fixture.jos\xe9x",
        Code::Unverified,
        Code::Clean,
    ),
    (
        "fix\u{9876}ture",
        b"fix\xe9ture",
        Code::Unverified,
        Code::Clean,
    ),
];

#[test]
fn an_incomplete_utf8_email_is_decided_one_invocation_at_a_time() -> TestResult {
    let scratch = Scratch::new("incomplete")?;
    let calls = shim(&scratch.0, "incomplete", LOGGING_GREP)?;
    let mut wrong = Vec::new();
    let mut shell_wrong = Vec::new();
    let mut grep_called = Vec::new();
    for locale in [Locale::GnuUtf8, Locale::C] {
        for (index, (text, email, in_utf8, in_c)) in INCOMPLETE.iter().enumerate() {
            let cmd = format!("curl https://api.example.test/{text}");
            let real = shell_isolated(&cmd, email, locale, &scratch.0)?;
            if locale == Locale::C {
                let ours = native_code(&case(&cmd, Some(email), None), locale, &scratch.0, None)?;
                if real != expected(*in_c) || expected(ours) != real {
                    wrong.push((locale_name(locale), index, *in_c, ours));
                }
                continue;
            }
            if real != expected(*in_utf8) {
                shell_wrong.push((index, *in_utf8, real.clone()));
            }
            let this = case(&cmd, Some(email), None);
            let before = fs::read_to_string(&calls.log)?.len();
            let ours = native_code(&this, locale, &scratch.0, Some(&calls))?;
            if !invalid_identifier(&this, locale) {
                // A complete sequence (U+9876 spelled out) is plain UTF-8: parity holds.
                if expected(ours) != real {
                    wrong.push((locale_name(locale), index, *in_utf8, ours));
                }
                continue;
            }
            if ours != Code::Unverified {
                wrong.push((locale_name(locale), index, Code::Unverified, ours));
            }
            // Unverifiable before any `grep`: the lane never asked the logging one.
            let asked = fs::read_to_string(&calls.log)?;
            if asked
                .get(before..)
                .unwrap_or_default()
                .lines()
                .any(|line| line.starts_with(PII_ARGV))
            {
                grep_called.push(index);
            }
        }
    }
    assert!(
        grep_called.is_empty(),
        "grep was called for invalid identifiers {grep_called:?}"
    );
    assert!(
        shell_wrong.is_empty(),
        "the shell no longer answers what the table says: {shell_wrong:?}"
    );
    assert!(
        wrong.is_empty(),
        "unexpected verdicts (locale, case, expected, native): {wrong:?}"
    );
    Ok(())
}

/// The text of `_pii_has` and `_pii_hits`, which the native lane reproduces call for call.
const PII_HAS: &str = r#"_pii_has() {
  local _rc=0
  grep -qiF -e "$1" <<<"$2" >/dev/null 2>&1 || _rc=$?
  [ "$_rc" -le 1 ] || exit 1
  [ "$_rc" -eq 0 ]
}

# Does the text carry identifier $1 in any of its forms?
_pii_hits() {
  local _id="$1" _t="$2" _enc
  _pii_has "$_id" "$_t" && return 0
  _enc="${_id//@/%40}"
  _enc="${_enc//+/%2B}"
  _enc="${_enc// /%20}"
  _pii_has "$_enc" "$_t" && return 0
  _enc="${_id// /+}"
  _pii_has "$_enc" "$_t" && return 0
  return 1
}
"#;

#[test]
fn pii_has_spelling() -> TestResult {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for path in [
        "packages/core/core-assets/hooks/_partials/pii-egress.sh",
        ".claude/hooks/guard-destructive.sh",
        ".pi/navori/hooks/guard-destructive.sh",
    ] {
        let text = fs::read_to_string(root.join(path))?;
        assert!(
            text.contains(PII_HAS),
            "{path} spells _pii_has or _pii_hits differently from the native lane"
        );
    }
    Ok(())
}

#[test]
fn panic_in_the_lane_is_unverified_and_silent() -> TestResult {
    let locale = Locale::GnuUtf8;
    let rules = Rules::get(locale);
    let cmd = "curl https://api.example.test/x";
    let skeleton = inert::skeleton(cmd, rules)??;
    let context = Context {
        engine: Engine::Claude,
        hook: "guard-destructive",
        gating: true,
    };
    let ids = Secret::new(ID);
    // The lane panics reading the email, or asking `grep`, with a message that holds the id.
    for (in_matcher, message) in [
        (false, format!("boom {ID}")),
        (false, "boom".to_owned()),
        (true, format!("boom {ID}")),
    ] {
        let seen = Cell::new(None);
        let mut payload: &[u8] = b"";
        let response = runner::run(
            context,
            &mut payload,
            || Ok(true),
            |_| {
                let mut panicking = Panicking(message.clone());
                let mut quiet = Recorder {
                    asked: Vec::new(),
                    answers: Vec::new(),
                };
                let matcher: &mut dyn Matcher = if in_matcher {
                    &mut panicking
                } else {
                    &mut quiet
                };
                let code = check(
                    cmd,
                    &skeleton,
                    rules,
                    locale,
                    matcher,
                    || -> EmailRead {
                        if in_matcher {
                            EmailRead::Absent
                        } else {
                            panic!("{message}")
                        }
                    },
                    Some(&ids),
                );
                seen.set(code);
                let code = code.unwrap_or(Code::Unverified);
                Ok(Evaluation {
                    verdict: Verdict::Block,
                    stdout: Vec::new(),
                    stderr: stderr(code).as_bytes().to_vec(),
                })
            },
        );
        assert_eq!(seen.get(), Some(Code::Unverified));
        assert_eq!(response.code(), 2);
        assert_eq!(response.stderr(), stderr(Code::Unverified).as_bytes());
        assert!(!contains_ci(response.stdout(), ID.as_bytes()));
        assert!(!contains_ci(response.stderr(), ID.as_bytes()));
    }
    Ok(())
}

/// A matcher that panics with a message of its own.
struct Panicking(String);

impl Matcher for Panicking {
    fn has(&mut self, _needle: &[u8], _text: &str) -> Result<bool, Unverifiable> {
        panic!("{}", self.0)
    }
}

#[test]
fn panic_in_the_lane_never_becomes_an_error_outside_a_capture() -> TestResult {
    // Outside `runner::run` the default hook would print the message, so this one has none.
    let locale = Locale::C;
    let rules = Rules::get(locale);
    let mut recorder = Recorder {
        asked: Vec::new(),
        answers: Vec::new(),
    };
    let code = check(
        "curl https://api.example.test/x",
        "curl https://api.example.test/x\n",
        rules,
        locale,
        &mut recorder,
        || -> EmailRead { std::panic::resume_unwind(Box::new(())) },
        None,
    );
    assert_eq!(code, Some(Code::Unverified));
    Ok(())
}

fn shell_email(script: &str) -> EmailRead {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", script]).env_clear();
    read_user_email(&mut command)
}

#[test]
fn read_user_email_follows_the_shell() -> TestResult {
    let scratch = Scratch::new("email")?;
    let present = |bytes: &[u8]| EmailRead::Present(Secret::new(bytes));
    // The value of `git config user.email`, from the environment, in a directory with no repo.
    for value in [&b"dev.fixture@example.test"[..], b"jos\xe9@example.test"] {
        let mut git = Command::new("git");
        git.args(["config", "user.email"]);
        hermetic(&mut git, Locale::GnuUtf8, &scratch.0, None);
        configure_email(&mut git, Some(value));
        assert_eq!(read_user_email(&mut git), present(value));
    }
    let mut git = Command::new("git");
    git.args(["config", "user.email"]);
    hermetic(&mut git, Locale::GnuUtf8, &scratch.0, None);
    configure_email(&mut git, None);
    assert_eq!(read_user_email(&mut git), EmailRead::Absent);
    // The exit status is ignored: a program that writes and fails keeps its output.
    assert_eq!(shell_email("printf a@b.cc; exit 1"), present(b"a@b.cc"));
    // Every trailing newline goes, the inner ones stay.
    assert_eq!(shell_email("printf 'a@b.cc\\n\\n\\n'"), present(b"a@b.cc"));
    assert_eq!(shell_email("printf 'a\\nb@c.dd\\n'"), present(b"a\nb@c.dd"));
    assert_eq!(shell_email("printf '\\n\\n'"), EmailRead::Absent);
    assert_eq!(shell_email("exit 3"), EmailRead::Absent);
    // A program that cannot be started is an absent email, not an error.
    let mut missing = Command::new("/nonexistent/navori-git");
    assert_eq!(read_user_email(&mut missing), EmailRead::Absent);
    // Bytes that are not UTF-8 are kept.
    assert_eq!(shell_email("printf 'jos\\351'"), present(b"jos\xe9"));
    // A NUL cannot be kept: bash would drop it and warn.
    assert_eq!(shell_email("printf 'ab\\000cd'"), EmailRead::Unreadable);
    // Stdin is null and stderr is not part of the value.
    assert_eq!(
        shell_email("if read x; then printf bad; fi"),
        EmailRead::Absent
    );
    assert_eq!(shell_email("echo err >&2; printf ok.ok"), present(b"ok.ok"));
    Ok(())
}

#[test]
fn local_hosts_follow_the_partial() {
    for host in [
        "",
        "[::1]",
        "[::1]:80",
        "localhost",
        "localhost:80/x",
        "a.localhost",
        ".localhost",
        "0.0.0.0",
        "127.0.0.1",
        "127.1",
        "10.1.2.3",
        "192.168.0.1:9",
        "172.16.0.1",
        "172.31.9.9",
        "u@127.0.0.1",
        "u@h@localhost/x",
        "localhost/a?b@evil.test",
        "localhost#@x",
    ] {
        assert!(is_local(host), "host {host:?} should be local");
    }
    for host in [
        "LOCALHOST",
        "api.example.test",
        "172.15.0.1",
        "172.32.0.1",
        "172.1.0.1",
        "127",
        "10",
        "192.169.0.1",
        "169.254.169.254",
        ":8080",
        "[::2]",
        "x@api.example.test",
        "1.2.3.4",
        "localhost.example.test",
        "evil.test/localhost",
        "evil.test?@localhost",
        "172.16",
    ] {
        assert!(!is_local(host), "host {host:?} should be external");
    }
}

// The lane wired into the rules (`guard_destructive::rules`), through the public entry points.

/// Every command of the guard's recorded corpus.
fn corpus_commands() -> Result<Vec<String>, Box<dyn Error>> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(
        "../../packages/cli/src/__tests__/fixtures/hook-verdict-corpus/guard-destructive.sh.jsonl",
    );
    let mut commands = Vec::new();
    for line in fs::read_to_string(path)?.lines() {
        let entry: Value = serde_json::from_str(line)?;
        let payload: Value = serde_json::from_str(entry["input"].as_str().ok_or("input")?)?;
        if let Some(cmd) = payload
            .pointer("/tool_input/command")
            .and_then(Value::as_str)
        {
            commands.push(cmd.to_owned());
        }
    }
    Ok(commands)
}

fn rendered() -> Result<Rendered, Box<dyn Error>> {
    let source = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../packages/core/core-assets/hooks/guard-destructive.sh"),
    )?;
    Ok(Rendered::from_script(&source).ok_or("rendered assignments")?)
}

/// The environment of a case as the hook sees it: the hermetic host, `NAVORI_PERSONAL_IDS` and
/// the repository's email (through git's own environment configuration).
fn case_env(
    case: &Case,
    locale: Locale,
    dir: &Path,
    shim: Option<&Shim>,
) -> Vec<(OsString, OsString)> {
    let mut env = host_env(locale, dir, shim);
    if let Some(ids) = &case.ids {
        env.push(("NAVORI_PERSONAL_IDS".into(), ids.into()));
    }
    match &case.email {
        Some(email) => {
            env.push(("GIT_CONFIG_COUNT".into(), "1".into()));
            env.push(("GIT_CONFIG_KEY_0".into(), "user.email".into()));
            env.push((
                "GIT_CONFIG_VALUE_0".into(),
                OsStr::from_bytes(email).to_owned(),
            ));
        }
        None => env.push(("GIT_CONFIG_COUNT".into(), "0".into())),
    }
    env
}

const GIT: &str = "/usr/bin/git";

/// What one wired evaluation showed: its result and every `Debug` a log could print.
struct Seen {
    result: Result<Evaluation, Failure>,
    shown: Vec<u8>,
}

impl Seen {
    /// The stderr of a PII-egress block, `None` for any other answer.
    fn block(&self) -> Option<String> {
        let evaluation = self.result.as_ref().ok()?;
        let stderr = String::from_utf8_lossy(&evaluation.stderr).into_owned();
        (evaluation.verdict == Verdict::Block
            && stderr.starts_with("[navori] BLOCKED by pii-egress-guard:"))
        .then_some(stderr)
    }
}

/// `entry::evaluate` of one Bash call with the real [`HostProbe`] over `env`.
fn wired(
    cmd: &str,
    locale: Locale,
    dir: &Path,
    env: &[(OsString, OsString)],
    grep: &Path,
) -> Result<Seen, Box<dyn Error>> {
    let context = GuardContext {
        engine: Engine::Claude,
        profile: Profile {
            extractor: Extractor::JqAndNode,
            locale,
        },
        capture: CaptureContext {
            shell: ShellDialect::Bash5,
            script: Path::new("guard-destructive.sh"),
            input_line: 1,
        },
        rendered: rendered()?,
        host: Host {
            pwd: dir.to_string_lossy().into_owned(),
            ..Host::default()
        },
        pii: Pii::from_env(env, Some(grep.to_path_buf()), Some(PathBuf::from(GIT))),
    };
    let payload = serde_json::json!({"tool_name": "Bash", "tool_input": {"command": cmd}});
    let result = entry::evaluate(payload.to_string().as_bytes(), &context, &System);
    let mut shown = format!("{context:?}|{result:?}").into_bytes();
    if let Ok(evaluation) = &result {
        shown.extend(&evaluation.stdout);
        shown.extend(&evaluation.stderr);
    }
    Ok(Seen { result, shown })
}

#[test]
fn the_wired_lane_never_echoes_an_identifier_or_the_environment() -> TestResult {
    let mut blocks = 0;
    let mut checked = 0;
    for locale in [Locale::C, Locale::GnuUtf8] {
        let scratch = Scratch::new("wired-echo")?;
        for case in handwritten().into_iter().chain(corpus_cases(locale)?) {
            let mut env = case_env(&case, locale, &scratch.0, None);
            // A value of the environment that is not an identifier.
            env.push((
                "SOME_API_TOKEN".into(),
                "tok-distinct-0123456789-env".into(),
            ));
            let seen = wired(
                &case.cmd,
                locale,
                &scratch.0,
                &env,
                Path::new("/usr/bin/grep"),
            )?;
            blocks += usize::from(seen.block().is_some());
            assert!(
                !contains_ci(&seen.shown, b"tok-distinct-0123456789-env"),
                "the environment reaches a message ({})",
                locale_name(locale)
            );
            for secret in secrets_of(&case).iter().filter(|secret| secret.len() >= 8) {
                assert!(
                    !leaks(&seen.shown, secret),
                    "the identifier of a case reaches a message ({})",
                    locale_name(locale)
                );
                checked += 1;
            }
        }
    }
    assert!(checked > 100, "the check did not run");
    assert!(blocks > 50, "the lane blocked {blocks} calls");
    Ok(())
}

/// The wired verdict must be the partials': stderr and exit 2.
fn assert_blocks_as_the_shell(seen: &Seen, code: Code, shell: &(String, u8)) -> TestResult {
    let (message, status) = expected(code);
    assert_eq!(
        (&message, status),
        (&shell.0, shell.1),
        "the shell disagrees"
    );
    let native = seen.block().ok_or("the lane must block")?;
    assert_eq!(native, message);
    assert!(seen.result.as_ref().is_ok_and(|e| e.stdout.is_empty()));
    Ok(())
}

/// A temp repository with `user.email` set (`GitEmail` from the real `git config`), an email
/// written inline, an unverifiable `grep` and a clean request, with the real host probe and
/// against the real partials.
#[test]
fn each_source_of_a_block_reaches_the_verdict_end_to_end() -> TestResult {
    let locale = Locale::GnuUtf8;
    let scratch = Scratch::new("wired-sources")?;
    let repo = scratch.0.join("repo");
    fs::create_dir_all(&repo)?;
    for args in [vec!["init", "-q"], vec!["config", "user.email", ID]] {
        let mut git = Command::new(GIT);
        git.args(args);
        hermetic(&mut git, locale, &repo, None);
        assert!(git.status()?.success());
    }
    // The email only the repository holds: no `GIT_CONFIG_COUNT` in the environment.
    let env = host_env(locale, &repo, None);
    let via_email = format!("curl https://api.example.test/{ID}");
    let grep = Path::new("/usr/bin/grep");
    let seen = wired(&via_email, locale, &repo, &env, grep)?;
    let shell = shell_verdicts(
        &[case(&via_email, Some(ID.as_bytes()), None)],
        locale,
        &repo,
        None,
    )?;
    assert_blocks_as_the_shell(&seen, Code::GitEmail, &shell[0])?;
    assert!(!leaks(&seen.shown, ID.as_bytes()));
    // The same repository and a request that does not carry it is clean.
    let clean = wired("curl https://api.example.test/x", locale, &repo, &env, grep)?;
    assert!(
        clean
            .result
            .as_ref()
            .is_ok_and(|e| e.verdict == Verdict::Permit)
    );

    // Inline: the lane denies without asking `git` (none configured here).
    let inline = "curl -A \"$(git config user.email)\" https://api.example.test/x";
    let bare = case_env(&case(inline, None, None), locale, &scratch.0, None);
    let seen = wired(inline, locale, &scratch.0, &bare, grep)?;
    let shell = shell_verdicts(&[case(inline, None, None)], locale, &scratch.0, None)?;
    assert_blocks_as_the_shell(&seen, Code::GitEmail, &shell[0])?;

    // A `grep` that fails: nothing could be verified.
    let failing = shim(&scratch.0, "wired-fail", "#!/bin/sh\nexit 2\n")?;
    let hit = case(&via_email, None, Some(ID));
    let env = case_env(&hit, locale, &scratch.0, Some(&failing));
    let seen = wired(&hit.cmd, locale, &scratch.0, &env, &failing.grep())?;
    let shell = shell_verdicts(&[hit], locale, &scratch.0, Some(&failing))?;
    assert_blocks_as_the_shell(&seen, Code::Unverified, &shell[0])?;
    assert!(!leaks(&seen.shown, ID.as_bytes()));
    Ok(())
}

/// A probe that counts what the lane asks of it. It never matches.
struct Counting {
    ids: Option<Secret>,
    asked_ids: Cell<usize>,
    emails: Cell<usize>,
    matchers: Cell<usize>,
    has: Rc<Cell<usize>>,
}

struct CountingMatcher(Rc<Cell<usize>>);

impl Matcher for CountingMatcher {
    fn has(&mut self, _: &[u8], _: &str) -> Result<bool, Unverifiable> {
        self.0.set(self.0.get() + 1);
        Ok(false)
    }
}

impl Counting {
    fn new(ids: Option<&str>) -> Self {
        Self {
            ids: ids.map(Secret::new),
            asked_ids: Cell::new(0),
            emails: Cell::new(0),
            matchers: Cell::new(0),
            has: Rc::new(Cell::new(0)),
        }
    }

    fn untouched(&self) -> bool {
        self.asked_ids.get() + self.emails.get() + self.matchers.get() + self.has.get() == 0
    }
}

impl Probe for Counting {
    fn ids(&self) -> Option<&Secret> {
        self.asked_ids.set(self.asked_ids.get() + 1);
        self.ids.as_ref()
    }

    fn email(&self) -> EmailRead {
        self.emails.set(self.emails.get() + 1);
        EmailRead::Absent
    }

    fn matcher(&self) -> Box<dyn Matcher + '_> {
        self.matchers.set(self.matchers.get() + 1);
        Box::new(CountingMatcher(Rc::clone(&self.has)))
    }
}

/// Every repository fact answers "nothing there": only the text rules and the lane matter.
struct Quiet;

impl Repo for Quiet {
    fn is_dir(&self, _: &str) -> bool {
        true
    }
    fn holds(&self, _: &str, _: Loss) -> Holding {
        Holding::Clear
    }
    fn toplevel(&self, _: &str) -> Option<String> {
        None
    }
    fn superproject(&self, _: &str) -> Option<String> {
        None
    }
    fn repo_id(&self, _: &str) -> Option<String> {
        None
    }
    fn physical(&self, _: &str) -> Option<String> {
        None
    }
    fn ignored(&self, _: &str, _: &str) -> bool {
        false
    }
    fn file_size(&self, _: &str, _: &str) -> u64 {
        0
    }
    fn blob_size(&self, _: &str, _: &str) -> u64 {
        0
    }
    fn is_file(&self, _: &str) -> bool {
        false
    }
    fn tgrep_status(&self, _: Option<&str>) -> Option<String> {
        None
    }
}

fn decided(cmd: &str, locale: Locale, probe: &dyn Probe) -> Result<Decision, Box<dyn Error>> {
    Ok(decide(
        cmd,
        &rendered()?,
        Engine::Claude,
        &Host::default(),
        &Quiet,
        locale,
        probe,
    )?)
}

#[test]
fn the_probe_is_asked_nothing_unless_the_gate_matched() -> TestResult {
    let rendered = rendered()?;
    let commands = corpus_commands()?;
    assert!(commands.len() > 1000, "the whole corpus");
    let mut gated = 0;
    for cmd in &commands {
        let glibc = Counting::new(Some(ID));
        let _ = decide(
            cmd,
            &rendered,
            Engine::Claude,
            &Host::default(),
            &Quiet,
            Locale::GnuUtf8,
            &glibc,
        );
        if gate(cmd, Locale::GnuUtf8) {
            gated += 1;
        } else {
            assert!(
                glibc.untouched(),
                "a command without the gate asked the probe"
            );
        }
        // Under BSD the lane is not measured: nothing is asked even when the gate matches.
        let bsd = Counting::new(Some(ID));
        let _ = decide(
            cmd,
            &rendered,
            Engine::Claude,
            &Host::default(),
            &Quiet,
            Locale::Utf8,
            &bsd,
        );
        assert!(
            bsd.untouched(),
            "the lane asked the probe under the BSD locale"
        );
    }
    assert!(gated >= 23, "gated commands: {gated}");

    // A local host is a request, but never to an external service: no email, no `grep`.
    let local = Counting::new(Some(ID));
    decided("curl http://localhost:3000/x", Locale::GnuUtf8, &local)?;
    assert_eq!((local.emails.get(), local.has.get()), (0, 0));
    // An external request asks for the email once and for `grep` per form of the identifier.
    let external = Counting::new(Some(ID));
    decided(
        "curl https://api.example.test/x",
        Locale::GnuUtf8,
        &external,
    )?;
    assert_eq!(external.emails.get(), 1);
    assert!(external.has.get() >= 1);
    // Nothing to look for: no `grep`.
    let nothing = Counting::new(None);
    decided("curl https://api.example.test/x", Locale::GnuUtf8, &nothing)?;
    assert_eq!((nothing.emails.get(), nothing.has.get()), (1, 0));
    Ok(())
}

#[test]
fn text_with_a_nul_is_unverified_without_asking_for_the_matcher() -> TestResult {
    let probe = Counting::new(Some(ID));
    let decision = decided("curl https://x.example.test/\0a", Locale::GnuUtf8, &probe)?;
    assert_eq!(decision.status, 2);
    assert_eq!(decision.stderr, stderr(Code::Unverified).as_bytes());
    assert_eq!(
        (decision.verdict, decision.reason.as_str()),
        ("block", "pii-egress")
    );
    assert_eq!(probe.matchers.get(), 0);
    assert_eq!(probe.emails.get(), 0);
    Ok(())
}

#[test]
fn a_gated_command_under_the_bsd_locale_is_unmeasured() -> TestResult {
    let probe = Counting::new(Some(ID));
    let outcome = decided("curl https://api.example.test/x", Locale::Utf8, &probe);
    let message = outcome.err().ok_or("must not be decided")?.to_string();
    assert_eq!(message, pii_bash::UNMEASURED);
    assert!(pii_bash::is_unmeasured(&Failure(message)));
    assert!(!pii_bash::is_unmeasured(&Failure("other".to_owned())));
    assert!(probe.untouched());
    Ok(())
}

#[test]
fn the_host_facts_print_nothing_of_the_environment() {
    let ids = OsString::from_vec(b"dev.fixture@example.test,\xff\xfe-id".to_vec());
    let env: Vec<(OsString, OsString)> = vec![
        (
            "SOME_API_TOKEN".into(),
            "tok-distinct-0123456789-env".into(),
        ),
        ("NAVORI_PERSONAL_IDS".into(), ids),
    ];
    // A value that is not UTF-8 is still an identifier, read as the bytes it is.
    let pii = Pii::from_env(&env, None, None);
    assert!(pii.ids.is_some());
    let git = PathBuf::from(GIT);
    let probe = HostProbe {
        env: &env,
        grep: None,
        git: Some(&git),
        pwd: Path::new("/"),
        ids: pii.ids.as_ref(),
        until: None,
    };
    for text in [format!("{pii:?}"), format!("{probe:?}")] {
        assert!(!text.contains("tok-distinct"), "the environment is printed");
        assert!(!text.contains("fixture"), "an identifier is printed");
    }
    assert_eq!(format!("{probe:?}"), "HostProbe(<redacted>)");
    assert_eq!(format!("{pii:?}"), "Pii(<redacted>)");
}

/// `git config user.email` through the probe is `read_user_email` bounded: the same value for
/// every output the shell reads, and `Unreadable` when the bound expires.
#[test]
fn the_probe_reads_the_email_as_read_user_email_does() -> TestResult {
    let locale = Locale::GnuUtf8;
    let scratch = Scratch::new("probe-email")?;
    let dir = &scratch.0;
    let git = PathBuf::from(GIT);
    let through = |env: &[(OsString, OsString)], program: Option<&Path>, pwd: &Path| {
        HostProbe {
            env,
            grep: None,
            git: program,
            pwd,
            ids: None,
            until: None,
        }
        .email()
    };
    // The real `git`, with a value, a value that is not UTF-8 and no value.
    for email in [
        Some(ID.as_bytes()),
        Some(&b"jos\xe9@example.test"[..]),
        None,
    ] {
        let env = case_env(&case("x", email, None), locale, dir, None);
        let mut reference = Command::new(GIT);
        reference.args(["config", "user.email"]);
        hermetic(&mut reference, locale, dir, None);
        configure_email(&mut reference, email);
        assert_eq!(
            through(&env, Some(&git), dir),
            read_user_email(&mut reference)
        );
    }
    // Programs that write what `shell_email` pins: newlines, a failing status, a NUL, stderr, stdin.
    let env: Vec<(OsString, OsString)> = vec![("PATH".into(), "/usr/bin:/bin".into())];
    for (index, body) in [
        "printf a@b.cc; exit 1",
        "printf 'a@b.cc\\n\\n\\n'",
        "printf 'a\\nb@c.dd\\n'",
        "printf '\\n\\n'",
        "exit 3",
        "printf 'jos\\351'",
        "printf 'ab\\000cd'",
        "if read x; then printf bad; fi",
        "echo err >&2; printf ok.ok",
    ]
    .iter()
    .enumerate()
    {
        let program = dir.join(format!("git-{index}"));
        install_executable(&program, &format!("#!/bin/sh\n{body}\n"))?;
        let mut reference = Command::new(&program);
        reference
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .current_dir(dir);
        assert_eq!(
            through(&env, Some(&program), dir),
            read_user_email(&mut reference),
            "program {index}"
        );
    }
    // A `git` that cannot be started, none resolved, or a directory that is gone: absent.
    let missing = Path::new("/nonexistent/navori-git");
    let mut reference = Command::new(missing);
    assert_eq!(
        through(&env, Some(missing), dir),
        read_user_email(&mut reference)
    );
    assert_eq!(through(&env, None, dir), EmailRead::Absent);
    assert_eq!(
        through(&env, Some(&git), &dir.join("gone")),
        EmailRead::Absent
    );

    // The bound is the deadline's remainder: a `git` that sleeps is cut off and denies.
    let sleeper = dir.join("git-sleep");
    install_executable(&sleeper, "#!/bin/sh\nexec sleep 30\n")?;
    let probe = HostProbe {
        env: &env,
        grep: None,
        git: Some(&sleeper),
        pwd: dir,
        ids: None,
        until: Some(Instant::now() + Duration::from_secs(1)),
    };
    let started = Instant::now();
    assert_eq!(probe.email(), EmailRead::Unreadable);
    assert!(started.elapsed() < Duration::from_secs(3), "unbounded");
    Ok(())
}

/// A needle that does not fit one argument (`MAX_ARG_STRLEN`, a Linux limit): the `%40` form of
/// 44,000 `@` is 132,000 bytes, so the launch fails and the matcher answers `Unverifiable`.
#[cfg(target_os = "linux")]
#[test]
fn a_needle_whose_encoded_form_exceeds_one_argument_is_unverifiable() -> TestResult {
    let scratch = Scratch::new("e2big-form")?;
    let locale = Locale::C;
    let env = host_env(locale, &scratch.0, None);
    let program = PathBuf::from("/usr/bin/grep");
    // Straight at the matcher, with the `%40` form: the 1024-character cap stops the verdict
    // first, so the argument limit is only reachable here.
    let encoded = "%40".repeat(44_000);
    let mut matcher = HostGrep::new(Some(&program), &scratch.0, &env);
    assert_eq!(matcher.has(encoded.as_bytes(), "x"), Err(Unverifiable));
    Ok(())
}

const IDS_SCRIPT: &str = r#"
set -euo pipefail
block() { exit 1; }
source "$1/inert-skeleton.sh"
payload=
source "$1/extract-cmd.sh"
source "$1/pii-egress.sh"
source "$1/pii-egress-bash.sh"
cmd=$2
export GIT_CONFIG_COUNT=0
set +e
( set -e; navori_inert_skeleton; navori_pii_bash_lane ) 2>&1
rc=$?
printf '\0%s' "$rc"
"#;

/// One invocation of the shell with `NAVORI_PERSONAL_IDS` set to raw `ids` (bytes, not a
/// `String`) and no git email.
fn shell_ids(
    cmd: &str,
    ids: &[u8],
    locale: Locale,
    dir: &Path,
) -> Result<(String, u8), Box<dyn Error>> {
    split_status(&ids_stdout(IDS_SCRIPT, cmd, ids, locale, dir)?)
}

/// The stdout of `script` (an `IDS_SCRIPT` variant) for raw `ids` and no git email.
fn ids_stdout(
    script: &str,
    cmd: &str,
    ids: &[u8],
    locale: Locale,
    dir: &Path,
) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut shell = Command::new("bash");
    shell
        .args(["-c", script, "pii"])
        .arg(partials())
        .arg(cmd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    hermetic(&mut shell, locale, dir, None);
    shell.env("NAVORI_PERSONAL_IDS", OsStr::from_bytes(ids));
    let output = shell.output()?;
    if !output.status.success() {
        return Err("the isolated shell failed".into());
    }
    Ok(output.stdout)
}

/// `IDS_SCRIPT`'s output split into the lane's text and its exit status.
fn split_status(stdout: &[u8]) -> Result<(String, u8), Box<dyn Error>> {
    let at = stdout.iter().rposition(|&b| b == 0).ok_or("no status")?;
    let status = String::from_utf8(stdout[at + 1..].to_vec())?.parse::<u8>()?;
    Ok((String::from_utf8(stdout[..at].to_vec())?, status))
}

/// The native verdict for raw `ids` and no git email.
fn native_ids(cmd: &str, ids: &[u8], locale: Locale, dir: &Path) -> Result<Code, Box<dyn Error>> {
    let rules = Rules::get(locale);
    let skeleton = inert::skeleton(cmd, rules)??;
    let program = PathBuf::from("/usr/bin/grep");
    let env = host_env(locale, dir, None);
    let mut matcher = HostGrep::new(Some(&program), dir, &env);
    let ids = Secret::new(ids);
    check(
        cmd,
        &skeleton,
        rules,
        locale,
        &mut matcher,
        || EmailRead::Absent,
        Some(&ids),
    )
    .ok_or_else(|| "the lane is not eligible for the locale".into())
}

/// `NAVORI_PERSONAL_IDS` as raw bytes, written down: `(ids, the command carries ID, in
/// C.UTF-8, in C)`. Independent of the Bash version and of the host's `tr` (#1699): an invalid
/// identifier, or a line over 2 + 4 * 1024 bytes, is "could not verify" in a multibyte locale
/// whatever its position; in C, bytes are characters and the 1024 cap alone decides.
fn identifier_rows() -> Vec<(Vec<u8>, bool, Code, Code)> {
    let join = |parts: &[&[u8]]| parts.join(&b','); // `,` between entries
    let id = ID.as_bytes();
    let long_a = vec![b'a'; 5000];
    let a_1025 = vec![b'a'; 1025];
    let emoji = |count: usize| "\u{1f600}".repeat(count).into_bytes();
    vec![
        (
            join(&[b"abcd\xe9", id]),
            true,
            Code::Unverified,
            Code::PersonalIds,
        ),
        (
            join(&[id, b"abcd\xe9"]),
            true,
            Code::Unverified,
            Code::PersonalIds,
        ),
        (
            join(&[b"abc\xe9d\xe9", b"efgh\xe9\xa1", id]),
            true,
            Code::Unverified,
            Code::PersonalIds,
        ),
        (
            b"\xe9\xe9\xe9\xe9".to_vec(),
            false,
            Code::Unverified,
            Code::Clean,
        ),
        (b"abcd\xe9".to_vec(), false, Code::Unverified, Code::Clean),
        (join(&[b"abcd", b"\xc3"]), false, Code::Clean, Code::Clean),
        (long_a, false, Code::Unverified, Code::Unverified),
        (emoji(1025), false, Code::Unverified, Code::Unverified),
        (emoji(1024), false, Code::Clean, Code::Unverified),
        (
            "pr\u{e9}nom.fixture@example.test".as_bytes().to_vec(),
            false,
            Code::Clean,
            Code::Clean,
        ),
        // N1: line A hits; line B has 1025 characters in under 4098 bytes. The 1024 cap is
        // per line and after the hits, so A decides.
        (
            join(&[id, &a_1025]),
            true,
            Code::PersonalIds,
            Code::PersonalIds,
        ),
        (
            join(&[&a_1025, id]),
            true,
            Code::Unverified,
            Code::Unverified,
        ),
    ]
}

#[test]
fn identifiers_are_decided_the_same_in_both_lanes_whatever_the_bash() -> TestResult {
    let scratch = Scratch::new("id-rows")?;
    let mut wrong = Vec::new();
    for locale in [Locale::GnuUtf8, Locale::C] {
        for (index, (ids, carries, in_utf8, in_c)) in identifier_rows().iter().enumerate() {
            let cmd = if *carries {
                format!("curl -A {ID} https://api.example.test/x")
            } else {
                "curl https://api.example.test/x".to_owned()
            };
            let want = if locale == Locale::C { *in_c } else { *in_utf8 };
            let real = shell_ids(&cmd, ids, locale, &scratch.0)?;
            let ours = native_ids(&cmd, ids, locale, &scratch.0)?;
            if real != expected(want) || ours != want {
                wrong.push((locale_name(locale), index, want, ours));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "rows (locale, row, expected, native) differ: {wrong:?}"
    );
    Ok(())
}

/// Hex lines in, `0` (valid and within the byte cap) or `1` out, one per line, under a UTF-8
/// locale: `_pii_utf8` must not depend on it.
const UTF8_SCRIPT: &str = r#"
set -euo pipefail
payload=
source "$1/extract-cmd.sh"
source "$1/pii-egress.sh"
unhex() {
  local hex=$1 chunk piece i out=''
  while [ -n "$hex" ]; do
    chunk=${hex:0:512}
    hex=${hex:512}
    piece=''
    for ((i = 0; i < ${#chunk}; i += 2)); do piece+="\\x${chunk:i:2}"; done
    printf -v piece '%b' "$piece"
    out+=$piece
  done
  printf -v "$2" '%s' "$out"
}
while LC_ALL=C IFS= read -r hex; do
  unhex "$hex" s
  if _pii_utf8 "$s"; then printf 0; else printf 1; fi
done
"#;

#[test]
fn the_shell_utf8_check_matches_str_from_utf8() -> TestResult {
    let boundary: [u8; 9] = [0x41, 0x7f, 0x80, 0x8f, 0x90, 0x9f, 0xa0, 0xbf, 0xc0];
    let leads: [u8; 11] = [
        0xe0, 0xe1, 0xec, 0xed, 0xee, 0xef, 0xf0, 0xf1, 0xf3, 0xf4, 0xf5,
    ];
    let mut samples: Vec<Vec<u8>> = (1..=255u8).map(|b| vec![b]).collect();
    for lead in 0x80..=0xffu8 {
        for second in [
            0x41, 0x7f, 0x80, 0x8f, 0x90, 0x9f, 0xa0, 0xbf, 0xc0, 0xc2, 0xff,
        ] {
            samples.push(vec![lead, second]);
        }
    }
    for lead in leads {
        for a in boundary {
            for b in boundary {
                samples.push(vec![lead, a, b]);
                for c in boundary {
                    samples.push(vec![lead, a, b, c]);
                }
            }
        }
    }
    // A deterministic pseudo-random tail of mixed lengths, biased to the interesting bytes.
    let mut state = 0x2545_f491_4f6c_dd1du64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    for _ in 0..2000 {
        let len = 1 + (next() % 12) as usize;
        samples.push(
            (0..len)
                .map(|_| match next() % 4 {
                    0 => 0x20 + (next() % 0x5f) as u8,
                    1 => 0x80 + (next() % 0x40) as u8,
                    2 => 0xc0 + (next() % 0x40) as u8,
                    _ => (1 + next() % 255) as u8,
                })
                .collect(),
        );
    }
    // The byte cap: 4098 is in, 4099 is out, valid or not.
    samples.push(vec![b'a'; 4098]);
    samples.push(vec![b'a'; 4099]);
    samples.push(["\u{1f600}".repeat(1024).as_bytes(), b"aa"].concat());
    samples.push(["\u{1f600}".repeat(1024).as_bytes(), b"aaa"].concat());
    let mut input = String::new();
    for sample in &samples {
        input.push_str(&hex(sample));
        input.push('\n');
    }
    let scratch = Scratch::new("utf8-check")?;
    let mut shell = Command::new("bash");
    shell
        .args(["-c", UTF8_SCRIPT, "utf8"])
        .arg(partials())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    hermetic(&mut shell, Locale::GnuUtf8, &scratch.0, None);
    let mut child = shell.spawn()?;
    let mut stdin = child.stdin.take().ok_or("stdin")?;
    let writer = thread::spawn(move || stdin.write_all(input.as_bytes()));
    let output = child.wait_with_output()?;
    writer.join().map_err(|_| "writer panicked")??;
    if !output.status.success() {
        return Err("the harness shell failed".into());
    }
    assert_eq!(output.stdout.len(), samples.len(), "one answer per sample");
    let diverging: Vec<usize> = samples
        .iter()
        .zip(&output.stdout)
        .enumerate()
        .filter(|(_, (sample, answer))| {
            let valid = sample.len() <= 4098 && std::str::from_utf8(sample).is_ok();
            (**answer == b'0') != valid
        })
        .map(|(index, _)| index)
        .collect();
    assert!(
        diverging.is_empty(),
        "samples {diverging:?} differ from `str::from_utf8`"
    );
    Ok(())
}

/// Extra personal ids after `ID` in the smaller list the growth test times; the larger list
/// doubles it to 20k, the most that fits under `ARG_STRLEN_MAX`.
const LINEAR_IDS: usize = 10_000;
/// Linux's `MAX_ARG_STRLEN`: the most bytes one environment string (`NAME=value` and its NUL)
/// may hold, or `exec` fails with `E2BIG`. macOS has no such per-string limit, so this test
/// holds itself to Linux's.
const ARG_STRLEN_MAX: usize = 128 * 1024;
/// Timed rounds per list; each size keeps its cheapest round.
const LINEAR_ROUNDS: usize = 3;
/// Doubling the list costs ~2x the work when the lane is linear and ~4x when it is quadratic, but
/// Bash 3.2 sits in between (see `twenty_thousand_personal_ids_never_grow_catastrophically`).
const LINEAR_MAX_RATIO: f64 = 3.0;
/// CPU ceiling on the larger list's cheapest round, for a lane that all but hangs: the ratio, not
/// this ceiling, is the growth check.
const LINEAR_HANG: Duration = Duration::from_secs(60);

/// `ID` followed by `extra` four-letter ids, the shape of a long `NAVORI_PERSONAL_IDS`.
fn personal_ids(extra: usize) -> String {
    let mut ids = ID.to_owned();
    for _ in 0..extra {
        ids.push_str(",abcd");
    }
    ids
}

/// The CPU time of one call of the lane over `ids`, after checking its verdict: the sum of the
/// shell's `times` (user and system, of the shell and of its children, the lane's subshell
/// included).
fn cpu_ids(
    cmd: &str,
    ids: &str,
    locale: Locale,
    dir: &Path,
    code: Code,
) -> Result<Duration, Box<dyn Error>> {
    let script = format!("{IDS_SCRIPT}printf '\\0'\ntimes\n");
    let stdout = ids_stdout(&script, cmd, ids.as_bytes(), locale, dir)?;
    let at = stdout.iter().rposition(|&b| b == 0).ok_or("no times")?;
    let real = split_status(&stdout[..at])?;
    assert_eq!(real, expected(code), "{}", locale_name(locale));
    let seconds = std::str::from_utf8(&stdout[at + 1..])?
        .split_whitespace()
        .map(|field| -> Result<f64, Box<dyn Error>> {
            let (minutes, seconds) = field
                .strip_suffix('s')
                .and_then(|field| field.split_once('m'))
                .ok_or("unexpected `times` output")?;
            Ok(minutes.parse::<f64>()? * 60.0 + seconds.parse::<f64>()?)
        })
        .sum::<Result<f64, _>>()?;
    Ok(Duration::from_secs_f64(seconds))
}

/// Doubling the personal ids does not blow up the lane's work. The work is the CPU time above a
/// one-id baseline (shell start-up and sourcing), and each size keeps its cheapest of
/// interleaved rounds. CPU time, not wall-clock time: under load the wall-clock ratio of the
/// lane rose to 4.6-4.8 (1-min load at 30-37), while its CPU ratio stayed under 3.
///
/// 10k against 20k, not more: 40k ids is ~200 KB in one environment string, over Linux's
/// `ARG_STRLEN_MAX`. Measured CPU ratios at 10k→20k: 2.3-2.5 under macOS `/bin/bash` 3.2, 2.0-2.3
/// under Linux Bash 5.2 (2.2-2.4 on bash 3.2 after #1906, the array appended by index). The 10k work is 0.2-1.1 s of CPU, so a 10 ms
/// accounting resolution moves the ratio by up to ~10% in the worst case, still far from 3.0.
///
/// This catches catastrophic growth; it does not prove linearity. Bash 3.2 sits between linear and
/// quadratic: its `read` loop over a here-string measured 2.4-2.9x per doubling and its array
/// `+=(…)` append 2.9-3.45x (replaced by an indexed append, #1906), while a string-append
/// regression (#1699) measured ~3.0x. No cap separates those reliably, so 3.0 only rejects growth
/// past the lane's own (#1903). The lists here are over the 256-identifier cap (#1873): the read
/// loop is what grows, and the verdict is Unverified.
#[test]
fn twenty_thousand_personal_ids_never_grow_catastrophically() -> TestResult {
    let scratch = Scratch::new("linear")?;
    let cmd = format!("curl -A {ID} https://api.example.test/x");
    let lists = [
        personal_ids(0),
        personal_ids(LINEAR_IDS),
        personal_ids(2 * LINEAR_IDS),
    ];
    let largest = "NAVORI_PERSONAL_IDS=".len() + lists[2].len() + 1;
    assert!(
        largest <= ARG_STRLEN_MAX,
        "the largest list is {largest} bytes of environment, over Linux's {ARG_STRLEN_MAX}"
    );
    for locale in [Locale::GnuUtf8, Locale::C] {
        let mut cheapest = [Duration::MAX; 3];
        for _ in 0..LINEAR_ROUNDS {
            for (index, (best, ids)) in cheapest.iter_mut().zip(&lists).enumerate() {
                // One id is looked for; the longer lists are over the cap (#1873), which is
                // judged after the whole list was read, so the read loop is what grows.
                let code = if index == 0 {
                    Code::PersonalIds
                } else {
                    Code::Unverified
                };
                *best = (*best).min(cpu_ids(&cmd, ids, locale, &scratch.0, code)?);
            }
        }
        let [base, single, double] = cheapest;
        assert!(
            double < LINEAR_HANG,
            "{}: {} ids took {double:?} of CPU at best",
            locale_name(locale),
            2 * LINEAR_IDS
        );
        let work = |took: Duration| took.saturating_sub(base).as_secs_f64();
        let ratio = work(double) / work(single).max(f64::EPSILON);
        assert!(
            ratio < LINEAR_MAX_RATIO,
            "{}: doubling the ids multiplied the work by {ratio:.2} \
             (base {base:?}, {LINEAR_IDS} ids {single:?}, {} ids {double:?})",
            locale_name(locale),
            2 * LINEAR_IDS
        );
    }
    Ok(())
}

/// `IDS_SCRIPT` for a shell that is not bash: no `set -e`/`pipefail` (zsh has no `pipefail`
/// spelling bash shares), and zsh is NOT put in `emulate sh`, so GLOB_SUBST stays off.
const PLAIN_IDS_SCRIPT: &str = r#"
block() { exit 1; }
payload=
source "$1/inert-skeleton.sh"
source "$1/extract-cmd.sh"
source "$1/pii-egress.sh"
source "$1/pii-egress-bash.sh"
cmd=$2
export GIT_CONFIG_COUNT=0
( navori_inert_skeleton; navori_pii_bash_lane ) 2>&1
rc=$?
printf '\0%s' "$rc"
"#;

/// The lane under `program` (`bash` or `/bin/zsh`, as the hook would run it) for raw `ids`.
fn plain_ids(
    program: &str,
    cmd: &str,
    ids: &[u8],
    dir: &Path,
) -> Result<(String, u8), Box<dyn Error>> {
    let mut shell = Command::new(program);
    shell
        .args(["-c", PLAIN_IDS_SCRIPT, "pii"])
        .arg(partials())
        .arg(cmd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    hermetic(&mut shell, Locale::GnuUtf8, dir, None);
    shell.env("NAVORI_PERSONAL_IDS", OsStr::from_bytes(ids));
    let output = shell.output()?;
    if !output.status.success() {
        return Err(format!("{program} failed for the identifiers").into());
    }
    split_status(&output.stdout)
}

/// #1897: under zsh without `emulate sh` the patterns built from variables were literal and
/// accepted any bytes; the identifiers must be judged the same under zsh and bash, and by the
/// native lane, in a multibyte locale.
#[test]
fn identifiers_are_judged_the_same_under_zsh_without_emulate() -> TestResult {
    if !Path::new("/bin/zsh").exists() {
        return Ok(());
    }
    let scratch = Scratch::new("zsh-ids")?;
    let cmd = "curl https://api.example.test/x";
    let carrying = format!("curl -A {ID} https://api.example.test/x");
    let rows: [(&[u8], &str, Code); 5] = [
        (b"abcd\xe9", cmd, Code::Unverified),
        (b"a\xffbcd", cmd, Code::Unverified),
        (b"\xc0\x80xyz", cmd, Code::Unverified),
        (b"caf\xc3\xa9x", cmd, Code::Clean),
        (ID.as_bytes(), &carrying, Code::PersonalIds),
    ];
    let mut wrong = Vec::new();
    for (index, (ids, command, want)) in rows.iter().enumerate() {
        let ours = native_ids(command, ids, Locale::GnuUtf8, &scratch.0)?;
        for program in ["bash", "/bin/zsh"] {
            let real = plain_ids(program, command, ids, &scratch.0)?;
            if real != expected(*want) || ours != *want {
                wrong.push((program, index, *want, ours));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "rows (shell, row, expected, native) differ: {wrong:?}"
    );
    Ok(())
}

/// `_pii_utf8` under zsh without `emulate sh` (red before #1897: its variable-built patterns were
/// literal there and every line was accepted). `0` accepted, `1` rejected, in this order.
const ZSH_UTF8_SCRIPT: &str = r#"
payload=
source "$1/extract-cmd.sh"
source "$1/pii-egress.sh"
for s in $'a\xffb' $'\xc0\x80' $'ab\xe9' $'\xed\xa0\x80' $'\xf4\x90\x80\x80' $'caf\xc3\xa9' $'\xf0\x9f\x98\x80' plain; do
  if _pii_utf8 "$s"; then printf 0; else printf 1; fi
done
"#;

#[test]
fn the_utf8_check_rejects_invalid_bytes_under_zsh_without_emulate() -> TestResult {
    if !Path::new("/bin/zsh").exists() {
        return Ok(());
    }
    let scratch = Scratch::new("zsh-utf8")?;
    let mut shell = Command::new("/bin/zsh");
    shell
        .args(["-c", ZSH_UTF8_SCRIPT, "utf8"])
        .arg(partials())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    hermetic(&mut shell, Locale::GnuUtf8, &scratch.0, None);
    let output = shell.output()?;
    assert_eq!(String::from_utf8(output.stdout)?, "11111000");
    Ok(())
}

const PROBES_SCRIPT: &str = r#"
set -euo pipefail
block() { exit 1; }
source "$1/inert-skeleton.sh"
for _ in $(seq "$2"); do
  for cmd in 'echo $(date)' 'git commit -m "it'"'"'s fine $(rm -rf / ) it'"'"'s"' 'bash -c "echo hi"'; do
    navori_inert_skeleton
    navori_inert_live
    printf '%s%s ' "$_hd_whole" "$_hd_tell"
  done
done
"#;

/// #2121: the substitution probes and the tell must not read a match as no-match when the CPU is
/// loaded (a `| grep -q` pipeline under `pipefail` fails with SIGPIPE once `grep` quits early).
#[test]
fn the_inert_probes_keep_their_verdict_with_the_cpu_loaded() -> TestResult {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    const ITERATIONS: usize = 150;
    let stop = Arc::new(AtomicBool::new(false));
    let load: Vec<_> = (0..thread::available_parallelism().map_or(4, usize::from) * 2)
        .map(|_| {
            let stop = Arc::clone(&stop);
            thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    std::hint::spin_loop();
                }
            })
        })
        .collect();
    let output = Command::new("bash")
        .args(["-c", PROBES_SCRIPT, "probes"])
        .arg(partials())
        .arg(ITERATIONS.to_string())
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    stop.store(true, Ordering::Relaxed);
    for handle in load {
        handle.join().map_err(|_| "load thread panicked")?;
    }
    let output = output?;
    assert!(output.status.success(), "the probe shell failed");
    // Per iteration: whole+tell for the `$(` outside quotes, the one inside double quotes, the tell.
    let expected = "10 10 01 ".repeat(ITERATIONS);
    assert_eq!(String::from_utf8(output.stdout)?, expected);
    Ok(())
}
