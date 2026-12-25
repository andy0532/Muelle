//! The open postcard: the envelope comes up from the mascot, opens, and the
//! card rises out of it. A click turns it over; a click beside it, Escape or
//! using another window closes it.
//!
//! The compositor plays the whole opening from one set of keyframes. The only
//! timer turns the card over once, so that its message is not missed.

use std::time::{Duration, Instant};

use anyhow::Result;
use muelle_config::MascotCharacter;
use muelle_shell::icons::IconImage;
use windows::{
    Foundation::TimeSpan,
    UI::Composition::{
        AnimationDelayBehavior, CompositionBitmapInterpolationMode, CompositionStretch,
        ContainerVisual, Desktop::DesktopWindowTarget, Visual,
    },
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
        System::WinRT::Composition::ICompositorDesktopInterop,
        UI::WindowsAndMessaging::{
            DefWindowProcW, DestroyWindow, HWND_TOPMOST, KillTimer, MA_NOACTIVATE, PostMessageW,
            SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SetTimer, SetWindowPos, ShowWindow, WM_ACTIVATE,
            WM_APP, WM_CLOSE, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_TIMER,
        },
    },
    core::{HSTRING, Interface, h, w},
};
use windows_numerics::{Vector2, Vector3};

use super::{Card, decode};
use crate::{
    dock_media::popup::create_window,
    gfx::{Gfx, Ink, LabelBrush},
    mascot::{
        self,
        companion::{Spot, Toward},
    },
    menubar::{keyboard::MusicKeyboard, short_date},
    weather::close_tree,
};

/// Sizes in cells, the squares the pixel art is made of.
pub const SCENE: (u32, u32) = (112, 84);
const CARD: (f32, f32) = (120.0, 92.0);
const ENVELOPE: (f32, f32) = (128.0, 97.0);
const FLAP: f32 = 52.0;
/// The window: the envelope at the bottom, and room for the card over it.
const CANVAS: (f32, f32) = (132.0, 193.0);
const ENVELOPE_TOP: f32 = CANVAS.1 - ENVELOPE.1 - 1.0;
/// Where the card ends up, once the envelope is gone.
const CARD_TOP: f32 = CANVAS.1 - CARD.1 - 12.0;
/// A cell, in logical pixels.
const CELL: f32 = 3.0;

/// The opening, in milliseconds.
const GROW: (u64, u64) = (0, 420);
const UNSEAL: (u64, u64) = (640, 160);
const UNFOLD: (u64, u64) = (800, 180);
const LINING: (u64, u64) = (980, 180);
const RISE: (u64, u64) = (1160, 480);
const LEAVE: (u64, u64) = (1640, 320);
const SETTLE: (u64, u64) = (1700, 420);
const READY: u64 = 2120;
/// Long enough to look at the picture before its message.
const TURN_AFTER: u64 = 2400;
const TURN: u64 = 360;

const TURN_TIMER: usize = 1;
const FOCUS_LOST: u32 = WM_APP + 1;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    Click(f32, f32),
    /// Time to show the message, unless it was turned already.
    Turn,
    FocusLost,
    Close,
}

pub struct Postcard {
    hwnd: HWND,
    target: DesktopWindowTarget,
    front: ContainerVisual,
    back: ContainerVisual,
    /// The card at rest, in the window.
    card: RECT,
    ready: Instant,
    /// Whether it shows its back.
    turned: bool,
    keyboard: Option<MusicKeyboard>,
}

/// The whole pixels of a cell: the art stays crisp, and the window fits in
/// `room` pixels of height.
fn cell(scale: f32, room: f32) -> f32 {
    (CELL * scale)
        .round()
        .min((room / CANVAS.1).floor())
        .max(1.0)
}

/// The window's corner: next to `from`, on the side the card opens to, and
/// inside `screen`.
fn place(from: Spot, size: (i32, i32), screen: RECT) -> (i32, i32) {
    let fit = |at: i32, low: i32, high: i32| at.min(high).max(low);
    let (x, y) = (from.at.x, from.at.y);
    let (left, top) = match from.toward {
        Toward::Up => (x - size.0 / 2, y - size.1),
        Toward::Down => (x - size.0 / 2, y),
        Toward::Right => (x, y - size.1 / 2),
        Toward::Left => (x - size.0, y - size.1 / 2),
    };
    (
        fit(left, screen.left, screen.right - size.0),
        fit(top, screen.top, screen.bottom - size.1),
    )
}

