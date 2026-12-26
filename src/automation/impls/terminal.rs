//! Stateful shell protocol shared by batch calls and long-lived MCP terminals.
use super::super::shell::shell_quote;
use super::*;
use crate::ssh::pool::{self, Lease};
use base64::{engine::general_purpose::STANDARD, Engine};
use russh::{client::Msg, Channel, ChannelMsg};
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex},
};
use tokio::{
    sync::{mpsc, oneshot},
    time::{timeout, timeout_at, Instant},
};
use uuid::Uuid;

const DISCONNECTED: &str = "TERMINAL_DISCONNECTED: shell unavailable or state lost";
const CAP: usize = 4 * 1024 * 1024;
// Use the shell's stdin command reader. A Console.ReadLine loop inside
// -EncodedCommand can stall after its first record on Windows OpenSSH.
fn powershell_record(cmd: &str, key: &str) -> String {
    let body = STANDARD.encode(cmd.as_bytes());
    format!("$global:LASTEXITCODE=0; $_msCode=0; try {{ . ([ScriptBlock]::Create([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{body}')))) | Out-Default; $_msCode=$LASTEXITCODE }} catch {{ [Console]::Error.WriteLine($_.ToString()); $_msCode=1 }}; [Console]::Error.Write('{key}#'); [Console]::Out.Write('{key}:'+$_msCode+':'+$pwd.Path+'{key}#')\r\n")
}

fn setup(shell: &str, cwd: Option<&str>, env: &[(String, String)]) -> Result<String> {
    let mut lines = vec![];
    let cmd = shell == "cmd";
    let ps = matches!(shell, "powershell" | "pwsh");
    let safe_cmd = |v: &str| -> Result<()> {
        ensure!(
            !v.contains(['\r', '\n', '"', '%', '!']),
            "unsupported CMD cwd/env characters, use PowerShell"
        );
        Ok(())
    };
    if let Some(dir) = cwd {
        ensure!(!dir.contains('\0'), "invalid cwd");
        lines.push(if ps {
            format!("Set-Location -LiteralPath {}", platform::ps_quote(dir))
        } else if cmd {
            safe_cmd(dir)?;
            format!("cd /d \"{dir}\"")
        } else {
            format!("cd -- {}", shell_quote(dir))
        });
    }
    for (k, v) in env {
        lines.push(if ps {
            format!("$env:{k}={}", platform::ps_quote(v))
        } else if cmd {
            safe_cmd(v)?;
            format!("set \"{k}={v}\"")
        } else {
            format!("export {k}={}", shell_quote(v))
        });
    }
    if lines.is_empty() {
        return Ok(if ps {
            "$null"
        } else if cmd {
            "ver >nul"
        } else {
            ":"
        }
        .into());
    }
    Ok(lines.join(if ps { "\n" } else { " && " }))
}

// Only the transport loop emits frame delimiters. Never infer readiness from
// prompts or line endings. A separate trailer drains delayed stderr packets.
fn frame(shell: &str, cmd: &str, key: &str, pty: bool) -> Result<String> {
    ensure!(!cmd.contains('\0'), "command contains NUL");
    let line = match shell {
        "powershell" | "pwsh" => powershell_record(cmd, key),
        "cmd" => {
            ensure!(
                !cmd.contains(['\r', '\n']) && cmd.len() < 7600,
                "CMD requires a single line under 7600 bytes"
            );
            format!("(call )&{cmd}& set \"_msExit=!errorlevel!\" & <nul set /p \"={key}#\" 1>&2 & <nul set /p \"={key}:!_msExit!:!cd!{key}#\"\r\n")
        }
        _ => {
            let err = if pty {
                String::new()
            } else {
                format!("command printf '%s' '{key}#' >&2; ")
            };
            // Feed one complete record so commands reading stdin cannot eat a
            // subsequent marker or command. printf expands only our escapes.
            let escaped = cmd
                .replace('\\', "\\\\")
                .replace('\n', "\\n")
                .replace('\r', "\\r");
            format!("eval \"$(command printf '%b' {})\"; _ms_ec=$?; {err}command printf '{key}:%s:%s{key}#' \"$_ms_ec\" \"$PWD\"\n",shell_quote(&escaped))
        }
    };
    ensure!(
        !pty || line.len() < 4096,
        "PTY input line too long, open with pty=false"
    );
    Ok(line)
}

