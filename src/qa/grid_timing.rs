use std::time::{Duration, Instant};

use eframe::egui::{self, Rect};

const WHEEL_STEPS: usize = 24;
const STEP_INTERVAL: Duration = Duration::from_millis(16);
const SETTLE_INTERVAL: Duration = Duration::from_millis(64);

pub struct GridFrame {
    pub viewport: Rect,
    pub offset: f32,
    pub first_position: usize,
    pub full: bool,
    pub large_count: usize,
    pub cover_count: usize,
}

#[derive(Default)]
pub struct GridTiming {
    viewport: Option<Rect>,
    offset: f32,
    frames: Vec<Duration>,
    previous_frame: Option<Instant>,
    wheel_at: Option<Instant>,
    wheel_count: usize,
    full_since: Option<Instant>,
    finished: Option<Duration>,
    first_position: usize,
    max_large: usize,
    max_covers: usize,
}

impl GridTiming {
    pub fn input(&mut self, input: &mut egui::RawInput) {
        let now = Instant::now();
        if self.wheel_count >= WHEEL_STEPS
            || self.wheel_at.is_some_and(|at| now - at < STEP_INTERVAL)
        {
            return;
        }
        let Some(viewport) = self.viewport else {
            return;
        };

        self.wheel_count += 1;
        self.wheel_at = Some(now);
        if self.wheel_count == 1 {
            self.previous_frame = Some(now);
        }
        input
            .events
            .push(egui::Event::PointerMoved(viewport.center()));
        input.events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -360.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: egui::Modifiers::NONE,
        });
    }

    pub fn frame(&mut self, frame: GridFrame) -> bool {
        if self.finished.is_some() {
            return true;
        }
        self.max_large = self.max_large.max(frame.large_count);
        self.max_covers = self.max_covers.max(frame.cover_count);
        self.first_position = frame.first_position;
        if frame.full && self.viewport.is_none() {
            self.viewport = Some(frame.viewport);
        }
        let now = Instant::now();
        let moved = (frame.offset - self.offset).abs() > 0.01;
        self.offset = frame.offset;
        if let Some(previous) = self.previous_frame.replace(now)
            && (1..=WHEEL_STEPS).contains(&self.wheel_count)
        {
            self.frames.push(now - previous);
        }
        if self.wheel_count != WHEEL_STEPS || frame.first_position == 0 {
            return false;
        }
        if moved || !frame.full {
            self.full_since = None;
            return false;
        }
        let ready = *self.full_since.get_or_insert(now);
        if now - ready < SETTLE_INTERVAL {
            return false;
        }
        self.finished = self.wheel_at.map(|wheel| ready - wheel);
        true
    }

    pub fn report(&self) -> String {
        let mut frames = self.frames.clone();
        frames.sort_unstable();
        let p95 = frames
            .get((frames.len() * 95).div_ceil(100).saturating_sub(1))
            .copied()
            .unwrap_or_default();
        let settle = self.finished.map(|time| time.as_micros()).unwrap_or(0);
        format!(
            "scroll_wheel_steps={}\nscroll_frames={}\nscroll_p95_gap_us={}\nscroll_settle_us={}\nscroll_first_position={}\nscroll_large_thumbnails={}\nscroll_folder_covers={}\n",
            self.wheel_count,
            frames.len(),
            p95.as_micros(),
            settle,
            self.first_position,
            self.max_large,
            self.max_covers,
        )
    }
}