impl Postcard {
    /// `from` is where the mascot stands, and `motion` whether to play the
    /// opening.
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        gfx: &Gfx,
        card: Card,
        character: MascotCharacter,
        from: Spot,
        screen: RECT,
        scale: f32,
        motion: bool,
    ) -> Result<Self> {
        let cell = cell(scale, (screen.bottom - screen.top) as f32 * 0.8);
        let size = (CANVAS.0 * cell, CANVAS.1 * cell);
        let (left, top) = place(from, (size.0 as i32, size.1 as i32), screen);
        let hwnd = create_window(w!("MuellePostcard"), w!("Muelle"), Some(procedure))?;
        let build = || -> Result<Self> {
            // SAFETY: Our own live window; the position is only a move.
            let target = unsafe {
                SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    left,
                    top,
                    size.0 as i32,
                    size.1 as i32,
                    SWP_NOACTIVATE,
                )?;
                gfx.compositor
                    .cast::<ICompositorDesktopInterop>()?
                    .CreateDesktopWindowTarget(hwnd, true)?
            };
            let art = Art { gfx, cell };
            let root = gfx.compositor.CreateContainerVisual()?;
            root.SetSize(Vector2::new(size.0, size.1))?;
            let front = art.front(card, character)?;
            let back = art.back(card, character)?;
            art.show(&back, false)?;
            let paper = art.layer(CARD, (CANVAS.0 - CARD.0) / 2.0, CARD_TOP)?;
            paper.Children()?.InsertAtTop(&front)?;
            paper.Children()?.InsertAtTop(&back)?;
            if motion {
                let mouth = Vector2::new((from.at.x - left) as f32, (from.at.y - top) as f32);
                art.play_opening(&root, &paper, mouth)?;
            } else {
                root.Children()?.InsertAtTop(&paper)?;
            }
            target.SetRoot(&root)?;
            let x = left_of_card() * cell;
            Ok(Self {
                hwnd,
                target,
                front,
                back,
                card: RECT {
                    left: x as i32,
                    top: (CARD_TOP * cell) as i32,
                    right: (x + CARD.0 * cell) as i32,
                    bottom: ((CARD_TOP + CARD.1) * cell) as i32,
                },
                ready: Instant::now() + Duration::from_millis(if motion { READY } else { 0 }),
                turned: false,
                keyboard: None,
            })
        };
        let mut shown = build().inspect_err(|_| {
            // SAFETY: Our own window, which nothing owns yet.
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        })?;
        let wait = TURN_AFTER + if motion { READY } else { 0 };
        // SAFETY: Our own live window, and a timer on it that ends with it.
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            SetTimer(Some(hwnd), TURN_TIMER, wait as u32, None);
        }
        shown.keyboard = MusicKeyboard::acquire(hwnd);
        Ok(shown)
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// Returns whether it closes.
    pub fn handle(&mut self, gfx: &Gfx, event: Event) -> Result<bool> {
        match event {
            Event::Close => return Ok(true),
            Event::FocusLost => {
                return Ok(self.keyboard.as_ref().is_some_and(|kb| !kb.owns_focus()));
            }
            Event::Turn => {
                if !self.turned {
                    self.turn(gfx)?;
                }
            }
            // The envelope is still opening.
            Event::Click(..) if Instant::now() < self.ready => {}
            Event::Click(x, y) => {
                let (x, y) = (x as i32, y as i32);
                let card = self.card;
                if x < card.left || x >= card.right || y < card.top || y >= card.bottom {
                    return Ok(true);
                }
                self.turn(gfx)?;
            }
        }
        Ok(false)
    }

    fn turn(&mut self, gfx: &Gfx) -> Result<()> {
        // SAFETY: Our own window's timer: it is turned by now.
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TURN_TIMER);
        }
        self.turned = !self.turned;
        let (hides, shows) = if self.turned {
            (&self.front, &self.back)
        } else {
            (&self.back, &self.front)
        };
        let whole = Vector3::new(1.0, 1.0, 1.0);
        let edge = Vector3::new(0.0, 1.0, 1.0);
        let art = Art { gfx, cell: 1.0 };
        art.scale(hides, (0, TURN / 2), whole, edge)?;
        art.scale(shows, (TURN / 2, TURN / 2), edge, whole)
    }
}