#[derive(Default)]
struct Output {
    data: Vec<u8>,
    pending: Vec<u8>,
    decoder: Option<crate::terminal::TerminalEncoding>,
    cmd_prefix: bool,
    done: bool,
    truncated: bool,
}
impl Output {
    fn append(&mut self, bytes: &[u8], limit: usize) {
        let n = limit.saturating_sub(self.data.len()).min(bytes.len());
        self.data.extend_from_slice(&bytes[..n]);
        self.truncated |= n < bytes.len();
    }
    fn feed(
        &mut self,
        bytes: &[u8],
        key: &str,
        limit: usize,
        stdout: bool,
        encoding: &str,
    ) -> Result<Option<(i32, String)>> {
        if key.is_empty() || self.done {
            self.append(bytes, limit);
            return Ok(None);
        }
        let mut buf = std::mem::take(&mut self.pending);
        buf.extend_from_slice(bytes);
        let marker = key.as_bytes();
        let Some(start) = buf.windows(marker.len()).position(|w| w == marker) else {
            let keep = (1..marker.len().min(buf.len() + 1))
                .rev()
                .find(|&n| buf.ends_with(&marker[..n]))
                .unwrap_or(0);
            self.append(&buf[..buf.len() - keep], limit);
            self.pending.extend_from_slice(&buf[buf.len() - keep..]);
            return Ok(None);
        };
        self.append(&buf[..start], limit);
        let tail = &buf[start + marker.len()..];
        let end = if stdout {
            tail.windows(marker.len() + 1)
                .position(|w| w.starts_with(marker) && w.last() == Some(&b'#'))
                .map(|n| n + marker.len() + 1)
        } else {
            tail.starts_with(b"#").then_some(1)
        };
        let Some(end) = end else {
            ensure!(tail.len() < 65536, "invalid shell trailer");
            self.pending.extend_from_slice(&buf[start..]);
            return Ok(None);
        };
        self.done = true;
        self.append(&tail[end..], limit);
        if !stdout {
            return Ok(None);
        }
        let raw =
            crate::ssh::decode_command_output(&tail[..end - marker.len() - 1], encoding, false);
        let (code, cwd) = raw
            .strip_prefix(':')
            .and_then(|x| x.split_once(':'))
            .context("invalid shell status")?;
        Ok(Some((code.parse()?, cwd.into())))
    }
    fn read_chunk(&mut self, label: &str, finished: bool) -> String {
        // Only the first CRLF belongs to the redirected CMD prompt.
        if self.cmd_prefix {
            if !finished && (self.data.is_empty() || self.data == b"\r") {
                return String::new();
            }
            self.cmd_prefix = false;
            if self.data.starts_with(b"\r\n") {
                self.data.drain(..2);
            }
        }
        // Retain the existing charset fallback for a single complete read.
        if finished && self.decoder.is_none() {
            return self.take(label);
        }
        if !finished && self.data.is_empty() && !self.truncated {
            return String::new();
        }
        let mut decoder = self
            .decoder
            .take()
            .unwrap_or_else(|| crate::terminal::TerminalEncoding::new(label));
        let text = decoder.decode_chunk(&self.data, finished && !self.truncated);
        self.data.clear();
        // Never combine bytes from opposite sides of an output limit.
        if !finished && !self.truncated {
            self.decoder = Some(decoder);
        }
        text
    }
    fn take(&mut self, label: &str) -> String {
        let data = std::mem::take(&mut self.data);
        crate::ssh::decode_command_output(&data, label, self.truncated)
    }
}

