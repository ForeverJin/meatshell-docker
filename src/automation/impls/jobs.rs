//! Per-profile job metadata. Never persist command text, environment or credentials.
use super::shell::shell_quote;
use super::tools::platform::ps;
use crate::config::Session;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

#[derive(Serialize, Deserialize, Clone)]
struct Job {
    id: String,
    session_id: String,
    host: String,
    port: u16,
    user: String,
    pid: u32,
    windows: bool,
    name: String,
    started_at: u64,
    state: String,
}
impl Job {
    fn matches(&self, s: &Session) -> bool {
        self.session_id == s.id && self.host == s.host && self.port == s.port && self.user == s.user
    }
    fn log(&self) -> String {
        if self.windows {
            format!("%TEMP%\\meatshell-job-{}.log", self.id)
        } else {
            format!("/tmp/meatshell-job-{}.log", self.id)
        }
    }
    fn summary(&self) -> Value {
        json!({"job_id":self.id,"name":self.name,"pid":self.pid,"started_at":self.started_at,"state":self.state,"log_path":self.log()})
    }
}
fn path() -> std::path::PathBuf {
    crate::config::data_dir().join("jobs.json")
}
fn load() -> Result<Vec<Job>> {
    match std::fs::read(path()) {
        Ok(bytes) => {
            let jobs: Vec<Job> = serde_json::from_slice(&bytes)?;
            for job in &jobs {
                ensure!(
                    job.id.len() == 32
                        && job.id.bytes().all(|b| b.is_ascii_hexdigit())
                        && job.pid > 1,
                    "invalid job metadata"
                );
            }
            Ok(jobs)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(e.into()),
    }
}

fn store(job: &Job) -> Result<()> {
    let lock = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path().with_extension("json.lock"))?;
    fs2::FileExt::try_lock_exclusive(&lock)?;
    let mut jobs = load()?;
    jobs.retain(|j| j.id != job.id);
    if jobs.len() >= 128 {
        if let Some(i) = jobs.iter().position(|j| j.state != "running") {
            jobs.remove(i);
        }
    }
    jobs.push(job.clone());
    let tmp = path().with_extension(format!("{}.tmp", Uuid::new_v4()));
    std::fs::write(&tmp, serde_json::to_vec(&jobs)?)?;
    std::fs::rename(tmp, path())?;
    Ok(())
}
fn lookup(id: &str, s: &Session) -> Result<Job> {
    load()?
        .into_iter()
        .find(|j| j.id == id && j.matches(s))
        .context("job not found")
}
pub(super) fn list(s: &Session) -> Result<Value> {
    let jobs = load()?
        .into_iter()
        .filter(|j| j.matches(s))
        .map(|j| j.summary())
        .collect::<Vec<_>>();
    Ok(json!({"jobs":jobs,"cached":true}))
}
async fn exec(s: Session, j: Vec<Session>, cmd: &str) -> Result<crate::ssh::CommandExecution> {
    let r = crate::ssh::execute_command(s, j, cmd, Duration::from_secs(30), 65536).await?;
    ensure!(!r.timed_out, "job operation timed out");
    ensure!(
        r.exit_code == Some(0),
        "job operation failed: {}",
        r.stderr.trim()
    );
    Ok(r)
}