impl Drop for Postcard {
    fn drop(&mut self) {
        // Hands the focus back while the window still has it.
        self.keyboard = None;
        let root = self
            .target
            .Root()
            .and_then(|root| root.cast::<ContainerVisual>());
        let _ = self.target.SetRoot(None::<&Visual>);
        let _ = self.target.Close();
        if let Ok(root) = root {
            close_tree(&root);
        }
        // SAFETY: Our own window, on its thread; its timer goes with it.
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

/// Korean breaks lines at its spaces, not between any two syllables as
/// DirectWrite does: a word joiner holds each word together.
fn whole_words(text: &str) -> String {
    let hangul = |c: char| matches!(c, '\u{ac00}'..='\u{d7a3}');
    let mut whole = String::with_capacity(text.len());
    let mut last = ' ';
    for c in text.chars() {
        if (hangul(last) && !c.is_whitespace()) || (hangul(c) && !last.is_whitespace()) {
            whole.push('\u{2060}');
        }
        whole.push(c);
        last = c;
    }
    whole
}

fn left_of_card() -> f32 {
    (CANVAS.0 - CARD.0) / 2.0
}

fn span((_, length): (u64, u64)) -> TimeSpan {
    ticks(length)
}

fn ticks(ms: u64) -> TimeSpan {
    TimeSpan {
        Duration: ms as i64 * 10_000,
    }
}

/// Draws the pieces, `cell` pixels a cell.
struct Art<'a> {
    gfx: &'a Gfx,
    cell: f32,
}

macro_rules! paper {
    ($file:literal) => {
        &decode(include_bytes!(concat!(
            "../../../../assets/postcards/",
            $file,
            ".png"
        )))?
    };
}

impl Art<'_> {
    /// An empty layer, sized and placed in cells, that turns on its middle.
    fn layer(&self, size: (f32, f32), x: f32, y: f32) -> Result<ContainerVisual> {
        let layer = self.gfx.compositor.CreateContainerVisual()?;
        let size = Vector2::new(size.0 * self.cell, size.1 * self.cell);
        layer.SetSize(size)?;
        layer.SetCenterPoint(Vector3::new(size.X / 2.0, size.Y / 2.0, 0.0))?;
        layer.SetOffset(Vector3::new(x * self.cell, y * self.cell, 0.0))?;
        Ok(layer)
    }

    /// `image`, a pixel of it a cell, at a place in cells of `layer`.
    fn picture(
        &self,
        layer: &ContainerVisual,
        image: &IconImage,
        x: f32,
        y: f32,
    ) -> Result<ContainerVisual> {
        let compositor = &self.gfx.compositor;
        let brush = compositor.CreateSurfaceBrushWithSurface(&self.gfx.image_surface(image)?)?;
        brush.SetStretch(CompositionStretch::Fill)?;
        brush.SetBitmapInterpolationMode(CompositionBitmapInterpolationMode::NearestNeighbor)?;
        let sprite = compositor.CreateSpriteVisual()?;
        sprite.SetBrush(&brush)?;
        sprite.SetSize(Vector2::new(
            image.width as f32 * self.cell,
            image.height as f32 * self.cell,
        ))?;
        sprite.SetOffset(Vector3::new(x * self.cell, y * self.cell, 0.0))?;
        layer.Children()?.InsertAtTop(&sprite)?;
        Ok(sprite.cast()?)
    }

    /// `text` in a box given in cells, with the largest letters that fit.
    fn text(
        &self,
        layer: &ContainerVisual,
        text: &str,
        (x, y, width, height): (f32, f32, f32, f32),
        largest: f32,
        opacity: f32,
    ) -> Result<()> {
        // Sizes in cells, as everything here.
        let fonts: Vec<f32> = (0..5)
            .map(|step| (largest - step as f32 * 0.55) * self.cell)
            .collect();
        let LabelBrush {
            brush,
            width,
            height,
        } = self.gfx.paragraph_brush(
            &whole_words(text),
            (width * self.cell, height * self.cell),
            &fonts,
            Ink::Dark,
        )?;
        let sprite = self.gfx.compositor.CreateSpriteVisual()?;
        sprite.SetBrush(&brush)?;
        sprite.SetSize(Vector2::new(width, height))?;
        sprite.SetOffset(Vector3::new(x * self.cell, y * self.cell, 0.0))?;
        sprite.SetOpacity(opacity)?;
        layer.Children()?.InsertAtTop(&sprite)?;
        Ok(())
    }