struct Shell {
    _lease: Lease,
    ch: Channel<Msg>,
    kind: String,
    encoding: String,
    pty: bool,
    key: String,
    out: Output,
    err: Output,
    exit: Option<i32>,
    cwd: String,
    started: Instant,
    limit: usize,
    closed: bool,
}
impl Shell {
    async fn open(s: &Session, j: &[Session], kind: &str, pty: bool, init: &str) -> Result<Self> {
        ensure!(
            !pty || matches!(kind, "sh" | "bash"),
            "PTY requires sh or bash"
        );
        let lease = Lease::acquire(s, j).await?;
        let ch = lease.handle.channel_open_session().await?;
        if pty {
            ch.request_pty(
                true,
                "xterm",
                120,
                40,
                0,
                0,
                &[(russh::Pty::ECHO, 0), (russh::Pty::ONLCR, 0)],
            )
            .await?;
        }
        let cmd = match kind {
            "sh" | "bash" => {
                format!("exec {kind} -c 'while IFS= read -r _ms_line; do eval \"$_ms_line\"; done'")
            }
            "cmd" => "cmd.exe /d /q /v:on".into(),
            "powershell" | "pwsh" => format!("{kind} -NoProfile -NonInteractive -Command -"),
            _ => anyhow::bail!("unsupported shell"),
        };
        ch.exec(true, cmd.as_bytes()).await?;
        let mut shell = Self {
            _lease: lease,
            ch,
            kind: kind.into(),
            encoding: s.encoding.clone(),
            pty,
            key: String::new(),
            out: Output::default(),
            err: Output::default(),
            exit: None,
            cwd: String::new(),
            started: Instant::now(),
            limit: CAP,
            closed: false,
        };
        if matches!(kind, "powershell" | "pwsh") {
            shell.ch.data(&b"$ProgressPreference='SilentlyContinue';$ErrorActionPreference='Stop';[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)\r\n"[..]).await?;
        }
        if kind == "cmd" {
            shell.ch.data(&b"prompt $+\r\n"[..]).await?;
            shell.send("chcp", 65536).await?;
            shell.finish().await?;
            let probe = shell.out.take("UTF-8");
            if probe.lines().any(|l| l.trim_end().ends_with("936")) {
                shell.encoding = "GBK".into();
            }
            shell.err = Output::default();
        }
        shell.send(init, 65536).await?;
        shell.finish().await?;
        ensure!(
            !shell.closed && shell.exit == Some(0),
            "shell initialization failed: {}",
            shell.err.take(&shell.encoding)
        );
        shell.out = Output::default();
        shell.err = Output::default();
        Ok(shell)
    }
    async fn send(&mut self, cmd: &str, limit: usize) -> Result<()> {
        ensure!(!self.closed, "{DISCONNECTED}");
        ensure!(self.key.is_empty(), "terminal busy");
        let key = Uuid::new_v4().simple().to_string();
        let line = frame(&self.kind, cmd, &key, self.pty)?;
        self.started = Instant::now();
        self.out.done = false;
        self.out.cmd_prefix = self.kind == "cmd";
        self.err.done = self.pty;
        self.limit = limit;
        self.key = key;
        self.exit = None;
        let encoded =
            crate::terminal::TerminalEncoding::new(&self.encoding).encode(line.as_bytes());
        self.ch
            .data(encoded.as_slice())
            .await
            .context(DISCONNECTED)?;
        Ok(())
    }
    fn packet(&mut self, msg: Option<ChannelMsg>) -> Result<()> {
        match msg {
            Some(ChannelMsg::Data { data }) => {
                if let Some((code, cwd)) =
                    self.out
                        .feed(&data, &self.key, self.limit, true, &self.encoding)?
                {
                    self.exit = Some(code);
                    self.cwd = cwd;
                }
            }
            Some(ChannelMsg::ExtendedData { data, .. }) => {
                self.err
                    .feed(&data, &self.key, self.limit, false, &self.encoding)?;
            }
            Some(ChannelMsg::ExitStatus { exit_status }) => self.exit = Some(exit_status as i32),
            Some(ChannelMsg::Close) | None => {
                self.closed = true;
                self.key.clear();
                for stream in [&mut self.out, &mut self.err] {
                    let rest = std::mem::take(&mut stream.pending);
                    stream.append(&rest, self.limit);
                }
            }
            _ => {}
        }
        if self.out.done && self.err.done {
            self.key.clear();
        }
        Ok(())
    }
    async fn finish(&mut self) -> Result<()> {
        while !self.key.is_empty() {
            let msg = self.ch.wait().await;
            self.packet(msg)?;
        }
        Ok(())
    }
    fn result(&mut self) -> Value {
        let truncated = self.out.truncated || self.err.truncated;
        let finished = self.key.is_empty();
        let stdout = self.out.read_chunk(&self.encoding, finished);
        let stderr = self.err.read_chunk(&self.encoding, finished);
        self.out.truncated = false;
        self.err.truncated = false;
        json!({"state":if self.closed{"disconnected"}else if self.key.is_empty(){"ready"}else{"running"},
            "stdout":stdout,"stderr":stderr,"exit_code":self.exit,"cwd":self.cwd,
            "elapsed_ms":self.started.elapsed().as_millis(),"timed_out":false,"truncated":truncated})
    }
}

