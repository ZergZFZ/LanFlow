//! Explicit update checks and in-memory verification. This module never runs a
//! downloaded program. HTTPS + GitHub's SHA-256 metadata are not code signing.

mod feed;
mod http;
pub(crate) mod install;
#[cfg(test)]
mod tests;

pub(crate) use {feed::Release, payload::Verified};
use std::{sync::{atomic::{AtomicBool, Ordering}, mpsc}, thread, time::{Duration, Instant}};

pub(crate) const RELEASES_URL: &str = "https://github.com/ZergZFZ/LanFlow/releases";
const MAX_ASSET: usize = 128 * 1024 * 1024;
const CHECK_BUDGET: Duration = Duration::from_secs(30);
const DOWNLOAD_BUDGET: Duration = Duration::from_secs(120);

mod payload {
    use super::Release;
    use sha2::{Digest, Sha256};

    pub(crate) struct Verified {
        release: Release,
        bytes: Vec<u8>,
    }

    impl Verified {
        pub(crate) fn release(&self) -> &Release { &self.release }
        pub(crate) fn bytes(&self) -> &[u8] { &self.bytes }
        #[cfg(test)]
        pub(crate) fn into_bytes(self) -> Vec<u8> { self.bytes }
    }

    pub(super) fn verify(release: &Release, bytes: Vec<u8>) -> Result<Verified, String> {
        if bytes.len() != release.size() {
            return Err("下载大小与官方发行信息不符，未应用更新。".into());
        }
        let digest: [u8; 32] = Sha256::digest(&bytes).into();
        if digest != release.sha256() {
            return Err("下载文件的 SHA-256 与官方发行信息不符，未应用更新。".into());
        }
        Ok(Verified { release: release.clone(), bytes })
    }
}

/// Blocking network work: call on a worker following explicit user intent.
pub(crate) fn check(current: &str) -> Result<Option<Release>, String> {
    let current = current.to_owned();
    bounded(CHECK_BUDGET, move |deadline| feed::check(&mut http::WinHttp, &current, deadline))
}

/// Blocking network work: successful return means both size and digest matched.
pub(crate) fn download(release: &Release) -> Result<Verified, String> {
    let release = release.clone();
    bounded(DOWNLOAD_BUDGET, move |deadline| download_with(&mut http::WinHttp, &release, deadline))
}

fn download_with(transport: &mut impl http::Transport, release: &Release, deadline: Instant) -> Result<Verified, String> {
    let path = release.download_path();
    let bytes = http::fetch(
        transport, http::Target::new("github.com", path), release.size(), true,
        deadline,
    )?;
    payload::verify(release, bytes)
}

// Synchronous WinHTTP caps individual operations, not wall time of a whole
// job. Bound the caller too, without allowing repeated clicks to leave a queue
// of detached requests. The last in-progress OS call may still unwind on its
// worker after timeout, but cannot publish a result or start another request.
fn bounded<T: Send + 'static>(budget: Duration,
    work: impl FnOnce(Instant) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    static BUSY: AtomicBool = AtomicBool::new(false);
    struct Slot;
    impl Drop for Slot {
        fn drop(&mut self) { BUSY.store(false, Ordering::Release); }
    }
    if BUSY.swap(true, Ordering::AcqRel) {
        return Err("上一项更新网络请求仍在结束，请稍后重试。".into());
    }
    let slot = Slot;
    let deadline = Instant::now() + budget;
    let (send, recv) = mpsc::sync_channel(1);
    thread::Builder::new().name("flickd-update".into()).spawn(move || {
        let reply = if Instant::now() < deadline { work(deadline) } else { Err(http::TIMEOUT.into()) };
        drop(slot);
        let _ = send.send(reply);
    }).map_err(|_| "无法启动更新检查，请手动打开官方发布页。")?;
    let reply = recv.recv_timeout(deadline.saturating_duration_since(Instant::now())).map_err(|error| match error {
        mpsc::RecvTimeoutError::Timeout => http::TIMEOUT,
        mpsc::RecvTimeoutError::Disconnected => "更新网络任务异常结束，请稍后重试。",
    })?;
    if Instant::now() >= deadline { return Err(http::TIMEOUT.into()); }
    reply
}