    fn front(&self, card: Card, character: MascotCharacter) -> Result<ContainerVisual> {
        let layer = self.layer(CARD, 0.0, 0.0)?;
        self.picture(&layer, paper!("card-front"), 0.0, 0.0)?;
        let border = (CARD.0 - SCENE.0 as f32) / 2.0;
        self.picture(&layer, &card.scene.image()?, border, border)?;
        let traveller = mascot::portrait(character);
        self.picture(
            &layer,
            &traveller,
            ((CARD.0 - traveller.width as f32) / 2.0).round(),
            CARD.1 - 6.0 - traveller.height as f32,
        )?;
        Ok(layer)
    }

    fn back(&self, card: Card, character: MascotCharacter) -> Result<ContainerVisual> {
        let layer = self.layer(CARD, 0.0, 0.0)?;
        self.picture(&layer, paper!("card-back"), 0.0, 0.0)?;
        // Standing on the grass of the stamp.
        let face = mascot::portrait(character);
        self.picture(
            &layer,
            &face,
            (97.0 - face.width as f32 / 2.0).round(),
            41.0 - face.height as f32,
        )?;
        let (title, message) = card.text();
        self.text(&layer, &short_date(), (57.0, 15.0, 17.0, 18.0), 5.0, 0.7)?;
        self.text(&layer, title, (4.0, 7.0, 31.0, 34.0), 5.6, 1.0)?;
        self.text(&layer, message, (7.0, 46.0, 106.0, 25.0), 6.2, 0.95)?;
        self.text(
            &layer,
            card.note(character),
            (7.0, 73.0, 106.0, 15.0),
            4.8,
            0.65,
        )?;
        Ok(layer)
    }

    fn show(&self, side: &ContainerVisual, shown: bool) -> Result<()> {
        side.SetScale(Vector3::new(if shown { 1.0 } else { 0.0 }, 1.0, 1.0))?;
        Ok(())
    }

    /// Everything around `card`, which ends alone in `root`. `mouth` is where
    /// the mascot holds the envelope, in the window.
    fn play_opening(
        &self,
        root: &ContainerVisual,
        card: &ContainerVisual,
        mouth: Vector2,
    ) -> Result<()> {
        let x = (CANVAS.0 - ENVELOPE.0) / 2.0;
        let behind = self.layer(ENVELOPE, x, ENVELOPE_TOP)?;
        let ahead = self.layer(ENVELOPE, x, ENVELOPE_TOP)?;
        self.picture(&behind, paper!("envelope-back"), 0.0, 0.0)?;
        let lining = self.picture(&behind, paper!("flap-open"), 0.0, -FLAP)?;
        self.picture(&ahead, paper!("envelope-front"), 0.0, 0.0)?;
        let flap = self.picture(&ahead, paper!("flap-closed"), 0.0, 0.0)?;
        let seal = self.picture(&ahead, paper!("seal"), 50.5, 36.0)?;
        let layers = root.Children()?;
        layers.InsertAtTop(&behind)?;
        layers.InsertAtTop(card)?;
        layers.InsertAtTop(&ahead)?;

        let whole = Vector3::new(1.0, 1.0, 1.0);
        let folded = Vector3::new(1.0, 0.0, 1.0);
        // The envelope grows out of the mascot's hands.
        root.SetCenterPoint(Vector3::new(mouth.X, mouth.Y, 0.0))?;
        self.scale(root, GROW, Vector3::new(0.1, 0.1, 1.0), whole)?;
        // The flap turns on the envelope's edge, and its lining follows.
        self.fade(&seal, UNSEAL)?;
        self.scale(&flap, UNFOLD, whole, folded)?;
        lining.SetCenterPoint(Vector3::new(0.0, FLAP * self.cell, 0.0))?;
        self.scale(&lining, LINING, folded, whole)?;
        // The card, held inside, goes up and then takes the envelope's place.
        let at = |y: f32| Vector3::new(left_of_card() * self.cell, y * self.cell, 0.0);
        let inside = at(ENVELOPE_TOP + (ENVELOPE.1 - CARD.1) / 2.0);
        let out = at(1.0);
        self.slide(card, &[(RISE, inside, out), (SETTLE, out, at(CARD_TOP))])?;
        self.fade(&behind, LEAVE)?;
        self.fade(&ahead, LEAVE)
    }

