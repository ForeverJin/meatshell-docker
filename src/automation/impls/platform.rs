use super::*;
use crate::ssh::ProbeOutcome;
use base64::{engine::general_purpose::STANDARD, Engine};

pub(super) fn capabilities(id: &str, frontend: Frontend) -> Result<Value> {
    let store = load_store(frontend)?;
    let s = visible_session(&store, id, frontend)?;
    let ssh = s.kind.as_str() == "ssh"
        && visible_jump_chain(&store, s, frontend).is_ok()
        && (!frontend.is_mcp() || store.mcp_use_saved_credentials());
    let commands = ssh && (!frontend.is_mcp() || store.mcp_allow_commands());
    let write = ssh && (!frontend.is_mcp() || store.mcp_allow_file_transfers());
    Ok(
        json!({"session_id":id,"encoding":s.encoding,"commands":commands,"shared_shell":commands,"terminals":commands && frontend.is_mcp(),"max_terminals_per_user":5,"jobs":commands && frontend.is_mcp(),"file_read":ssh,"file_write":write,"remote_delete":write && frontend.allows_remote_delete(),"max_timeout_seconds":MAX_TIMEOUT_SECONDS,"max_output_bytes":MAX_OUTPUT_BYTES,"max_batch":MAX_BATCH_COMMANDS}),
    )
}

pub(super) async fn test(a: &Value, frontend: Frontend) -> Result<Value> {
    let target = sftp_target(a, 30)?;
    let (s, j) = sftp_context(&target, frontend)?;
    let now = std::time::Instant::now();
    let status = match crate::ssh::probe_connection(s, j, target.timeout).await? {
        ProbeOutcome::Ok => "ok",
        ProbeOutcome::HostKey { changed: true, .. } => "host_key_changed",
        ProbeOutcome::HostKey { .. } => "unknown_host_key",
        ProbeOutcome::MissingCredentials { .. } => "missing_credentials",
        ProbeOutcome::MfaRequired { .. } => "mfa_required",
    };
    Ok(json!({"connected":status=="ok","status":status,"latency_ms":now.elapsed().as_millis()}))
}

pub(super) fn ps_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}
pub(crate) fn ps(exe: &str, body: &str) -> String {
    let body = format!("$ProgressPreference='SilentlyContinue'\n{body}");
    let bytes: Vec<_> = body.encode_utf16().flat_map(u16::to_le_bytes).collect();
    format!(
        "{exe} -NoProfile -NonInteractive -EncodedCommand {}",
        STANDARD.encode(bytes)
    )
}

pub(crate) async fn windows(s: &Session, j: &[Session], timeout: Duration) -> Result<bool> {
    let r = crate::ssh::execute_command(
        s.clone(),
        j.to_vec(),
        "cmd.exe /d /c echo MEATSHELL_%OS%",
        timeout,
        1024,
    )
    .await?;
    ensure!(!r.timed_out, "OS probe timed out");
    Ok(r.stdout.contains("MEATSHELL_Windows_NT"))
}

