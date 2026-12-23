use std::{
    collections::VecDeque,
    mem,
    time::{Duration, Instant},
};

pub const FRAME_INTERVAL: Duration = Duration::from_millis(16);

struct DelayedTask<T> {
    due: Instant,
    seq: u64,
    task: T,
}

pub struct TaskScheduler<T> {
    navigation_id: u64,
    ready: VecDeque<T>,
    timers: Vec<DelayedTask<T>>,
    next_seq: u64,
    next_frame: Option<Instant>,
}

impl<T> Default for TaskScheduler<T> {
    fn default() -> Self {
        Self {
            navigation_id: 0,
            ready: VecDeque::new(),
            timers: Vec::new(),
            next_seq: 0,
            next_frame: None,
        }
    }
}

impl<T> TaskScheduler<T> {
    pub fn navigation_id(&self) -> u64 {
        self.navigation_id
    }
    pub fn is_current(&self, nav_id: u64) -> bool {
        self.navigation_id == nav_id
    }
    pub fn advance_navigation(&mut self) -> u64 {
        self.navigation_id += 1;
        self.timers.clear();
        self.next_frame = None;
        self.navigation_id
    }
    pub fn enqueue(&mut self, task: T) {
        self.ready.push_back(task);
    }
    pub fn schedule_after(&mut self, now: Instant, delay: Duration, task: T) {
        let seq = self.next_seq;
        self.next_seq += 1;
        self.timers.push(DelayedTask {
            due: now + delay,
            seq,
            task,
        })
    }
    pub fn request_frame(&mut self, now: Instant) {
        self.next_frame.get_or_insert(now + FRAME_INTERVAL);
    }
    pub fn pop_ready(&mut self, now: Instant) -> Option<T> {
        let (mut due_timers, pending): (Vec<_>, Vec<_>) = mem::take(&mut self.timers)
            .into_iter()
            .partition(|t| t.due <= now);
        self.timers = pending;
        due_timers.sort_by_key(|t| (t.due, t.seq));
        self.ready.extend(due_timers.into_iter().map(|t| t.task));
        self.ready.pop_front()
    }
    pub fn take_due_frame(&mut self, now: Instant) -> bool {
        self.next_frame.take_if(|t| now >= *t).is_some()
    }
    pub fn next_wakeup(&self, now: Instant) -> Option<Duration> {
        if !self.ready.is_empty() {
            return Some(Duration::ZERO);
        }
        let earliest = self
            .timers
            .iter()
            .map(|t| t.due)
            .chain(self.next_frame)
            .min()?;
        Some(earliest.saturating_duration_since(now))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enqueues_and_pops_macrotasks_in_fifo_order() {
        let mut sched = TaskScheduler::default();
        let now = Instant::now();
        assert_eq!(sched.next_wakeup(now), None);

        sched.enqueue("first");
        sched.enqueue("second");
        assert_eq!(sched.next_wakeup(now), Some(Duration::ZERO));
        assert_eq!(sched.pop_ready(now), Some("first"));
        assert_eq!(sched.pop_ready(now), Some("second"));
        assert_eq!(sched.pop_ready(now), None);
        assert_eq!(sched.next_wakeup(now), None);
    }

    #[test]
    fn fires_timers_in_due_and_registration_order() {
        let mut sched = TaskScheduler::default();
        let base = Instant::now();

        sched.schedule_after(base, Duration::from_millis(50), "t50");
        sched.schedule_after(base, Duration::from_millis(20), "t20_first");
        sched.schedule_after(base, Duration::from_millis(20), "t20_second");
        sched.schedule_after(base, Duration::from_millis(10), "t10");

        assert_eq!(sched.next_wakeup(base), Some(Duration::from_millis(10)));
        assert_eq!(sched.pop_ready(base + Duration::from_millis(9)), None);

        // 到 25ms 时，10ms 与两个 20ms 定时器均到期，按 (due, seq) 顺序逐个弹出
        let at_25 = base + Duration::from_millis(25);
        assert_eq!(sched.pop_ready(at_25), Some("t10"));
        assert_eq!(sched.pop_ready(at_25), Some("t20_first"));
        assert_eq!(sched.pop_ready(at_25), Some("t20_second"));
        assert_eq!(sched.pop_ready(at_25), None);
        assert_eq!(sched.next_wakeup(at_25), Some(Duration::from_millis(25)));

        assert_eq!(sched.pop_ready(base + Duration::from_millis(50)), Some("t50"));
        assert_eq!(sched.next_wakeup(base + Duration::from_millis(50)), None);
    }

    #[test]
    fn coalesces_frame_requests_to_16ms_interval() {
        let mut sched = TaskScheduler::<()>::default();
        let base = Instant::now();

        sched.request_frame(base);
        // 5ms 后再次预约 rAF 应合并到同一次 16ms 节拍，不向后顺延
        sched.request_frame(base + Duration::from_millis(5));
        assert_eq!(
            sched.next_wakeup(base + Duration::from_millis(5)),
            Some(Duration::from_millis(11))
        );
        assert!(!sched.take_due_frame(base + Duration::from_millis(15)));
        assert!(sched.take_due_frame(base + FRAME_INTERVAL));
        assert!(!sched.take_due_frame(base + FRAME_INTERVAL));
    }

    #[test]
    fn advance_navigation_increments_id_and_discards_old_timers_and_frame() {
        let mut sched = TaskScheduler::default();
        let base = Instant::now();
        let nav0 = sched.navigation_id();
        assert!(sched.is_current(nav0));

        sched.schedule_after(base, Duration::from_millis(10), "stale_timer");
        sched.request_frame(base);

        let nav1 = sched.advance_navigation();
        assert_eq!(nav1, nav0 + 1);
        assert!(!sched.is_current(nav0));
        assert!(sched.is_current(nav1));
        assert_eq!(sched.next_wakeup(base), None);
        assert_eq!(sched.pop_ready(base + Duration::from_secs(1)), None);
        assert!(!sched.take_due_frame(base + Duration::from_secs(1)));
    }
}