    fn scale(
        &self,
        visual: &ContainerVisual,
        time: (u64, u64),
        from: Vector3,
        to: Vector3,
    ) -> Result<()> {
        let animation = self.gfx.compositor.CreateVector3KeyFrameAnimation()?;
        animation.InsertKeyFrame(0.0, from)?;
        animation.InsertKeyFrameWithEasingFunction(1.0, to, &self.ease()?)?;
        animation.SetDuration(span(time))?;
        animation.SetDelayTime(ticks(time.0))?;
        animation.SetDelayBehavior(AnimationDelayBehavior::SetInitialValueBeforeDelay)?;
        visual.StartAnimation(&HSTRING::from("Scale"), &animation)?;
        Ok(())
    }

    fn fade(&self, visual: &ContainerVisual, time: (u64, u64)) -> Result<()> {
        let animation = self.gfx.compositor.CreateScalarKeyFrameAnimation()?;
        animation.InsertKeyFrame(0.0, 1.0)?;
        animation.InsertKeyFrame(1.0, 0.0)?;
        animation.SetDuration(span(time))?;
        animation.SetDelayTime(ticks(time.0))?;
        visual.StartAnimation(h!("Opacity"), &animation)?;
        Ok(())
    }

    /// Goes through `legs` in one animation, waiting between them.
    fn slide(
        &self,
        visual: &ContainerVisual,
        legs: &[((u64, u64), Vector3, Vector3)],
    ) -> Result<()> {
        let animation = self.gfx.compositor.CreateVector3KeyFrameAnimation()?;
        let end = legs.last().map_or(1, |((at, length), ..)| at + length);
        let ease = self.ease()?;
        for &((start, length), from, to) in legs {
            let at = |ms: u64| ms as f32 / end as f32;
            animation.InsertKeyFrame(at(start), from)?;
            animation.InsertKeyFrameWithEasingFunction(at(start + length), to, &ease)?;
        }
        if let Some((_, from, _)) = legs.first() {
            animation.InsertKeyFrame(0.0, *from)?;
        }
        animation.SetDuration(ticks(end))?;
        visual.StartAnimation(h!("Offset"), &animation)?;
        Ok(())
    }

    fn ease(&self) -> Result<windows::UI::Composition::CubicBezierEasingFunction> {
        Ok(self
            .gfx
            .compositor
            .CreateCubicBezierEasingFunction(Vector2::new(0.3, 0.0), Vector2::new(0.2, 1.0))?)
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let event = match msg {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => return LRESULT(1),
        WM_CLOSE => Event::Close,
        // As the shelf: look again once the focus has settled.
        WM_ACTIVATE if w.0 & 0xffff == 0 => {
            // SAFETY: Posting to our own window.
            unsafe {
                let _ = PostMessageW(Some(hwnd), FOCUS_LOST, WPARAM(0), LPARAM(0));
            }
            return LRESULT(0);
        }
        FOCUS_LOST => Event::FocusLost,
        // Escape.
        WM_KEYDOWN if w.0 == 0x1b => Event::Close,
        WM_TIMER if w.0 == TURN_TIMER => Event::Turn,
        WM_LBUTTONUP => Event::Click(f32::from(l.0 as i16), f32::from((l.0 >> 16) as i16)),
        // SAFETY: Standard forwarding of unhandled messages.
        _ => return unsafe { DefWindowProcW(hwnd, msg, w, l) },
    };
    crate::app::postcard_event(hwnd, event);
    LRESULT(0)
}

#[cfg(test)]
#[path = "window/tests.rs"]
mod tests;