pub(super) fn mode(a: &Value) -> Result<&str> {
    let mode = optional_string(a, "execution_mode")?.unwrap_or("isolated");
    ensure!(
        matches!(mode, "isolated" | "shared"),
        "invalid execution_mode argument"
    );
    for k in ["total_timeout_seconds", "max_total_output_bytes"] {
        optional_u64(a, k)?;
    }
    optional_bool(a, "return_cwd")?;
    Ok(mode)
}

pub(super) async fn batch(a: &Value, frontend: Frontend) -> Result<Value> {
    let args = run_commands_args(a)?;
    let mode = mode(a)?;
    let shared = mode == "shared";
    let cwd = optional_bool(a, "return_cwd")?.unwrap_or(false);
    let mut remaining = optional_u64(a, "max_total_output_bytes")?
        .unwrap_or(CAP as u64)
        .clamp(1024, 16 * 1024 * 1024) as usize;
    let begin = Instant::now();
    let deadline = begin
        + Duration::from_secs(
            optional_u64(a, "total_timeout_seconds")?
                .unwrap_or(300)
                .clamp(1, 300),
        );
    let (mut s, j) = command_context(args.session_id, frontend)?;
    let kind = timeout_at(
        deadline,
        platform::shell(
            a,
            &mut s,
            &j,
            shared || cwd || args.cwd.is_some() || !args.env.is_empty(),
            args.timeout,
        ),
    )
    .await
    .context("batch setup timed out")??;
    let init = setup(&kind, args.cwd, &args.env)?;
    let mut shell = None;
    let mut lease = None;
    let mut results = Vec::new();
    let mut failed = 0;
    let mut timed_out = false;
    for (index, cmd) in args.commands.iter().enumerate() {
        let start = Instant::now();
        if start >= deadline {
            timed_out = true;
            break;
        }
        let limit = args.max_output_bytes.min(remaining);
        let run = async {
            if shared || cwd {
                if shell.is_none() {
                    shell = Some(Shell::open(&s, &j, &kind, false, &init).await?);
                }
                let sh = shell.as_mut().unwrap();
                sh.send(cmd, limit).await?;
                sh.finish().await?;
                let value = sh.result();
                if !shared {
                    let prev = shell.take().unwrap();
                    if !prev.closed {
                        prev.ch.close().await?;
                    }
                    prev._lease.recycle();
                }
                Ok::<Value, anyhow::Error>(value)
            } else {
                if lease.is_none() {
                    lease = Some(Lease::acquire(&s, &j).await?);
                }
                let line = platform::build(&kind, cmd, args.cwd, &args.env)?;
                let r = crate::ssh::isolated_exec(
                    lease.as_ref().unwrap(),
                    &line,
                    args.timeout,
                    limit,
                    &s.encoding,
                )
                .await?;
                Ok(serde_json::to_value(r)?)
            }
        };
        let mut value = match timeout_at(deadline.min(start + args.timeout), run).await {
            Ok(v) => v?,
            Err(_) => {
                json!({"stdout":"","stderr":"","exit_code":null,"timed_out":true,"truncated":false})
            }
        };
        let expired = value["timed_out"] == true;
        if expired {
            timed_out = true;
            lease = None;
        }
        if !cwd {
            value.as_object_mut().unwrap().remove("cwd");
        }
        for k in ["stdout", "stderr"] {
            let text = value[k].as_str().unwrap_or("");
            if text.len() > remaining {
                let mut end = remaining;
                while !text.is_char_boundary(end) {
                    end -= 1;
                }
                value[k] = json!(&text[..end]);
                value["truncated"] = json!(true);
            }
            remaining -= value[k].as_str().unwrap_or("").len();
        }
        value["command"] = json!(cmd);
        value["index"] = json!(index);
        value["elapsed_ms"] = json!(start.elapsed().as_millis());
        let failure = expired || value["exit_code"] != 0;
        if failure {
            failed += 1;
        }
        let lost = shared && (expired || value["state"] == "disconnected");
        results.push(value);
        if lost || (failure && args.stop_on_error) {
            break;
        }
    }
    if let Some(l) = lease {
        l.recycle();
    }
    let truncated = results.iter().any(|r| r["truncated"] == true);
    Ok(
        json!({"execution_mode":mode,"shell":if kind.is_empty(){"default"}else{&kind},"results":results,
        "completed":results.len(),"failed":failed,"timed_out":timed_out,"truncated":truncated,
        "elapsed_ms":begin.elapsed().as_millis(),"stop_on_error":args.stop_on_error,"stopped_early":results.len()<args.commands.len()}),
    )
}

