//! Live window previews shown when hovering a running app in the dock.
//!
//! The thumbnails are real DWM thumbnails (`DwmRegisterThumbnail`): the Windows
//! compositor draws a live, GPU-scaled copy of each window into our pop-up. No
//! pixels are copied into this process, so previews cost almost nothing.

use windows::core::{Interface, Result};
use windows::UI::Composition::*;
use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::UI::WindowsAndMessaging::IsIconic;

use crate::gfx::{Gfx, TextStyle};
use crate::tracker::Win;
use crate::ui::{self, rgba, theme, v3, Panel, Popup};

struct Thumb {
    hwnd: HWND,
    thumb: Option<isize>,
    /// Card rectangle in pop-up client pixels.
    card: (f32, f32, f32, f32),
    close: (f32, f32, f32, f32),
    highlight: ShapeVisual,
    close_bg: ShapeVisual,
}

pub struct Preview {
    pub popup: Popup,
    thumbs: Vec<Thumb>,
    hover: Option<usize>,
    hover_close: bool,
    pub open: bool,
    /// The dock item these previews belong to.
    pub key: String,
}

pub enum Hit {
    Card(HWND),
    Close(HWND),
}

const MAX_PREVIEWS: usize = 6;

struct Layout {
    cols: usize,
    pad: f32,
    gap: f32,
    width: f32,
    height: f32,
    card_w: f32,
    card_h: f32,
    head_h: f32,
    shot_h: f32,
}

impl Layout {
    fn new(count: usize, scale: f32, bottom: i32, monitor: RECT) -> Self {
        // Allow for the shared panel's shadow on all sides and keep the bottom
        // of the content above the dock opener.
        let shadow_room = (30.0 * scale).ceil();
        let max_w = ((monitor.right - monitor.left) as f32 - 2.0 * shadow_room).max(1.0);
        let max_h = (((bottom.min(monitor.bottom) - monitor.top) as f32 - shadow_room)
            .min((monitor.bottom - monitor.top) as f32 - 2.0 * shadow_room))
        .max(1.0);
        let count = count.clamp(1, MAX_PREVIEWS);
        let pad = (10.0 * scale).min(max_w.min(max_h) / 8.0).floor();
        let gap = (8.0 * scale).min(((max_w - 2.0 * pad) / count as f32) / 4.0).floor();
        let head = (30.0 * scale).ceil();

        // Keep titles readable by wrapping cards. If vertical room is tight,
        // prefer a denser row so every window still has its open and close actions.
        let preferred_cols = ((max_w - 2.0 * pad + gap) / (160.0 * scale + gap)).floor() as usize;
        let max_rows = (((max_h - 2.0 * pad + gap) / (head + gap)).floor() as usize).clamp(1, count);
        let rows = count.div_ceil(preferred_cols.max(count.div_ceil(max_rows)).min(count));
        let cols = count.div_ceil(rows);
        let card_w = ((max_w - 2.0 * pad - (cols - 1) as f32 * gap) / cols as f32).min(228.0 * scale).floor().max(1.0);
        let max_card_h = ((max_h - 2.0 * pad - (rows - 1) as f32 * gap) / rows as f32).floor().max(1.0);
        let head_h = head.min(max_card_h);
        let shot = ((card_w - 12.0 * scale) * 0.62).min(max_card_h - head_h - 12.0 * scale).floor();
        let shot_h = if shot >= 48.0 * scale { shot } else { 0.0 };
        let card_h = head_h + if shot_h > 0.0 { shot_h + 12.0 * scale } else { 0.0 };

        Self {
            cols,
            pad,
            gap,
            width: 2.0 * pad + cols as f32 * card_w + (cols - 1) as f32 * gap,
            height: 2.0 * pad + rows as f32 * card_h + (rows - 1) as f32 * gap,
            card_w,
            card_h,
            head_h,
            shot_h,
        }
    }

    fn card_pos(&self, index: usize, count: usize) -> (f32, f32) {
        let row = index / self.cols;
        let col = index % self.cols;
        let row_len = (count - row * self.cols).min(self.cols);
        let indent = ((self.cols - row_len) as f32 * (self.card_w + self.gap) / 2.0).floor();
        (self.pad + indent + col as f32 * (self.card_w + self.gap), self.pad + row as f32 * (self.card_h + self.gap))
    }

