//! The mascot's daily postcard on screen (see `postcards`): whether it has
//! one to hand over, and the open card.

use anyhow::Result;
use muelle_shell::log;
use windows::Win32::{
    Foundation::HWND,
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint},
};

use super::App;
use crate::{
    mascot::companion::Spot,
    moments,
    postcards::{
        Mailbox,
        window::{Event, Postcard},
    },
};

#[derive(Default)]
pub(super) struct State {
    /// Read the first time the mascot shows.
    mailbox: Option<Mailbox>,
    pub(super) shown: Option<Postcard>,
}

impl App {
    /// Whether the mascot carries an unopened card today.
    pub(super) fn postcard_waiting(&mut self) -> bool {
        self.postcards
            .mailbox
            .get_or_insert_with(Mailbox::load)
            .waiting(&moments::today())
    }

    /// The mascot hands its card over, from where it stands.
    pub(super) fn open_postcard(&mut self, spot: Spot, scale: f32) -> Result<()> {
        let today = moments::today();
        let Some(mailbox) = &mut self.postcards.mailbox else {
            return Ok(());
        };
        let card = mailbox.card(&today);
        // SAFETY: Reads the monitor at a point into a local structure.
        let screen = unsafe {
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let monitor = MonitorFromPoint(spot.at, MONITOR_DEFAULTTONEAREST);
            GetMonitorInfoW(monitor, &mut info).ok()?;
            info.rcMonitor
        };
        let shown = Postcard::open(
            &self.gfx,
            card,
            self.config.mascot_character,
            spot,
            screen,
            scale,
            super::companion::companion_motion(),
        )?;
        // Only once it is on screen: a card that failed comes again.
        mailbox.open(&today, card);
        if let Err(error) = mailbox.save() {
            log::line(&format!("guardar el buzón de postales: {error:#}"));
        }
        self.close_card_popups();
        self.popup_screen = None;
        self.postcards.shown = Some(shown);
        self.suspend_companion();
        Ok(())
    }

    pub(super) fn close_postcard(&mut self) {
        if self.postcards.shown.take().is_some() {
            self.queue_weather_graphics_trim();
        }
    }

    pub(super) fn handle_postcard_event(&mut self, hwnd: HWND, event: Event) -> Result<()> {
        let Some(shown) = &mut self.postcards.shown else {
            return Ok(());
        };
        if shown.hwnd() == hwnd && shown.handle(&self.gfx, event)? {
            self.close_postcard();
            self.sync_companion();
        }
        Ok(())
    }
}
