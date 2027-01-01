//! Bounded background icon loading for the current viewport.

use crate::platform::{Icon, load_icon};
use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const WORKERS: usize = 3;
const MAX_PENDING: usize = 128;
const MAX_READY: usize = 64;
const MAX_RECENT: usize = 256;
const RESULT_COOLDOWN: Duration = Duration::from_millis(350);

type ResultItem = (usize, Option<Icon>);

struct Job {
    id: usize,
    path: PathBuf,
    custom: Option<PathBuf>,
    size: u32,
}

#[derive(Default)]
struct State {
    visible: VecDeque<Job>,
    previous: VecDeque<Job>,
    running: HashSet<usize>,
    ready: VecDeque<ResultItem>,
    recent: VecDeque<(usize, Instant)>,
    stopped: bool,
}

impl State {
    fn begin_frame(&mut self) {
        // Previous requests can be promoted if they remain visible. Workers
        // never start unconfirmed work from a previous viewport.
        std::mem::swap(&mut self.visible, &mut self.previous);
        self.visible.clear();
    }

    fn request(&mut self, id: usize, make_job: impl FnOnce() -> Job, now: Instant) -> bool {
        while self
            .recent
            .front()
            .is_some_and(|&(_, when)| now.saturating_duration_since(when) >= RESULT_COOLDOWN)
        {
            self.recent.pop_front();
        }
        if self.visible.len() == MAX_PENDING
            || self.visible.iter().any(|job| job.id == id)
            || self.running.contains(&id)
            || self.ready.iter().any(|&(ready_id, _)| ready_id == id)
            || self.recent.iter().any(|&(recent_id, _)| recent_id == id)
        {
            return false;
        }

        let job = self
            .previous
            .iter()
            .position(|job| job.id == id)
            .and_then(|index| self.previous.remove(index))
            .unwrap_or_else(make_job);
        self.visible.push_back(job);
        true
    }

    fn take_job(&mut self) -> Option<Job> {
        // Reserve room for the result before starting any platform call.
        if self.ready.len() + self.running.len() >= MAX_READY {
            return None;
        }
        let job = self.visible.pop_front()?;
        self.running.insert(job.id);
        Some(job)
    }

    fn finish_job(&mut self, item: ResultItem) {
        self.running.remove(&item.0);
        self.ready.push_back(item);
    }

    fn take_result(&mut self, now: Instant) -> Option<ResultItem> {
        let item = self.ready.pop_front()?;
        if self.recent.len() == MAX_RECENT {
            self.recent.pop_front();
        }
        self.recent.push_back((item.0, now));
        Some(item)
    }
}

struct Shared {
    state: Mutex<State>,
    work: Condvar,
    wake: async_channel::Sender<()>,
}

pub struct IconPool {
    shared: Arc<Shared>,
    pub events: async_channel::Receiver<()>,
}

impl IconPool {
    pub fn new() -> Self {
        let (wake, events) = async_channel::bounded(1);
        let pool = Self {
            shared: Arc::new(Shared { state: Mutex::default(), work: Condvar::new(), wake }),
            events,
        };
        for index in 0..WORKERS {
            let shared = Arc::clone(&pool.shared);
            // Detached workers finish at most their current load on shutdown.
            thread::Builder::new()
                .name(format!("flickd-icon-{index}"))
                .spawn(move || worker(&shared))
                .expect("failed to start icon worker");
        }
        pool
    }

    /// Start a viewport pass before requesting its visible items in draw order.
    pub fn begin_frame(&self) {
        self.shared.state.lock().unwrap().begin_frame();
    }

    /// Queue an icon for an immutable item ID. Inputs must stay stable per ID
    /// for the life of this pool. Re-request visible misses on later passes;
    /// unstarted work from older viewports is not guaranteed a result.
    pub fn request(&self, id: usize, path: &str, custom: Option<&str>, size: u32) {
        let queued = self.shared.state.lock().unwrap().request(
            id,
            || Job {
                id,
                path: PathBuf::from(path),
                custom: custom.map(PathBuf::from),
                size,
            },
            Instant::now(),
        );
        if queued {
            self.shared.work.notify_one();
        }
    }