pub(super) async fn info(a: &Value, frontend: Frontend) -> Result<Value> {
    let (s, j) = command_context(session_id_arg(a)?, frontend)?;
    let timeout = timeout_arg(a, 30)?;
    let win = windows(&s, &j, timeout).await?;
    let command = if win {
        ps(
            "powershell",
            r#"
[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
$os=Get-CimInstance Win32_OperatingSystem
$tools=@{}; foreach($n in 'git','docker','python','pwsh','powershell','cmd'){ $tools[$n]=[bool](Get-Command $n -ErrorAction SilentlyContinue) }
$login=(Get-ItemProperty 'HKLM:\SOFTWARE\OpenSSH' -ErrorAction SilentlyContinue).DefaultShell
if(!$login){$login='cmd.exe'}
@{os='windows';login_shell=$login;version=[Environment]::OSVersion.VersionString;architecture=$env:PROCESSOR_ARCHITECTURE;cpu_cores=[Environment]::ProcessorCount;memory_bytes=($os.TotalVisibleMemorySize*1024);disks=@(Get-PSDrive -PSProvider FileSystem|Select-Object Name,Used,Free);code_page=(cmd /c chcp) -replace '\D','';home=$HOME;script_shell='powershell';tools=$tools}|ConvertTo-Json -Compress -Depth 4"#,
        )
    } else {
        r#"uname -s; uname -r; uname -m; echo "$SHELL"; echo "$HOME"; getconf _NPROCESSORS_ONLN 2>/dev/null || echo 0; awk '/MemTotal/{print $2}' /proc/meminfo 2>/dev/null || echo 0; locale charmap 2>/dev/null || echo unknown; for n in sh bash git docker python python3 pwsh; do command -v "$n" >/dev/null && printf '%s ' "$n"; done; echo; df -Pk"#.to_owned()
    };
    let mut target = s.clone();
    target.encoding = "UTF-8".into();
    let r = crate::ssh::execute_command(target, j, &command, timeout, 65536).await?;
    ensure!(
        !r.timed_out && r.exit_code == Some(0),
        "system probe failed: {}",
        r.stderr
    );
    let mut value = if win {
        serde_json::from_str(&r.stdout).context("Windows system information")?
    } else {
        let mut l = r.stdout.lines();
        let mut next = || l.next().unwrap_or("");
        let mut data = json!({"os":next().to_lowercase(),"version":next(),"architecture":next(),"login_shell":next(),"home":next(),"cpu_cores":next().parse::<u64>().ok(),"memory_bytes":next().parse::<u64>().ok().and_then(|k|k.checked_mul(1024)),"locale_encoding":next(),"script_shell":"sh","tools":next().split_whitespace().map(|n|(n.to_string(),json!(true))).collect::<serde_json::Map<_,_>>()});
        data["disks"] = json!(l.collect::<Vec<_>>());
        data
    };
    value["encoding"] = json!(s.encoding);
    Ok(value)
}

pub(super) async fn shell(
    a: &Value,
    s: &mut Session,
    j: &[Session],
    wrap: bool,
    timeout: Duration,
) -> Result<String> {
    if let Some(label) = optional_string(a, "encoding")? {
        ensure!(
            encoding_rs::Encoding::for_label(label.as_bytes()).is_some(),
            "invalid encoding argument"
        );
        s.encoding = label.into();
    }
    let shell = optional_string(a, "shell")?.unwrap_or("auto");
    let chosen = match shell {
        "auto" if !wrap => "",
        "auto" if windows(s, j, timeout).await? => "powershell",
        "auto" => "sh",
        "powershell" | "pwsh" | "cmd" | "bash" | "sh" => shell,
        _ => anyhow::bail!("invalid shell argument"),
    };
    if matches!(chosen, "powershell" | "cmd" | "pwsh") && a.get("encoding").is_none() {
        s.encoding = "UTF-8".into();
    }
    Ok(chosen.into())
}

pub(super) fn build(
    shell: &str,
    command: &str,
    cwd: Option<&str>,
    env: &[(String, String)],
) -> Result<String> {
    use super::super::shell::shell_quote;
    ensure!(
        !command.contains('\0') && !cwd.unwrap_or("").contains('\0'),
        "invalid NUL in command or cwd"
    );
    match shell {
        "" => Ok(command.into()),
        "bash" | "sh" => Ok(build_command(
            &format!("{shell} -c {}", shell_quote(command)),
            cwd,
            env,
        )),
        "powershell" | "pwsh" | "cmd" => {
            let mut body=String::from("$ErrorActionPreference='Stop'\n[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)\n");
            if let Some(dir) = cwd {
                body.push_str(&format!("Set-Location -LiteralPath {}\n", ps_quote(dir)));
            }
            for (k, v) in env {
                body.push_str(&format!("$env:{k}={}\n", ps_quote(v)));
            }
            if shell == "cmd" {
                body.push_str(&format!(
                    r#"$p=Join-Path $env:TEMP ([guid]::NewGuid().ToString()+'.cmd')
try {{
[IO.File]::WriteAllText($p,"@echo off`r`nchcp 65001 >nul`r`n"+{},[Text.UTF8Encoding]::new($false))
& $env:ComSpec /d /c call $p
exit $LASTEXITCODE
}} finally {{Remove-Item -LiteralPath $p -ErrorAction SilentlyContinue}}"#,
                    ps_quote(command)
                ));
            } else {
                body.push_str(command);
                body.push_str("\nif ($null -ne $LASTEXITCODE) {exit $LASTEXITCODE}");
            }
            let result = ps(if shell == "cmd" { "powershell" } else { shell }, &body);
            ensure!(
                result.len() <= 8100,
                "script exceeds Windows command line limit, upload a script and invoke it by path"
            );
            Ok(result)
        }
        _ => anyhow::bail!("invalid shell argument"),
    }
}
