//! Screen on or off, for work that should rest meanwhile: threads wait here
//! instead of looking again and again, and go on at once when it comes back.

use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

pub struct Gate {
    on: Mutex<bool>,
    cv: Condvar,
}

/// The screen
pub static SCREEN: Gate = Gate::new();

impl Gate {
    pub const fn new() -> Gate {
        Gate { on: Mutex::new(true), cv: Condvar::new() }
    }

    pub fn set(&self, on: bool) {
        *self.on.lock().unwrap_or_else(|e| e.into_inner()) = on;
        self.cv.notify_all();
    }

    pub fn is_on(&self) -> bool {
        *self.on.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Threads in `wait_on` look at their `stop` again
    pub fn poke(&self) {
        // with the lock: nobody is between looking at `stop` and falling asleep
        let _on = self.on.lock().unwrap_or_else(|e| e.into_inner());
        self.cv.notify_all();
    }

    /// Sleep, without waking in between, until it is on or `stop` says so
    pub fn wait_on(&self, stop: impl Fn() -> bool) {
        let mut on = self.on.lock().unwrap_or_else(|e| e.into_inner());
        while !*on && !stop() {
            on = self.cv.wait(on).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// Pause between two looks: `awake` while on, `off` while off, cut short
    /// when it comes on
    pub fn pause(&self, awake: Duration, off: Duration) {
        let mut on = self.on.lock().unwrap_or_else(|e| e.into_inner());
        if *on {
            drop(on);
            std::thread::sleep(awake);
            return;
        }
        let end = Instant::now() + off;
        while !*on {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            on = self.cv.wait_timeout(on, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::Arc;

    #[test]
    fn a_thread_rests_while_off_and_goes_on_after() {
        let g = Arc::new(Gate::new());
        let (n, stop) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicBool::new(false)));
        g.set(false);
        let t = {
            let (g, n, stop) = (g.clone(), n.clone(), stop.clone());
            std::thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    g.wait_on(|| stop.load(Ordering::SeqCst));
                    n.fetch_add(1, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(1));
                }
            })
        };
        std::thread::sleep(Duration::from_millis(80));
        assert_eq!(n.load(Ordering::SeqCst), 0, "worked while off");
        g.set(true);
        let end = Instant::now() + Duration::from_secs(5);
        while n.load(Ordering::SeqCst) < 3 {
            assert!(Instant::now() < end, "did not go on");
            std::thread::sleep(Duration::from_millis(1));
        }
        // stopped while off: it must not stay behind
        g.set(false);
        stop.store(true, Ordering::SeqCst);
        g.poke();
        t.join().unwrap();
    }

    #[test]
    fn a_long_pause_ends_when_it_comes_on() {
        let g = Arc::new(Gate::new());
        g.set(false);
        let t0 = Instant::now();
        g.pause(Duration::from_secs(60), Duration::from_millis(30));
        assert!(t0.elapsed() >= Duration::from_millis(30));
        let t = {
            let g = g.clone();
            std::thread::spawn(move || g.pause(Duration::from_secs(60), Duration::from_secs(60)))
        };
        std::thread::sleep(Duration::from_millis(50));
        g.set(true);
        t.join().unwrap();
        assert!(t0.elapsed() < Duration::from_secs(30));
    }
}
