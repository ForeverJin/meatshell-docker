//! Non-interactive SFTP operations shared by CLI and MCP adapters.

use std::time::Duration;

use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::config::Session;
use crate::sftp::SftpCommand;
use crate::ssh::SessionEvent;

// Dropping a cancelled HTTP/CLI operation must stop its detached SFTP worker.
// Sending Close alone can wait behind a stalled transfer; abort also drops the
// SSH connection's existing cancellation guard.
struct AutomationSftp(crate::sftp::SftpHandle);
impl std::ops::Deref for AutomationSftp {
    type Target = crate::sftp::SftpHandle;
    fn deref(&self) -> &Self::Target { &self.0 }
}
impl Drop for AutomationSftp {
    fn drop(&mut self) {
        let _ = self.0.commands.send(SftpCommand::Close);
        self.0.join.abort();
    }
}


pub(super) async fn list(
    session: Session,
    jump: Vec<Session>,
    path: String,
    timeout: Duration,
) -> Result<Value> {
    operation(session,jump,SftpCommand::ListDir(path),"list",timeout).await
}

pub(super) async fn read_text(
    session: Session,
    jump: Vec<Session>,
    path: String,
    timeout: Duration,
) -> Result<Value> {
    let (events, mut event_rx) = mpsc::unbounded_channel();
    let handle = AutomationSftp(crate::sftp::spawn_sftp(&tokio::runtime::Handle::current(), session, jump, events));
    handle
        .commands
        .send(SftpCommand::ReadText {
            remote: path.clone(),
            edit: false,
        })
        .map_err(|_| anyhow!("SFTP worker stopped before reading {path}"))?;

    let result = tokio::time::timeout(timeout, async {
        let mut last_status = String::new();
        while let Some(event) = event_rx.recv().await {
            match event {
                SessionEvent::SftpFileText {
                    path: event_path,
                    content,
                    error,
                    ..
                } if event_path == path => {
                    if error.is_empty() {
                        return Ok(json!({ "path": event_path, "content": content }));
                    }
                    return Err(anyhow!(error));
                }
                SessionEvent::SftpError(error) => return Err(anyhow!(error)),
                SessionEvent::SftpStatus(status) => last_status = status,
                SessionEvent::HostKeyPrompt { responder, .. } => {
                    responder.respond(false);
                    return Err(anyhow!("remote host key is not trusted by MeatShell"));
                }
                SessionEvent::CredentialPrompt { responder, .. } => {
                    responder.respond(None);
                    return Err(anyhow!("saved session credentials are incomplete"));
                }
                SessionEvent::MfaPrompt { responder, .. } => {
                    responder.respond(None);
                    return Err(anyhow!(
                        "interactive MFA is not supported by MCP file tools"
                    ));
                }
                _ => {}
            }
        }
        Err(anyhow!(if last_status.is_empty() {
            "SFTP worker stopped before returning the file".to_string()
        } else {
            last_status
        }))
    })
    .await
    .map_err(|_| anyhow!("SFTP read timed out"))?;
    let _ = handle.commands.send(SftpCommand::Close);
    result
}

pub(super) async fn transfer(
    session: Session,
    jump: Vec<Session>,
    command: SftpCommand,
    upload: bool,
    timeout: Duration,
) -> Result<Value> {
    let (events, mut event_rx) = mpsc::unbounded_channel();
    let handle = AutomationSftp(crate::sftp::spawn_sftp(&tokio::runtime::Handle::current(), session, jump, events));
    handle
        .commands
        .send(command)
        .map_err(|_| anyhow!("SFTP worker stopped before starting the transfer"))?;

    let result = tokio::time::timeout(timeout, async {
        let mut last_status = String::new();
        while let Some(event) = event_rx.recv().await {
            match event {
                SessionEvent::SftpTransfer {
                    name,
                    is_upload,
                    transferred,
                    total,
                    state,
                    msg,
                    ..
                } if is_upload == upload && state != 0 => {
                    if state == 1 {
                        return Ok(json!({
                            "name": name,
                            "direction": if upload { "upload" } else { "download" },
                            "transferred": transferred,
                            "total": total,
                        }));
                    }
                    return Err(anyhow!(if msg.is_empty() {
                        "SFTP transfer failed".to_string()
                    } else {
                        msg
                    }));
                }
                SessionEvent::SftpError(error) => return Err(anyhow!(error)),
                SessionEvent::SftpStatus(status) => last_status = status,
                SessionEvent::HostKeyPrompt { responder, .. } => {
                    responder.respond(false);
                    return Err(anyhow!("remote host key is not trusted by MeatShell"));
                }
                SessionEvent::CredentialPrompt { responder, .. } => {
                    responder.respond(None);
                    return Err(anyhow!("saved session credentials are incomplete"));
                }
                SessionEvent::MfaPrompt { responder, .. } => {
                    responder.respond(None);
                    return Err(anyhow!(
                        "interactive MFA is not supported by MCP file tools"
                    ));
                }
                _ => {}
            }
        }
        Err(anyhow!(if last_status.is_empty() {
            "SFTP worker stopped before completing the transfer".to_string()
        } else {
            last_status
        }))
    })
    .await
    .map_err(|_| anyhow!("SFTP transfer timed out"))?;
    let _ = handle.commands.send(SftpCommand::Close);
    result
}

/// The underlying lease is discarded on cancellation or timeout.
pub(super) async fn operation(
    session: Session,
    jump: Vec<Session>,
    command: SftpCommand,
    op: &str,
    timeout: Duration,
) -> Result<Value> {
    tokio::time::timeout(timeout,crate::sftp::pooled_operation(&session,&jump,command))
        .await.map_err(|_| anyhow!("SFTP {op} timed out"))?
}

pub(super) async fn write_text(
    session: Session,
    jump: Vec<Session>,
    path: String,
    content: String,
    backup: bool,
    timeout: Duration,
) -> Result<Value> {
    operation(
        session,
        jump,
        SftpCommand::WriteTextAtomic {
            remote: path,
            content,
            backup,
        },
        "write",
        timeout,
    )
    .await
}

pub(super) async fn stat(
    session: Session,
    jump: Vec<Session>,
    path: String,
    timeout: Duration,
) -> Result<Value> {
    operation(session, jump, SftpCommand::Stat(path), "stat", timeout).await
}

pub(super) async fn mkdir(
    session: Session,
    jump: Vec<Session>,
    path: String,
    timeout: Duration,
) -> Result<Value> {
    operation(session, jump, SftpCommand::MkDir(path), "mkdir", timeout).await
}

pub(super) async fn rename(
    session: Session,
    jump: Vec<Session>,
    from: String,
    to: String,
    timeout: Duration,
) -> Result<Value> {
    operation(
        session,
        jump,
        SftpCommand::Rename { from, to },
        "rename",
        timeout,
    )
    .await
}

pub(super) async fn remove(
    session: Session,
    jump: Vec<Session>,
    path: String,
    recursive: bool,
    timeout: Duration,
) -> Result<Value> {
    operation(
        session,
        jump,
        SftpCommand::Remove { path, recursive },
        "delete",
        timeout,
    )
    .await
}

pub(super) async fn read_slice(
    session: Session,
    jump: Vec<Session>,
    path: String,
    offset: u64,
    max_bytes: usize,
    tail_lines: Option<u32>,
    timeout: Duration,
) -> Result<Value> {
    operation(
        session,
        jump,
        SftpCommand::ReadTextSlice {
            remote: path,
            offset,
            max_bytes,
            tail_lines,
        },
        "read_text",
        timeout,
    )
    .await
}