type Reply = oneshot::Sender<Result<Value>>;
enum Action {
    Exec(String, bool, Duration, usize),
    Input(String),
    Read,
}
struct Entry {
    owner: String,
    target: String,
    route: [u8; 32],
    tx: mpsc::Sender<(Action, Reply)>,
    serial: tokio::sync::Mutex<()>,
    abort: tokio::task::AbortHandle,
}
impl Drop for Entry {
    fn drop(&mut self) {
        self.abort.abort();
    }
}
static TERMS: LazyLock<Mutex<HashMap<String, Arc<Entry>>>> = LazyLock::new(Default::default);

async fn serve(mut sh: Shell, mut rx: mpsc::Receiver<(Action, Reply)>, idle: Duration) {
    let mut pending: Option<Reply> = None;
    // A wait=false command owns its output until the client reads its final state.
    let mut unread = false;
    let mut deadline = Instant::now() + idle;
    loop {
        tokio::select! {
            _=tokio::time::sleep_until(deadline)=>{
                if let Some(tx)=pending.take(){
                    let mut v=sh.result();
                    v["state"]=json!("disconnected");v["timed_out"]=json!(true);v["exit_code"]=Value::Null;
                    let _=tx.send(Ok(v));
                }
                break
            }
            _=async {
                match pending.as_mut() {
                    Some(tx)=>tx.closed().await,
                    None=>std::future::pending::<()>().await,
                }
            }=>break,
            msg=sh.ch.wait()=>{
                let running=!sh.key.is_empty(); if sh.packet(msg).is_err(){break;}
                if sh.key.is_empty() && (running||sh.closed) {
                    if let Some(tx)=pending.take(){let _=tx.send(Ok(sh.result()));}
                    deadline=Instant::now()+idle;
                }
                if sh.closed{break;}
            }
            req=rx.recv()=>{
                let Some((action,tx))=req else{break};
                if tx.is_closed(){continue;}
                if sh.key.is_empty(){deadline=Instant::now()+idle;}
                match action{
                    Action::Exec(cmd,wait,duration,limit)=>{
                        if !sh.key.is_empty(){let _=tx.send(Err(anyhow!("terminal busy")));continue;}
                        if unread {
                            let _=tx.send(Err(anyhow!("terminal busy: call terminal_read until ready before terminal_exec")));
                            continue;
                        }
                        deadline=Instant::now()+duration;
                        match timeout_at(deadline,sh.send(&cmd,limit)).await {
                            Ok(Ok(())) if wait=>pending=Some(tx),
                            Ok(Ok(()))=>{unread=true;let _=tx.send(Ok(json!({"state":"running"})));}
                            Ok(Err(e))=>{let _=tx.send(Err(e));if !sh.key.is_empty(){break;}}
                            Err(_)=>break,
                        }
                    }
                    Action::Read=>{
                        if sh.key.is_empty(){unread=false;}
                        let _=tx.send(Ok(sh.result()));
                    }
                    Action::Input(data)=>{
                        if sh.key.is_empty(){
                            let _=tx.send(Err(anyhow!("terminal is ready; use terminal_exec to start a command")));
                            continue;
                        }
                        let encoded=crate::terminal::TerminalEncoding::new(&sh.encoding).encode(data.as_bytes());
                        if !matches!(timeout_at(deadline,sh.ch.data(encoded.as_slice())).await,Ok(Ok(()))){break;}
                        let _=tx.send(Ok(json!({"state":"running","bytes":data.len()})));
                    }
                }
            }
        }
    }
}