pub(super) async fn start(
    s: Session,
    j: Vec<Session>,
    cmd: &str,
    shell: &str,
    name: Option<&str>,
) -> Result<Value> {
    static START: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = START.lock().await;
    ensure!(
        load()?.iter().filter(|j| j.state == "running").count() < 32,
        "job limit reached, refresh finished jobs with poll_job"
    );
    ensure!(name.unwrap_or("").len() <= 256, "job name too long");
    let id = Uuid::new_v4().simple().to_string();
    let windows = matches!(shell, "cmd" | "powershell" | "pwsh")
        && super::tools::platform::windows(&s, &j, Duration::from_secs(15)).await?;
    let launch = if windows {
        // OpenSSH on Windows closes its process tree on disconnect. Ask
        // the local process provider to create a job independent of SSH.
        let body = format!(
            r#"$ErrorActionPreference='Stop'
$script={{
$ProgressPreference='SilentlyContinue'
[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
$OutputEncoding=[Console]::OutputEncoding
$p=Join-Path $env:TEMP 'meatshell-job-{id}'
Set-Location -LiteralPath $HOME
{cmd} 2>&1 | Out-File -Encoding utf8 -LiteralPath ($p+'.log')
$LASTEXITCODE | Set-Content -Encoding ascii -LiteralPath ($p+'.exit')
}}
$line='powershell.exe -NoProfile -NonInteractive -Command "'+($script.ToString() -replace '[\r\n]+',';').Trim(';')+'"'
$r=Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{{CommandLine=$line}}
if ($r.ReturnValue -ne 0) {{throw ('Create process failed: '+$r.ReturnValue)}}
$r.ProcessId"#
        );
        let launch = ps("powershell", &body);
        ensure!(
            launch.len() <= 8100,
            "Windows job command too large, invoke a saved script"
        );
        launch
    } else {
        let log = format!("/tmp/meatshell-job-{id}.log");
        let body = shell_quote(&format!("( {cmd} )\nprintf '%s\\n' \"$?\" >{log}.exit"));
        format!("umask 077; if command -v setsid >/dev/null; then setsid sh -c {body} ms-{id} </dev/null >{log} 2>&1 & else nohup sh -c {body} ms-{id} </dev/null >{log} 2>&1 & fi; echo $!")
    };
    let r = exec(s.clone(), j, &launch).await?;
    let pid = r.stdout.trim().parse::<u32>().context("missing job pid")?;
    ensure!(pid > 1, "invalid pid");
    let job = Job {
        id,
        session_id: s.id,
        host: s.host,
        user: s.user,
        port: s.port,
        pid,
        windows,
        name: name.unwrap_or("").into(),
        started_at: SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
        state: "running".into(),
    };
    store(&job)
        .with_context(|| format!("job {} started but metadata save failed, pid {pid}", job.id))?;
    Ok(job.summary())
}

fn control(job: &Job, stop: bool) -> String {
    let (id, pid, log) = (&job.id, job.pid, job.log());
    if job.windows {
        let action = if stop {
            format!(
                "taskkill /PID {pid} /T /F | Out-Null; if ($LASTEXITCODE) {{exit 1}}; 'STOPPED'"
            )
        } else {
            "'RUNNING'".into()
        };
        ps(
            "powershell",
            &format!(
                r#"$ErrorActionPreference='Stop'
$f=Join-Path $env:TEMP 'meatshell-job-{id}.exit'
if(Test-Path -LiteralPath $f){{Get-Content -LiteralPath $f}}
elseif((Get-CimInstance Win32_Process -Filter 'ProcessId={pid}').CommandLine -like '*meatshell-job-{id}*'){{{action}}}
else{{'UNKNOWN'}}"#
            ),
        )
    } else {
        let action = if stop {
            format!("kill -TERM -{pid} 2>/dev/null || kill -TERM {pid} || exit 1; sleep 1; if owned; then kill -KILL -{pid} 2>/dev/null || kill -KILL {pid} || exit 1; fi; echo STOPPED")
        } else {
            "echo RUNNING".into()
        };
        format!(
            r#"owned() {{ ps -ww -p {pid} -o args= | grep -F 'ms-{id}' >/dev/null; }}
if [ -f {log}.exit ]; then cat {log}.exit; elif owned; then {action}; else echo UNKNOWN; fi"#
        )
    }
}
async fn status(s: Session, j: Vec<Session>, id: &str, stop: bool) -> Result<Value> {
    let mut job = lookup(id, &s)?;
    let mut exit = None;
    if job.state != "stopped" {
        let r = exec(s, j, &control(&job, stop)).await?;
        job.state = match r.stdout.trim() {
            "RUNNING" => "running",
            "STOPPED" => "stopped",
            "UNKNOWN" => "unknown",
            code => {
                exit = Some(code.parse::<i32>().context("invalid exit status")?);
                "exited"
            }
        }
        .into();
        store(&job)?;
    }
    let mut result = job.summary();
    result["exit_code"] = json!(exit);
    if stop {
        result["stopped"] = json!(job.state == "stopped");
        result["still_running"] = json!(job.state == "running" || job.state == "unknown");
    }
    Ok(result)
}
pub(super) async fn poll(s: Session, j: Vec<Session>, id: &str) -> Result<Value> {
    status(s, j, id, false).await
}
pub(super) async fn stop(s: Session, j: Vec<Session>, id: &str) -> Result<Value> {
    status(s, j, id, true).await
}

pub(super) async fn read_output(
    s: Session,
    j: Vec<Session>,
    id: &str,
    tail: u32,
    offset: Option<u64>,
) -> Result<Value> {
    let job = lookup(id, &s)?;
    let log = job.log();
    let cmd = if job.windows {
        let read = if let Some(n) = offset {
            format!(
                r#"$f=[IO.File]::Open($p,'Open','Read','ReadWrite')
try {{$f.Position={n};$b=New-Object byte[] 65537;$len=$f.Read($b,0,$b.Length);[Console]::OpenStandardOutput().Write($b,0,$len)}} finally {{$f.Dispose()}}"#
            )
        } else {
            format!("Get-Content -LiteralPath $p -Encoding UTF8 -Tail {tail}")
        };
        ps("powershell",&format!("$ErrorActionPreference='Stop';[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false);$p=Join-Path $env:TEMP 'meatshell-job-{id}.log'; {read}"))
    } else if let Some(n) = offset {
        format!(
            "test -r {log} && tail -c +{} {} | head -c 65537",
            n.saturating_add(1),
            shell_quote(&log)
        )
    } else {
        format!("tail -n {tail} {}", shell_quote(&log))
    };
    let mut target = s;
    if job.windows {
        target.encoding = "UTF-8".into();
    }
    let r = exec(target, j, &cmd).await?;
    let content = if job.windows && offset == Some(0) {
        r.stdout.trim_start_matches('\u{feff}')
    } else {
        &r.stdout
    };
    let mut result = json!({"job_id":id,"content":content,"truncated":r.truncated,"log_path":log});
    if let Some(n) = offset {
        result["next_offset"] = json!(n.saturating_add(r.raw_stdout_bytes as u64));
    }
    Ok(result)
}