    fn close_rect(&self, x: f32, y: f32, scale: f32) -> (f32, f32, f32, f32) {
        let size = (24.0 * scale).min(self.head_h).min(self.card_w / 2.0);
        let inset = (5.0 * scale).min((self.card_w - size) / 2.0);
        (x + self.card_w - size - inset, y + (self.head_h - size) / 2.0, size, size)
    }
}

impl Preview {
    pub fn new(c: &Compositor) -> Result<Self> {
        Ok(Self { popup: Popup::new(c, false)?, thumbs: Vec::new(), hover: None, hover_close: false, open: false, key: String::new() })
    }

    pub fn hwnd(&self) -> HWND {
        self.popup.hwnd
    }

    fn unregister(&mut self) {
        for t in &mut self.thumbs {
            if let Some(h) = t.thumb.take() {
                unsafe {
                    let _ = DwmUnregisterThumbnail(h);
                }
            }
        }
        self.thumbs.clear();
    }

    /// Show previews for `wins` above the icon centred at `icon_x` (screen px);
    /// `bottom` is the screen y the panel's bottom edge should sit at.
    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        c: &Compositor,
        gfx: &Gfx,
        backdrop: &CompositionBrush,
        key: &str,
        wins: &[Win],
        app_icon: Option<&CompositionSurfaceBrush>,
        icon_x: i32,
        bottom: i32,
        scale: f32,
        monitor: RECT,
    ) -> Result<()> {
        self.unregister();
        self.key = key.to_string();
        let s = scale;
        let wins = &wins[..wins.len().min(MAX_PREVIEWS)];
        let layout = Layout::new(wins.len(), s, bottom, monitor);
        let Layout { width: w, height: h, card_w, card_h, head_h, shot_h, .. } = layout;

        let root = &self.popup.root;
        root.Children()?.RemoveAll()?;
        let panel: Panel = ui::panel(c, gfx, backdrop, w, h, 16.0 * s, theme::surface(0.70), s, 0.42)?;
        let m = panel.margin;

        let (ww, wh) = ((w + 2.0 * m).ceil() as i32, (h + 2.0 * m).ceil() as i32);
        let left = icon_x - ww / 2;
        let top = bottom - wh + m as i32;
        let r = ui::clamp_rect(RECT { left, top, right: left + ww, bottom: top + wh }, monitor);

        for (i, win) in wins.iter().enumerate() {
            let (x, y) = layout.card_pos(i, wins.len());
            // Hover highlight behind the card.
            let (hl, _, _) = ui::rounded(c, card_w, card_h, 10.0 * s, theme::fill_2())?;
            hl.SetOffset(v3(x, y, 0.0))?;
            hl.SetOpacity(0.0)?;
            panel.content.Children()?.InsertAtTop(&hl)?;
            // Header: app icon + title + close button.
            let icon = app_icon.filter(|_| card_w >= 120.0 * s);
            if let Some(b) = icon {
                let ic = c.CreateSpriteVisual()?;
                ic.SetBrush(b)?;
                ic.SetSize(ui::v2(16.0 * s, 16.0 * s))?;
                ic.SetOffset(v3(x + 8.0 * s, y + (head_h - 16.0 * s) / 2.0, 0.0))?;
                panel.content.Children()?.InsertAtTop(&ic)?;
            }
            let title = if win.title.is_empty() { "Window".to_string() } else { win.title.clone() };
            let close = layout.close_rect(x, y, s);
            let title_x = x + if icon.is_some() { 30.0 * s } else { 8.0 * s };
            let title_w = (close.0 - title_x - 4.0 * s).max(1.0);
            let (t, _tw, th) = ui::text(c, gfx, &title, &TextStyle { px: 12.0 * s, max_w: Some(title_w), ..Default::default() })?;
            t.SetOffset(v3(title_x, (y + (head_h - th) / 2.0).round(), 0.0))?;
            panel.content.Children()?.InsertAtTop(&t)?;
            let cs = close.2;
            let (cb, _, _) = ui::rounded(c, cs, cs, cs / 2.0, rgba(232, 17, 35, 1.0))?;
            cb.SetOffset(v3(close.0, close.1, 0.0))?;
            cb.SetOpacity(0.0)?;
            panel.content.Children()?.InsertAtTop(&cb)?;
            let (xg, xw, xh) = ui::text(c, gfx, "\u{2715}", &TextStyle { px: 10.0 * s, color: theme::text(), ..Default::default() })?;
            xg.SetOffset(v3((close.0 + (cs - xw) / 2.0).round(), (close.1 + (cs - xh) / 2.0).round(), 0.0))?;
            xg.SetOpacity(0.75)?;
            panel.content.Children()?.InsertAtTop(&xg)?;

            let mut preview = Thumb {
                hwnd: win.hwnd,
                thumb: None,
                card: (m + x, m + y, card_w, card_h),
                close: (m + close.0, m + close.1, close.2, close.3),
                highlight: hl,
                close_bg: cb,
            };
            if shot_h == 0.0 {
                self.thumbs.push(preview);
                continue;
            }

            // Thumbnail area (DWM draws the live window here).
            let sx = x + 6.0 * s;
            let sy = y + head_h + 4.0 * s;
            let sw = card_w - 12.0 * s;
            let (well, _, _) = ui::rounded(c, sw, shot_h, 6.0 * s, rgba(0, 0, 0, 0.18))?;
            well.SetOffset(v3(sx, sy, 0.0))?;
            panel.content.Children()?.InsertAtTop(&well)?;

            // A minimized window still has a preview: DWM keeps the last picture it drew, as
            // the Windows taskbar shows. As a fallback underneath (DWM draws its thumbnail on
            // top of our content), show the app icon and "Minimized" in case it has none.
            let minimized = unsafe { IsIconic(win.hwnd).as_bool() };
            if minimized {
                let (mt, mw, mh) = ui::text(c, gfx, "Minimized", &TextStyle { px: 12.0 * s, color: theme::text_3(), ..Default::default() })?;
                let isz = (40.0 * s).min(shot_h - 6.0 * s - mh).max(0.0);
                let icon_h = if app_icon.is_some() && isz >= 16.0 * s { isz + 6.0 * s } else { 0.0 };
                let top = sy + (shot_h - icon_h - mh) / 2.0;
                if let Some(b) = app_icon.filter(|_| icon_h > 0.0) {
                    let ic = c.CreateSpriteVisual()?;
                    ic.SetBrush(b)?;
                    ic.SetSize(ui::v2(isz, isz))?;
                    ic.SetOffset(v3((sx + (sw - isz) / 2.0).round(), top.round(), 0.0))?;
                    panel.content.Children()?.InsertAtTop(&ic)?;
                }
                mt.SetOffset(v3((sx + (sw - mw) / 2.0).round(), (top + icon_h).round(), 0.0))?;
                panel.content.Children()?.InsertAtTop(&mt)?;
            }
            if let Ok(h) = unsafe { DwmRegisterThumbnail(self.popup.hwnd, win.hwnd) } {
                // Fit the source into the well, keeping its aspect ratio.
                let src = unsafe { DwmQueryThumbnailSourceSize(h) }.unwrap_or_default();
                if minimized && (src.cx < 200 || src.cy < 100) {
                    // Only the minimized title-bar stub (no saved picture): keep the fallback.
                    unsafe {
                        let _ = DwmUnregisterThumbnail(h);
                    }
                    self.thumbs.push(preview);
                    continue;
                }
                let (srcw, srch) = (src.cx.max(1) as f32, src.cy.max(1) as f32);
                let k = (sw / srcw).min(shot_h / srch);
                let (dw, dh) = (srcw * k, srch * k);
                let dx = m + sx + (sw - dw) / 2.0;
                let dy = m + sy + (shot_h - dh) / 2.0;
                let props = DWM_THUMBNAIL_PROPERTIES {
                    dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY | DWM_TNP_SOURCECLIENTAREAONLY,
                    rcDestination: RECT { left: dx.round() as i32, top: dy.round() as i32, right: (dx + dw).round() as i32, bottom: (dy + dh).round() as i32 },
                    opacity: 255,
                    fVisible: BOOL(1),
                    fSourceClientAreaOnly: BOOL(0),
                    ..Default::default()
                };
                unsafe {
                    let _ = DwmUpdateThumbnailProperties(h, &props);
                }
                preview.thumb = Some(h);
            }
            self.thumbs.push(preview);
        }
        root.Children()?.InsertAtTop(&panel.root)?;
        // Rise in from just below.
        let body: CompositionObject = panel.body.cast()?;
        ui::animate_v3_from(c, &body, "Offset", v3(m, m + 8.0 * s, 0.0), v3(m, m, 0.0), 200)?;
        root.SetOpacity(0.0)?;
        ui::animate_scalar(c, &root.cast()?, "Opacity", 1.0, 140)?;
        self.popup.show(r, false);
        self.hover = None;
        self.open = true;
        Ok(())
    }

    pub fn hide(&mut self) {
        if !self.open {
            return;
        }
        self.open = false;
        self.popup.hide();
        self.unregister();
    }

    fn hit(&self, x: f32, y: f32) -> Option<(usize, bool)> {
        let inside = |r: (f32, f32, f32, f32)| x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3;
        self.thumbs.iter().position(|t| inside(t.card)).map(|i| (i, inside(self.thumbs[i].close)))
    }

    pub fn on_move(&mut self, c: &Compositor, x: f32, y: f32) {
        let h = self.hit(x, y);
        let (card, close) = (h.map(|v| v.0), h.map(|v| v.1).unwrap_or(false));
        if card != self.hover {
            if let Some(o) = self.hover.and_then(|i| self.thumbs.get(i)) {
                let _ = ui::animate_scalar(c, &o.highlight.cast().unwrap(), "Opacity", 0.0, 120);
                let _ = ui::animate_scalar(c, &o.close_bg.cast().unwrap(), "Opacity", 0.0, 80);
            }
            if let Some(n) = card.and_then(|i| self.thumbs.get(i)) {
                let _ = ui::animate_scalar(c, &n.highlight.cast().unwrap(), "Opacity", 1.0, 100);
            }
            self.hover = card;
            self.hover_close = false;
        }
        if close != self.hover_close {
            if let Some(t) = self.hover.and_then(|i| self.thumbs.get(i)) {
                let _ = ui::animate_scalar(c, &t.close_bg.cast().unwrap(), "Opacity", if close { 1.0 } else { 0.0 }, 80);
            }
            self.hover_close = close;
        }
    }

    /// The window whose card is at (x, y), close button included (for drags).
    pub fn window_at(&self, x: f32, y: f32) -> Option<HWND> {
        self.hit(x, y).map(|(i, _)| self.thumbs[i].hwnd)
    }

    pub fn on_click(&self, x: f32, y: f32) -> Option<Hit> {
        let (i, close) = self.hit(x, y)?;
        let h = self.thumbs[i].hwnd;
        Some(if close { Hit::Close(h) } else { Hit::Card(h) })
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.unregister();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check_layout(layout: &Layout, count: usize, scale: f32, width: f32, height: f32) {
        // The visual panel adds 28 DIPs of shadow to each side.
        let margin = (28.0 * scale).ceil();
        assert!(layout.width + 2.0 * margin <= width);
        assert!(layout.height + margin <= height);
        for i in 0..count {
            let (x, y) = layout.card_pos(i, count);
            assert!(x >= 0.0 && x + layout.card_w <= layout.width);
            assert!(y >= 0.0 && y + layout.card_h <= layout.height);
            let (cx, cy, cw, ch) = layout.close_rect(x, y, scale);
            assert!(cx > x && cx + cw <= x + layout.card_w);
            assert!(cy >= y && cy + ch <= y + layout.card_h);
            assert_eq!(cw, 24.0 * scale);
            assert_eq!(ch, 24.0 * scale);
        }
    }

    #[test]
    fn six_previews_fit_small_monitor_at_normal_and_high_dpi() {
        let monitor = RECT { left: -1280, top: -100, right: 0, bottom: 620 };
        for scale in [1.0, 1.5, 2.0] {
            let layout = Layout::new(6, scale, 520, monitor);
            check_layout(&layout, 6, scale, 1280.0, 620.0);
            assert!(layout.shot_h > 0.0);
            if scale > 1.0 {
                assert!(layout.cols < 6);
            }
        }
    }

    #[test]
    fn compact_preview_preserves_all_six_cards_and_close_targets() {
        let monitor = RECT { left: 0, top: 0, right: 640, bottom: 480 };
        let layout = Layout::new(6, 1.0, 110, monitor);
        check_layout(&layout, 6, 1.0, 640.0, 110.0);
        assert_eq!(layout.shot_h, 0.0);
    }
}
