//! Disposable, offline iOS Simulator fixture. No provider, account, IPC,
//! or desktop runtime. Product views and navigation remain in t3-mobile-view.
//! ABI contract and the lifetime of a returned frame: ios/T3Sim.h.
#![deny(unsafe_op_in_unsafe_fn)]

#[cfg(all(
    target_os = "ios",
    not(all(target_arch = "aarch64", target_env = "sim"))
))]
compile_error!("This fixture is for the arm64 iOS Simulator, not iOS hardware.");

mod paint;
mod screen;

use egui::{
    Event, Modifiers, PointerButton, Pos2, RawInput, Rect, SafeAreaInsets, ViewportId,
    epaint::MarginF32, pos2, vec2,
};
use std::{cell::RefCell, panic::catch_unwind};

/// Validated point measurements, not pixels. The C boundary has no inbound
/// pointers, strings, handles, or lengths controlled by UIKit.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Size {
    pub width: f32,
    pub height: f32,
    pub scale: f32,
    pub top: f32,
    pub left: f32,
    pub bottom: f32,
    pub right: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    pub rgba: *const u8,
    pub length: usize,
    pub width: u32,
    pub height: u32,
    pub scene: u32,
}

const BLANK: Frame = Frame {
    rgba: std::ptr::null(),
    length: 0,
    width: 0,
    height: 0,
    scene: 0,
};
const MAX_PIXELS: usize = 4 * 1024 * 1024;
const DRAW: u32 = 0;
const DOWN: u32 = 1;
const MOVE: u32 = 2;
const UP: u32 = 3;
const CANCEL: u32 = 4;

impl Size {
    fn pixels(self) -> Option<[usize; 2]> {
        if ![
            self.width,
            self.height,
            self.scale,
            self.top,
            self.left,
            self.bottom,
            self.right,
        ]
        .into_iter()
        .all(|n| n.is_finite() && (0.0..=2048.0).contains(&n))
            || !(1.0..=4.0).contains(&self.scale)
            || self.width - self.left - self.right < 200.
            || self.height - self.top - self.bottom < 240.
        {
            return None;
        }
        let w = (self.width * self.scale).ceil() as usize;
        let h = (self.height * self.scale).ceil() as usize;
        (w.checked_mul(h)? <= MAX_PIXELS).then_some([w, h])
    }

    fn raw(self, events: Vec<Event>) -> RawInput {
        let mut input = RawInput {
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                vec2(self.width, self.height),
            )),
            safe_area_insets: Some(SafeAreaInsets(MarginF32 {
                top: self.top,
                left: self.left,
                bottom: self.bottom,
                right: self.right,
            })),
            events,
            ..Default::default()
        };
        input
            .viewports
            .entry(ViewportId::ROOT)
            .or_default()
            .native_pixels_per_point = Some(self.scale);
        input
    }

    fn inside(self, point: Pos2) -> bool {
        (self.left..self.width - self.right).contains(&point.x)
            && (self.top..self.height - self.bottom).contains(&point.y)
    }
}

fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

#[derive(Default)]
struct Pointer {
    down: bool,
}

impl Pointer {
    fn encode(&mut self, size: Size, phase: u32, pos: Pos2) -> Vec<Event> {
        // Releasing outside, losing a touch or resizing under a held finger
        // cannot synthesize a successful tap on the new screen.
        if phase == CANCEL || (phase != DRAW && !size.inside(pos)) || (phase == DOWN && self.down) {
            if std::mem::take(&mut self.down) {
                let away = pos2(-10000., -10000.);
                return vec![
                    Event::PointerMoved(away),
                    button(away, false),
                    Event::PointerGone,
                ];
            }
            return vec![Event::PointerGone];
        }
        match phase {
            DOWN => {
                self.down = true;
                vec![Event::PointerMoved(pos), button(pos, true)]
            }
            MOVE if self.down => vec![Event::PointerMoved(pos)],
            UP if self.down => {
                self.down = false;
                vec![Event::PointerMoved(pos), button(pos, false)]
            }
            _ => vec![],
        }
    }
}

struct Simulator {
    screen: screen::Screen,
    canvas: paint::Canvas,
    pointer: Pointer,
    size: Option<Size>,
}

impl Simulator {
    fn new() -> Option<Self> {
        Some(Self {
            screen: screen::Screen::new()?,
            canvas: paint::Canvas::default(),
            pointer: Pointer::default(),
            size: None,
        })
    }

    fn frame(&mut self, size: Size, phase: u32, point: Pos2) -> Option<Frame> {
        let pixels = size.pixels()?;
        if phase > CANCEL || !point.is_finite() {
            return None;
        }
        if self.size != Some(size) {
            self.size = Some(size);
            let cancel = self.pointer.encode(size, CANCEL, Pos2::ZERO);
            let (out, _) = self.screen.run(size.raw(cancel))?;
            self.canvas.skip(out)?;
        }
        let events = self.pointer.encode(size, phase, point);
        let (mut out, changed) = self.screen.run(size.raw(events))?;
        // Navigation is committed at the end of Context::run. Render the new
        // screen, not the row which received the release. No persistent hover.
        if changed || phase == UP {
            self.canvas.skip(out)?;
            (out, _) = self.screen.run(size.raw(vec![Event::PointerGone]))?;
        }
        self.canvas
            .draw(self.screen.context(), out, pixels, self.screen.scene()?)
    }
}

thread_local! {
    static SIM:RefCell<Option<Simulator>>=const { RefCell::new(None) };
}

/// Release the current thread's single-window fixture, including its last frame.
/// SAFETY: This crate owns this prefixed external symbol; see ios/T3Sim.h.
#[unsafe(no_mangle)]
pub extern "C" fn t3_sim_reset() {
    let _ = SIM.try_with(|slot| {
        if let Ok(mut sim) = slot.try_borrow_mut() {
            *sim = None;
        }
    });
}

/// Render one frame. A UIKit caller must copy successful output before the next
/// call on the main thread. A bad input or rendering failure never returns stale pixels.
/// SAFETY: This crate owns this prefixed external symbol; see ios/T3Sim.h.
#[unsafe(no_mangle)]
pub extern "C" fn t3_sim_frame(size: Size, phase: u32, x: f32, y: f32) -> Frame {
    let frame = catch_unwind(|| {
        SIM.try_with(|slot| {
            let mut sim = slot.try_borrow_mut().ok()?;
            if sim.is_none() {
                *sim = Some(Simulator::new()?);
            }
            sim.as_mut()?.frame(size, phase, pos2(x, y))
        })
        .ok()
        .flatten()
    });
    match frame {
        Ok(Some(frame)) => frame,
        _ => {
            t3_sim_reset();
            BLANK
        }
    }
}

#[cfg(test)]
mod tests;
