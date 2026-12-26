//! Exclusive leases: cancelling a call never interrupts another user's channel.
use super::*;
use crate::ssh::connection::LeaseGuard;
use sha2::{Digest, Sha256};
use std::{
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};

tokio::task_local! {pub(crate) static CALLER:String;}
pub(crate) fn caller() -> String {
    CALLER
        .try_with(Clone::clone)
        .unwrap_or_else(|_| "stdio".into())
}

pub(crate) fn route_key(s: &Session, j: &[Session]) -> Result<[u8; 32]> {
    let mut hash = Sha256::new();
    serde_json::to_writer(&mut hash, &(caller(), s, j))?;
    for target in j.iter().chain(std::iter::once(s)) {
        if !target.private_key_path.is_empty() {
            let metadata = std::fs::metadata(&target.private_key_path).ok();
            serde_json::to_writer(&mut hash, &metadata.map(|m| (m.len(), m.modified().ok())))?;
        }
    }
    let trust = crate::config::data_dir().join("known_hosts");
    hash.update(std::fs::read(trust).unwrap_or_default());
    Ok(hash.finalize().into())
}
pub(crate) struct Lease {
    pub(crate) handle: Handle<ClientHandler>,
    _jump: Vec<Handle<ClientHandler>>,
    _guard: LeaseGuard,
    key: [u8; 32],
    since: Instant,
}
static IDLE: LazyLock<Mutex<Vec<Lease>>> = LazyLock::new(Default::default);
fn ttl() -> Duration {
    Duration::from_secs(
        std::env::var("MEATSHELL_POOL_IDLE_SECONDS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(300)
            .min(3600),
    )
}
impl Lease {
    fn live(&self) -> bool {
        self.since.elapsed() < ttl() && !self.handle.is_closed()
    }
    pub(crate) async fn acquire(s: &Session, j: &[Session]) -> Result<Self> {
        let key = route_key(s, j)?;
        {
            let mut idle = IDLE.lock().unwrap();
            idle.retain(Self::live);
            if let Some(i) = idle.iter().position(|l| l.key == key) {
                return Ok(idle.swap_remove(i));
            }
        }
        let guard = LeaseGuard::new();
        let (handle, jump) = guard
            .scope(async {
                let (events, rx) = mpsc::unbounded_channel();
                drop(rx);
                let config = ssh_client_config();
                let (mut h, mut hops, mut forwards) =
                    connect_ssh(s, j, config.clone(), &events).await?;
                match authenticate_session(&mut h, &mut hops, &mut forwards, s, j, config, &events)
                    .await?
                {
                    AuthResult::Success => Ok((h, hops)),
                    AuthResult::Cancelled => Err(anyhow!("login cancelled")),
                    AuthResult::Failed => Err(anyhow!("authentication failed")),
                }
            })
            .await?;
        Ok(Self {
            handle,
            _jump: jump,
            _guard: guard,
            key,
            since: Instant::now(),
        })
    }
    // Only callers that drained the operation normally may recycle.
    pub(crate) fn recycle(mut self) {
        if ttl().is_zero() || self.handle.is_closed() {
            return;
        }
        self.since = Instant::now();
        let mut idle = IDLE.lock().unwrap();
        idle.retain(Self::live);
        if idle.len() >= 32 {
            idle.remove(0);
        }
        idle.push(self);
        static CLEAN: std::sync::Once = std::sync::Once::new();
        CLEAN.call_once(|| {
            tokio::spawn(async {
                loop {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    IDLE.lock().unwrap().retain(Lease::live);
                }
            });
        });
    }
}