    /// Poll one completed load without waiting for platform I/O. An inner
    /// `None` means a platform load was attempted but yielded no icon.
    pub fn try_recv(&self) -> Option<(usize, Option<Icon>)> {
        let item = self
            .shared
            .state
            .lock()
            .unwrap()
            .take_result(Instant::now());
        if item.is_some() {
            self.shared.work.notify_one();
        }
        item
    }
}

impl Drop for IconPool {
    fn drop(&mut self) {
        self.shared.state.lock().unwrap().stopped = true;
        self.shared.work.notify_all();
    }
}

fn worker(shared: &Shared) {
    loop {
        let job = {
            let mut state = shared.state.lock().unwrap();
            loop {
                if state.stopped {
                    return;
                }
                if let Some(job) = state.take_job() {
                    break job;
                }
                state = shared.work.wait(state).unwrap();
            }
        };

        let icon = load_icon(&job.path, job.custom.as_deref(), job.size);
        let mut state = shared.state.lock().unwrap();
        if state.stopped {
            return;
        }
        state.finish_job((job.id, icon));
        let _ = shared.wake.try_send(());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request_at(state: &mut State, id: usize, now: Instant) -> bool {
        state.request(
            id,
            || Job {
                id,
                path: PathBuf::from("example.exe"),
                custom: None,
                size: 96,
            },
            now,
        )
    }

    #[test]
    fn only_latest_viewport_dispatches_in_draw_order() {
        let (mut state, now) = (State::default(), Instant::now());
        for id in [1, 2, 3] {
            assert!(request_at(&mut state, id, now));
        }
        state.begin_frame();
        assert!(state.take_job().is_none());
        assert!(request_at(&mut state, 4, now));
        assert!(state.request(2, || panic!("existing job was not promoted"), now));
        assert_eq!(state.take_job().unwrap().id, 4);
        assert_eq!(state.take_job().unwrap().id, 2);
        assert!(state.take_job().is_none());
        state.begin_frame();
        assert!(state.previous.is_empty());
    }

    #[test]
    fn duplicate_requests_are_suppressed_until_cooldown_expires() {
        let (mut state, now) = (State::default(), Instant::now());
        assert!(request_at(&mut state, 7, now));
        assert!(!request_at(&mut state, 7, now));
        assert_eq!(state.take_job().unwrap().id, 7);
        state.begin_frame();
        assert!(!request_at(&mut state, 7, now));
        state.finish_job((7, None));
        assert!(!request_at(&mut state, 7, now));
        assert!(matches!(state.take_result(now), Some((7, None))));
        assert!(!request_at(&mut state, 7, now));
        assert!(request_at(&mut state, 7, now + RESULT_COOLDOWN));
    }

    #[test]
    fn scrolling_and_delayed_polling_keep_the_queues_bounded() {
        let (mut state, now) = (State::default(), Instant::now());
        for frame in 0..8 {
            state.begin_frame();
            for i in 0..MAX_PENDING {
                assert!(request_at(&mut state, frame * (MAX_PENDING + 1) + i, now));
            }
            assert!(!request_at(&mut state, usize::MAX, now));
            assert_eq!(state.visible.len(), MAX_PENDING);
            assert!(state.previous.len() <= MAX_PENDING);
        }
        for _ in 0..MAX_READY - WORKERS {
            let job = state.take_job().unwrap();
            state.finish_job((job.id, None));
        }
        let in_flight: Vec<_> = (0..WORKERS).map(|_| state.take_job().unwrap().id).collect();
        assert_eq!(state.ready.len() + state.running.len(), MAX_READY);
        assert!(!state.visible.is_empty());
        assert!(state.take_job().is_none());
        for id in in_flight.into_iter().rev() {
            state.finish_job((id, None));
        }
        assert_eq!(state.ready.len(), MAX_READY);
        assert!(state.take_job().is_none());
        assert!(state.take_result(now).is_some());
        assert!(state.take_job().is_some());
    }

    #[test]
    fn revisited_viewport_keeps_inflight_jobs_and_resubmits_abandoned_jobs() {
        let (mut state, now) = (State::default(), Instant::now());
        assert!(request_at(&mut state, 1, now));
        assert!(request_at(&mut state, 2, now));
        assert_eq!(state.take_job().unwrap().id, 1);

        state.begin_frame();
        assert!(request_at(&mut state, 3, now));
        assert_eq!(state.take_job().unwrap().id, 3);

        state.begin_frame();
        // ID 1 is still hot. ID 2 was neither started nor visible in the
        // intervening frame, so revisiting it must create a new job.
        assert!(!state.request(1, || panic!("in-flight job was duplicated"), now));
        assert!(state.previous.is_empty());
        assert!(request_at(&mut state, 2, now));
        assert_eq!(state.take_job().unwrap().id, 2);
        assert!(state.take_job().is_none());
    }

    #[test]
    fn out_of_order_completions_keep_their_tokens_and_failed_loads_do_not_block_others() {
        let (mut state, now) = (State::default(), Instant::now());
        let (old, new, failed) = (100, 101, 102);
        assert!(request_at(&mut state, old, now));
        assert_eq!(state.take_job().unwrap().id, old);

        state.begin_frame();
        assert!(state.request(
            new,
            || Job {
                id: new,
                path: PathBuf::from(r"X:\synthetic\new.exe"),
                custom: Some(PathBuf::from(r"X:\synthetic\new.png")),
                size: 128,
            },
            now,
        ));
        let job = state.take_job().unwrap();
        assert_eq!(job.id, new);
        assert_eq!(job.path, PathBuf::from(r"X:\synthetic\new.exe"));
        assert_eq!(job.custom, Some(PathBuf::from(r"X:\synthetic\new.png")));
        assert_eq!(job.size, 128);
        assert!(request_at(&mut state, failed, now));
        assert_eq!(state.take_job().unwrap().id, failed);

        let pixel = |bgra: [u8; 4]| Some(Icon { width: 1, height: 1, bgra: bgra.to_vec() });
        state.finish_job((failed, None));
        state.finish_job((new, pixel([0, 0, 255, 255])));
        state.finish_job((old, pixel([255, 0, 0, 255])));
        assert!(matches!(state.take_result(now), Some((id, None)) if id == failed));
        for (expected_id, bgra) in [(new, [0, 0, 255, 255]), (old, [255, 0, 0, 255])] {
            let (id, image) = state.take_result(now).unwrap();
            assert_eq!(id, expected_id);
            assert_eq!(image.unwrap().bgra, bgra);
        }
        assert!(state.take_result(now).is_none());
        assert!(!request_at(&mut state, failed, now + RESULT_COOLDOWN - Duration::from_millis(1)));
        assert!(request_at(&mut state, failed, now + RESULT_COOLDOWN));
    }

    #[test]
    fn recent_completion_tracking_stays_bounded_during_a_burst() {
        let (mut state, now) = (State::default(), Instant::now());
        for id in 0..MAX_RECENT * 3 {
            assert!(request_at(&mut state, id, now));
            let job = state.take_job().unwrap();
            state.finish_job((job.id, None));
            assert!(matches!(state.take_result(now), Some((done, None)) if done == id));
            assert_eq!(state.recent.len(), (id + 1).min(MAX_RECENT));
        }
        assert!(!request_at(&mut state, MAX_RECENT * 2, now));
        assert!(!request_at(&mut state, MAX_RECENT * 3 - 1, now));
        assert!(request_at(&mut state, 0, now));
    }
}