pub(super) fn validate(name: &str, a: &Value) -> Result<()> {
    if name == "open_terminal" {
        session_id_arg(a)?;
        env_arg(a)?;
        optional_string(a, "cwd")?;
        optional_bool(a, "pty")?;
        optional_u64(a, "idle_timeout_seconds")?;
    } else {
        required_nonempty_string(a, "terminal_id")?;
    }
    match name {
        "terminal_exec" => {
            required_nonempty_string(a, "command")?;
            optional_bool(a, "wait")?;
            output_bytes_arg(a)?;
        }
        "terminal_write" => {
            required_string(a, "data")?;
        }
        "terminal_read" => {
            optional_u64(a, "wait_ms")?;
        }
        _ => {}
    }
    timeout_arg(a, 30)?;
    Ok(())
}
fn prune(terms: &mut HashMap<String, Arc<Entry>>) {
    terms.retain(|_, e| !e.tx.is_closed());
}
pub(super) async fn call(name: &str, a: &Value, frontend: Frontend) -> Result<Value> {
    ensure!(frontend.is_mcp(), "terminals require MCP");
    validate(name, a)?;
    let owner = pool::caller();
    let duration = timeout_arg(a, 30)?;
    if name == "open_terminal" {
        let (mut s, j) = command_context(session_id_arg(a)?, frontend)?;
        let route = pool::route_key(&s, &j)?;
        let idle = Duration::from_secs(
            optional_u64(a, "idle_timeout_seconds")?
                .unwrap_or(600)
                .clamp(1, 3600),
        );
        let pty = optional_bool(a, "pty")?.unwrap_or(false);
        let sh = timeout(duration, async {
            let kind = platform::shell(a, &mut s, &j, true, duration).await?;
            let init = setup(&kind, optional_string(a, "cwd")?, &env_arg(a)?)?;
            Shell::open(&s, &j, &kind, pty, &init).await
        })
        .await
        .context("open terminal timed out")??;
        let id = Uuid::new_v4().to_string();
        let result = json!({"terminal_id":id,"cwd":sh.cwd,"shell":sh.kind,"pty":pty,"state":"ready","idle_timeout_seconds":idle.as_secs()});
        let mut terms = TERMS.lock().unwrap();
        prune(&mut terms);
        ensure!(
            terms.len() < 32 && terms.values().filter(|e| e.owner == owner).count() < 5,
            "terminal limit reached"
        );
        let (tx, rx) = mpsc::channel(16);
        let abort = tokio::spawn(serve(sh, rx, idle)).abort_handle();
        terms.insert(
            id,
            Arc::new(Entry {
                owner,
                target: s.id,
                route,
                tx,
                serial: Default::default(),
                abort,
            }),
        );
        return Ok(result);
    }
    let id = required_nonempty_string(a, "terminal_id")?;
    let entry = {
        let mut terms = TERMS.lock().unwrap();
        prune(&mut terms);
        let e = terms
            .get(id)
            .filter(|e| e.owner == owner)
            .context(DISCONNECTED)?
            .clone();
        if name == "close_terminal" {
            terms.remove(id);
            e.abort.abort();
            return Ok(json!({"terminal_id":id,"state":"closed"}));
        }
        e
    };
    let _serial = if name == "terminal_exec" {
        Some(entry.serial.lock().await)
    } else {
        None
    };
    let allowed =
        command_context(&entry.target, frontend).and_then(|(s, j)| pool::route_key(&s, &j));
    if allowed.as_ref().ok() != Some(&entry.route) {
        entry.abort.abort();
        TERMS.lock().unwrap().remove(id);
        allowed?;
        anyhow::bail!("{DISCONNECTED}");
    }
    let until =
        Instant::now() + Duration::from_millis(optional_u64(a, "wait_ms")?.unwrap_or(0).min(10000));
    loop {
        let action = match name {
            "terminal_exec" => Action::Exec(
                required_nonempty_string(a, "command")?.into(),
                optional_bool(a, "wait")?.unwrap_or(true),
                duration,
                output_bytes_arg(a)?.min(CAP / 2),
            ),
            "terminal_write" => Action::Input(required_string(a, "data")?.into()),
            _ => Action::Read,
        };
        let (reply, rx) = oneshot::channel();
        entry
            .tx
            .send((action, reply))
            .await
            .map_err(|_| anyhow!(DISCONNECTED))?;
        let mut value = rx.await.context(DISCONNECTED)??;
        if name != "terminal_read"
            || Instant::now() >= until
            || value["state"] != "running"
            || value["stdout"] != ""
            || value["stderr"] != ""
        {
            value["terminal_id"] = json!(id);
            return Ok(value);
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn incremental_reads_keep_each_stream_and_character_intact() {
        for label in ["UTF-8", "GBK"] {
            let bytes = crate::terminal::TerminalEncoding::new(label).encode("中文".as_bytes());
            for split in 1..bytes.len() {
                let mut out = Output::default();
                let mut err = Output::default();
                out.append(&bytes[..split], 64);
                err.append(&bytes[..1], 64);
                let first = out.read_chunk(label, false);
                assert_eq!(err.read_chunk(label, false), "");
                assert_eq!(out.read_chunk(label, false), "");
                out.append(&bytes[split..], 64);
                err.append(&bytes[1..], 64);
                assert_eq!(first + &out.read_chunk(label, true), "中文");
                assert_eq!(err.read_chunk(label, true), "中文");
            }
        }
    }

    #[test]
    fn truncated_or_finished_streams_do_not_leak_partial_characters() {
        let mut out = Output::default();
        out.append(&[0xe4], 8);
        assert_eq!(out.read_chunk("UTF-8", false), "");
        assert_eq!(out.read_chunk("UTF-8", true), "�");
        out.append("中".as_bytes(), 2);
        assert_eq!(out.read_chunk("UTF-8", false), "");
        assert!(out.truncated);
        out.truncated = false;
        out.append(b"next", 8);
        assert_eq!(out.read_chunk("UTF-8", true), "next");
    }

    #[test]
    fn cmd_removes_one_prompt_even_across_reads() {
        let mut out = Output {
            cmd_prefix: true,
            ..Output::default()
        };
        out.append(b"\r", 64);
        assert_eq!(out.read_chunk("GBK", false), "");
        out.append(b"\nfirst", 64);
        assert_eq!(out.read_chunk("GBK", false), "first");
        out.append(b"\r\nsecond", 64);
        assert_eq!(out.read_chunk("GBK", true), "\r\nsecond");
    }

    #[test]
    fn split_trailers_and_limits() {
        let key = "01abcd02";
        let wire = format!("中文{key}:17:/a:b{key}#");
        for split in 0..=wire.len() {
            let mut out = Output::default();
            let bytes = wire.as_bytes();
            let one = out.feed(&bytes[..split], key, 3, true, "UTF-8").unwrap();
            let two = out.feed(&bytes[split..], key, 3, true, "UTF-8").unwrap();
            assert_eq!(one.or(two), Some((17, "/a:b".into())));
            assert_eq!(out.take("UTF-8"), "中");
            assert!(out.done && out.truncated);
        }
    }
    #[tokio::test]
    async fn terminal_and_pool_keys_are_bound_to_the_authenticated_subject() {
        let s = Session::new_empty();
        let key = |owner: &str| {
            pool::CALLER.scope(owner.to_owned(), async {
                pool::route_key(&s, &[]).unwrap()
            })
        };
        assert_ne!(key("oauth:a").await, key("oauth:b").await);
        assert_eq!(key("oauth:a").await, key("oauth:a").await);
    }
}
