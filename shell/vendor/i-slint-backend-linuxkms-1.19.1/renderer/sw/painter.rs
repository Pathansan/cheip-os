// Copyright © SixtyFPS GmbH <info@slint.dev>
// SPDX-License-Identifier: GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0

//! Cheip OS: draws recorded frames on the processor's other cores
//!
//! The interface thread records a frame and hands it over; the threads here share its lines
//! among them and send it to the screen, while the interface thread prepares the next one.
//! Only one frame is drawn at a time, in the order they were recorded.

use i_slint_renderer_software::RecordedFrame;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Instant;

/// How many lines a thread takes at a time. All that is drawn over each other in this few
/// lines (70 KB on a screen 1080 pixels wide) stays in the processor's cache.
const STRIP_LINES: usize = 16;

/// Draws lines of a frame into the bytes that hold them:
/// the frame, the number of the first line, its bytes and the following ones', the pitch
pub type DrawLines = fn(&RecordedFrame, usize, &mut [u8], usize);

/// The buffer a frame is drawn into
pub struct Target {
    pixels: NonNull<u8>,
    pitch: usize,
    draw_lines: DrawLines,
}

// Safety: plain memory, not bound to a thread. `Target::new` leaves it to the painter alone,
// and `Job::draw_strips` gives each thread lines of its own.
unsafe impl Send for Target {}
unsafe impl Sync for Target {}

impl Target {
    /// # Safety
    ///
    /// `pixels` has to be valid for all the lines of the frames drawn into it, `pitch` bytes
    /// each, and nobody else may use them until [`Painter::wait`] returns.
    pub unsafe fn new(pixels: NonNull<u8>, pitch: usize, draw_lines: DrawLines) -> Self {
        Self { pixels, pitch, draw_lines }
    }
}

struct Job {
    frame: RecordedFrame,
    target: Target,
    first_line: usize,
    end_line: usize,
    strips: usize,
    /// The next strip nobody draws yet
    next: AtomicUsize,
    /// How many are not finished
    left: AtomicUsize,
    /// How long all the threads together were drawing, in microseconds
    busy: AtomicU64,
    done: Box<dyn Fn(u64) + Send + Sync>,
}

impl Job {
    fn new(frame: RecordedFrame, target: Target, done: Box<dyn Fn(u64) + Send + Sync>) -> Self {
        let first_line = frame.region().bounding_box_origin().y.max(0) as usize;
        let end_line = first_line + frame.region().bounding_box_size().height as usize;
        let strips = (end_line - first_line).div_ceil(STRIP_LINES);
        Self {
            frame,
            target,
            first_line,
            end_line,
            strips,
            next: AtomicUsize::new(0),
            left: AtomicUsize::new(strips),
            busy: AtomicU64::new(0),
            done,
        }
    }

    fn has_strips(&self) -> bool {
        self.next.load(Ordering::Relaxed) < self.strips
    }

    /// Draws strips until there are none left to take.
    /// Returns true to the thread that finished the last one of the frame.
    fn draw_strips(&self) -> bool {
        let start = Instant::now();
        let mut finished = 0;
        loop {
            let strip = self.next.fetch_add(1, Ordering::Relaxed);
            if strip >= self.strips {
                break;
            }
            let first = self.first_line + strip * STRIP_LINES;
            let lines = STRIP_LINES.min(self.end_line - first);
            let pitch = self.target.pitch;
            // Safety: inside the buffer (see `Target::new`), and only this thread got this strip
            let bytes = unsafe {
                std::slice::from_raw_parts_mut(
                    self.target.pixels.as_ptr().add(first * pitch),
                    lines * pitch,
                )
            };
            // A strip that can't be drawn must not stop the interface, which waits for it
            let drawn = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                (self.target.draw_lines)(&self.frame, first, bytes, pitch)
            }));
            if drawn.is_err() {
                eprintln!("Software renderer: lines {first} to {} not drawn", first + lines);
            }
            finished += 1;
        }
        self.busy.fetch_add(start.elapsed().as_micros() as u64, Ordering::Relaxed);
        finished > 0 && self.left.fetch_sub(finished, Ordering::AcqRel) == finished
    }
}

#[derive(Default)]
struct Shared {
    /// The frame being drawn
    job: Mutex<Option<Arc<Job>>>,
    new_job: Condvar,
    job_done: Condvar,
    quit: AtomicBool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Option<Arc<Job>>> {
        self.job.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Draws a part of `job`, and whoever draws the last one also finishes it
    fn help(&self, job: &Job) {
        if job.draw_strips() {
            (job.done)(job.busy.load(Ordering::Relaxed));
            *self.lock() = None;
            self.job_done.notify_all();
        }
    }

    fn run(&self) {
        let mut job = self.lock();
        while !self.quit.load(Ordering::Relaxed) {
            match job.clone().filter(|j| j.has_strips()) {
                Some(current) => {
                    drop(job);
                    self.help(&current);
                    drop(current);
                    job = self.lock();
                }
                None => job = self.new_job.wait(job).unwrap_or_else(|e| e.into_inner()),
            }
        }
    }
}

pub struct Painter {
    shared: Arc<Shared>,
    threads: Vec<std::thread::JoinHandle<()>>,
}

impl Painter {
    /// One thread for each core besides the interface's own; `CHEIP_DRAW_THREADS` picks
    /// another number. None with a single core, or with 0: then the interface thread draws.
    pub fn from_environment() -> Option<Self> {
        let threads = std::env::var("CHEIP_DRAW_THREADS").ok().and_then(|v| v.parse().ok());
        Self::new(threads.unwrap_or_else(|| {
            std::thread::available_parallelism().map_or(0, |cores| (cores.get() - 1).min(6))
        }))
    }

    pub fn new(threads: usize) -> Option<Self> {
        let shared = Arc::new(Shared::default());
        let threads: Vec<_> = (0..threads)
            .filter_map(|i| {
                let shared = shared.clone();
                std::thread::Builder::new()
                    .name(format!("paint-{i}"))
                    .stack_size(512 * 1024)
                    .spawn(move || shared.run())
                    .ok()
            })
            .collect();
        (!threads.is_empty()).then_some(Self { shared, threads })
    }

    pub fn threads(&self) -> usize {
        self.threads.len()
    }

    /// Starts drawing `frame` once the one before is finished. The thread that draws the last
    /// lines calls `done` with the time all of them spent, in microseconds.
    pub fn draw(
        &self,
        frame: RecordedFrame,
        target: Target,
        done: impl Fn(u64) + Send + Sync + 'static,
    ) {
        self.wait();
        let job = Job::new(frame, target, Box::new(done));
        let threads = job.strips.min(self.threads.len());
        if threads == 0 {
            return;
        }
        *self.shared.lock() = Some(Arc::new(job));
        (0..threads).for_each(|_| self.shared.new_job.notify_one());
    }

    /// Returns when nothing is being drawn any more. Draws along until then.
    pub fn wait(&self) {
        let mut job = self.shared.lock();
        while let Some(current) = job.clone() {
            if current.has_strips() {
                drop(job);
                self.shared.help(&current);
                job = self.shared.lock();
            } else {
                job = self.shared.job_done.wait(job).unwrap_or_else(|e| e.into_inner());
            }
        }
    }
}

impl Drop for Painter {
    fn drop(&mut self) {
        self.wait();
        {
            let _job = self.shared.lock();
            self.shared.quit.store(true, Ordering::Relaxed);
        }
        self.shared.new_job.notify_all();
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}
