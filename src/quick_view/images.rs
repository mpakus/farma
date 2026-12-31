use crate::i18n;
use std::collections::HashMap;
use std::env;
use std::io::{self, Write};
use std::sync::Arc;

use crossterm::SynchronizedUpdate;
use image::{ImageBuffer, Rgb, imageops};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::preview::Thumbnail;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Zoom(u8);

impl Zoom {
    pub(crate) fn increase(&mut self) {
        self.0 = (self.0 + 1).min(3);
    }

    pub(crate) fn decrease(&mut self) {
        self.0 = self.0.saturating_sub(1);
    }

    pub(crate) fn fit(&mut self) {
        self.0 = 0;
    }

    pub(crate) fn label(self) -> &'static str {
        [i18n::tr("Fit"), "2×", "4×", "8×"][usize::from(self.0)]
    }
}

pub(crate) fn native_enabled() -> bool {
    if env::var_os("NO_COLOR").is_some_and(|s| !s.is_empty()) {
        return false;
    }
    let term = env::var("TERM").unwrap_or_default();
    if term == "dumb" {
        return false;
    }
    match env::var("FARMA_GRAPHICS").as_deref() {
        Ok("kitty") => return true,
        Ok("auto" | "tgk") | Err(_) => {}
        _ => return false,
    }
    if ["SSH_TTY", "SSH_CONNECTION", "SSH_CLIENT", "TMUX", "STY"]
        .iter()
        .any(|key| env::var_os(key).is_some())
        || term.starts_with("tmux")
        || term.starts_with("screen")
    {
        return false;
    }
    matches!(term.as_str(), "xterm-kitty" | "xterm-ghostty")
        || match env::var("TERM_PROGRAM").as_deref() {
            Ok("WezTerm" | "ghostty") => true,
            Ok("iTerm.app") => env::var("TERM_PROGRAM_VERSION").is_ok_and(|v| {
                let mut parts = v.split('.').map(str::parse::<u16>);
                matches!(
                    (parts.next(), parts.next()),
                    (Some(Ok(3)), Some(Ok(6..))) | (Some(Ok(4..)), _)
                )
            }),
            _ => false,
        }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Placement {
    screen: Rect,
    left: u32,
    top: u32,
    width: u32,
    height: u32,
}

impl Placement {
    fn new(area: Rect, image: &Thumbnail, zoom: Zoom, cell: (u16, u16)) -> Option<Self> {
        if area.is_empty() || image.width == 0 || image.height == 0 {
            return None;
        }
        let (cw, ch) = (u64::from(cell.0), u64::from(cell.1));
        let (vw, vh) = (u64::from(area.width) * cw, u64::from(area.height) * ch);
        let (w, h) = (u64::from(image.width), u64::from(image.height));
        let scaled_w = vw.min(vh * w / h).max(1) << zoom.0;
        let scaled_h = vh.min(vw * h / w).max(1) << zoom.0;
        let width = u32::try_from((w * vw / scaled_w).clamp(1, w)).expect("bounded image");
        let height = u32::try_from((h * vh / scaled_h).clamp(1, h)).expect("bounded image");
        let cols = u16::try_from(scaled_w.min(vw).div_ceil(cw)).expect("bounded viewport");
        let rows = u16::try_from(scaled_h.min(vh).div_ceil(ch)).expect("bounded viewport");
        Some(Self {
            screen: Rect::new(
                area.x + (area.width - cols) / 2,
                area.y + (area.height - rows) / 2,
                cols,
                rows,
            ),
            left: (image.width - width) / 2,
            top: (image.height - height) / 2,
            width,
            height,
        })
    }
}

struct Cells {
    rgb: Arc<[u8]>,
    placement: Placement,
    color: bool,
    paragraph: Paragraph<'static>,
}

impl Cells {
    fn new(image: &Thumbnail, placement: Placement, color: bool) -> Self {
        let buffer = ImageBuffer::<Rgb<u8>, _>::from_raw(image.width, image.height, &*image.rgb)
            .expect("thumbnail dimensions match the RGB buffer");
        let crop = imageops::crop_imm(
            &buffer,
            placement.left,
            placement.top,
            placement.width,
            placement.height,
        );
        let columns = u32::from(placement.screen.width);
        let height = u32::from(placement.screen.height) * 2;
        let scaled = imageops::thumbnail(&*crop, columns, height);
        let mut lines = Vec::with_capacity(usize::from(placement.screen.height));
        for y in (0..height).step_by(2) {
            let mut spans = Vec::with_capacity(usize::from(placement.screen.width));
            for x in 0..columns {
                let [r, g, b] = scaled.get_pixel(x, y).0;
                if color {
                    let [r2, g2, b2] = scaled.get_pixel(x, y + 1).0;
                    spans.push(Span::styled(
                        "▀",
                        Style::default()
                            .fg(Color::Rgb(r, g, b))
                            .bg(Color::Rgb(r2, g2, b2)),
                    ));
                } else {
                    let luminance =
                        (usize::from(r) * 54 + usize::from(g) * 183 + usize::from(b) * 19) >> 8;
                    let shades = b".:-=+*#%@";
                    spans.push(Span::raw(
                        char::from(shades[luminance * (shades.len() - 1) / 255]).to_string(),
                    ));
                }
            }
            lines.push(Line::from(spans));
        }
        Self {
            rgb: Arc::clone(&image.rgb),
            placement,
            color,
            paragraph: Paragraph::new(lines),
        }
    }
}

type NativeImage = (Arc<str>, Placement);

/// Quick View and both thumbnail grids share one terminal image namespace.
pub(crate) struct Graphics {
    slots: HashMap<Rect, Slot>,
    pub(crate) player: crate::preview::tgk::Player,
    pub(crate) prefer_quick_view: bool,
    pub(crate) play_key: String,
    next_id: u32,
    color: bool,
    native: bool,
}

impl Graphics {
    pub(crate) fn new() -> Self {
        Self {
            slots: HashMap::new(),
            player: crate::preview::tgk::Player::default(),
            prefer_quick_view: false,
            play_key: String::new(),
            next_id: 0xF000_0000 | std::process::id(),
            color: env::var_os("NO_COLOR").is_none_or(|value| value.is_empty())
                && env::var_os("TERM").is_none_or(|term| term != "dumb"),
            native: false,
        }
    }

    pub(crate) fn begin_frame(&mut self, unobstructed: bool) {
        self.native = unobstructed;
        for slot in self.slots.values_mut() {
            slot.begin_frame();
        }
    }

    pub(crate) fn focus(&mut self, image: &Thumbnail, enlarged: bool, seconds: f64) {
        if self.native
            && let Some(source) = &image.media
        {
            self.player.focus(source, enlarged, seconds);
        }
    }

    pub(crate) fn hint(&self) -> Option<String> {
        self.player.hint(&self.play_key)
    }

    pub(crate) fn draw(
        &mut self,
        frame: &mut Frame<'_>,
        image: &Thumbnail,
        area: Rect,
        zoom: Zoom,
    ) {
        let slot = self.slots.entry(area).or_insert_with(|| {
            let id = self.next_id;
            // Reserve a pair of IDs so the next frame can upload off screen.
            self.next_id = self.next_id.wrapping_add(2);
            Slot::new(id)
        });
        let current = self.player.frame_for(image).unwrap_or(image);
        slot.draw(frame, current, area, zoom, self.color, self.native);
    }

    pub(crate) fn finish_frame(&mut self) -> io::Result<()> {
        self.player.finish();
        let mut out = io::stdout().lock();
        for slot in self.slots.values_mut() {
            slot.finish_frame(&mut out)?;
        }
        self.slots
            .retain(|_, slot| slot.used_cells || slot.shown.is_some());
        Ok(())
    }

    pub(crate) fn clear(&mut self) -> io::Result<()> {
        self.begin_frame(false);
        self.finish_frame()
    }
}

struct Slot {
    cells: Option<Cells>,
    used_cells: bool,
    wanted: Option<NativeImage>,
    shown: Option<NativeImage>,
    id: u32,
}

impl Slot {
    fn new(id: u32) -> Self {
        Self {
            cells: None,
            used_cells: false,
            wanted: None,
            shown: None,
            id,
        }
    }

    fn begin_frame(&mut self) {
        self.wanted = None;
        self.used_cells = false;
    }

    fn draw(
        &mut self,
        frame: &mut Frame<'_>,
        image: &Thumbnail,
        area: Rect,
        zoom: Zoom,
        color: bool,
        allow_native: bool,
    ) {
        let cell = crossterm::terminal::window_size()
            .ok()
            .and_then(|window| {
                let w = window.width.checked_div(window.columns)?;
                let h = window.height.checked_div(window.rows)?;
                (w != 0 && h != 0).then_some((w, h))
            })
            .unwrap_or((8, 16));
        let Some(placement) = Placement::new(area, image, zoom, cell) else {
            return;
        };
        if allow_native
            && color
            && let Some(png) = &image.kitty_png
        {
            self.wanted = Some((Arc::clone(png), placement));
            self.cells = None;
            return;
        }
        if !self.cells.as_ref().is_some_and(|cache| {
            Arc::ptr_eq(&cache.rgb, &image.rgb)
                && cache.placement == placement
                && cache.color == color
        }) {
            self.cells = Some(Cells::new(image, placement, color));
        }
        self.used_cells = true;
        frame.render_widget(
            &self.cells.as_ref().expect("cached cell image").paragraph,
            placement.screen,
        );
    }

    fn finish_frame(&mut self, out: &mut impl Write) -> io::Result<()> {
        if !self.used_cells {
            self.cells = None;
        }
        let Some((png, placement)) = self.wanted.take() else {
            return self.remove_native(out);
        };
        let existing = self
            .shown
            .as_ref()
            .is_some_and(|(p, _)| Arc::ptr_eq(p, &png));
        if existing
            && self
                .shown
                .as_ref()
                .is_some_and(|(_, rect)| *rect == placement)
        {
            return Ok(());
        }
        let replacing = !existing && self.shown.is_some();
        let id = if replacing { self.id ^ 1 } else { self.id };
        if !existing {
            let mut chunks = png.as_bytes().chunks(4096).peekable();
            let mut first = true;
            while let Some(chunk) = chunks.next() {
                if first {
                    write!(out, "\x1b_Ga=t,f=100,i={id},q=2,")?;
                    first = false;
                } else {
                    out.write_all(b"\x1b_Gq=2,")?;
                }
                write!(out, "m={};", u8::from(chunks.peek().is_some()))?;
                out.write_all(chunk)?;
                out.write_all(b"\x1b\\")?;
            }
        }
        if replacing {
            // Keep the upload outside the update. Place first so terminals
            // without synchronized updates also never see an empty slot.
            out.sync_update(|out| {
                Self::place(out, id, placement)?;
                Self::delete(out, self.id)
            })??;
        } else {
            Self::place(out, id, placement)?;
            out.flush()?;
        }
        self.id = id;
        self.shown = Some((png, placement));
        Ok(())
    }

    fn place(out: &mut impl Write, id: u32, placement: Placement) -> io::Result<()> {
        // C=1 prevents a scroll at the edge. Save/restore the cursor that ratatui set.
        write!(
            out,
            "\x1b7\x1b[{};{}H\x1b_Ga=p,i={},p=1,x={},y={},w={},h={},c={},r={},C=1,q=2;\x1b\\\x1b8",
            placement.screen.y + 1,
            placement.screen.x + 1,
            id,
            placement.left,
            placement.top,
            placement.width,
            placement.height,
            placement.screen.width,
            placement.screen.height
        )
    }

    fn delete(out: &mut impl Write, id: u32) -> io::Result<()> {
        write!(out, "\x1b_Ga=d,d=I,i={id},q=2;\x1b\\")
    }

    fn remove_native(&mut self, out: &mut impl Write) -> io::Result<()> {
        if self.shown.take().is_some() {
            Self::delete(out, self.id)?;
            out.flush()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_crops_the_center_and_fit_restores_all_pixels() {
        let image = Thumbnail {
            width: 400,
            height: 200,
            rgb: Arc::from([]),
            kitty_png: None,
            media: None,
        };
        let bounds = Rect::new(10, 5, 32, 8);
        let mut zoom = Zoom::default();
        let fit = Placement::new(bounds, &image, zoom, (8, 16)).unwrap();
        assert_eq!((fit.screen, fit.width, fit.height), (bounds, 400, 200));
        zoom.increase();
        let detail = Placement::new(bounds, &image, zoom, (8, 16)).unwrap();
        assert_eq!(
            (detail.left, detail.top, detail.width, detail.height),
            (100, 50, 200, 100)
        );
        for _ in 0..8 {
            zoom.increase();
        }
        assert_eq!(zoom.label(), "8×");
        zoom.fit();
        assert_eq!(Placement::new(bounds, &image, zoom, (8, 16)), Some(fit));
    }

    #[test]
    fn native_frames_alternate_ids_and_swap_only_after_upload() -> io::Result<()> {
        let mut slot = Slot::new(120);
        let placement = Placement {
            screen: Rect::new(0, 0, 2, 1),
            left: 0,
            top: 0,
            width: 12,
            height: 6,
        };
        slot.wanted = Some((Arc::from("first"), placement));
        slot.finish_frame(&mut Vec::new())?;
        for (old, next) in [(120, 121), (121, 120)] {
            let mut out = Vec::new();
            slot.wanted = Some((Arc::from("next"), placement));
            slot.finish_frame(&mut out)?;
            let output = String::from_utf8(out).unwrap();
            let (upload, swap) = output.split_once("\x1b[?2026h").unwrap();
            assert!(upload.contains(&format!("a=t,f=100,i={next},")));
            assert!(!upload.contains("a=d"));
            let placed = swap.find(&format!("a=p,i={next},")).unwrap();
            let deleted = swap.find(&format!("a=d,d=I,i={old},")).unwrap();
            assert!(placed < deleted && swap.ends_with("\x1b[?2026l"));
        }
        Ok(())
    }

    #[test]
    fn native_upload_and_cleanup_follow_placement_lifetime() -> io::Result<()> {
        let image: Arc<str> = Arc::from("a".repeat(4100));
        let mut placement = Placement {
            screen: Rect::new(3, 1, 2, 1),
            left: 0,
            top: 0,
            width: 12,
            height: 6,
        };
        let mut graphics = Slot::new(123);
        let mut out = Vec::new();
        graphics.wanted = Some((Arc::clone(&image), placement));
        graphics.finish_frame(&mut out)?;
        let bytes = String::from_utf8(std::mem::take(&mut out)).unwrap();
        assert!(bytes.contains("m=1;aaaa"));
        assert!(bytes.contains("\x1b_Gq=2,m=0;aaaa\x1b\\"));
        assert!(bytes.contains("\x1b[2;4H\x1b_Ga=p,"));
        graphics.wanted = Some((Arc::clone(&image), placement));
        graphics.finish_frame(&mut out)?;
        assert!(out.is_empty());
        placement.screen.width = 1;
        graphics.wanted = Some((image, placement));
        graphics.finish_frame(&mut out)?;
        let moved = String::from_utf8(std::mem::take(&mut out)).unwrap();
        assert!(moved.contains("a=p,") && !moved.contains("a=t,"));
        graphics.begin_frame();
        graphics.finish_frame(&mut out)?;
        assert_eq!(
            String::from_utf8(std::mem::take(&mut out)).unwrap(),
            format!("\x1b_Ga=d,d=I,i={},q=2;\x1b\\", graphics.id)
        );
        graphics.finish_frame(&mut out)?;
        assert!(out.is_empty());
        Ok(())
    }
}
