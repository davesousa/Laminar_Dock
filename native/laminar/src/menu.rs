//! Styled context menus: a glass panel with a soft shadow, an accent highlight
//! that glides between rows, check marks, shortcuts, separators and headers.
//! Mouse and keyboard (Up/Down/Home/End/Enter/Esc). Long menus scroll with the
//! wheel or keyboard. Closes when it loses focus.

use windows::core::{Interface, Result};
use windows::UI::Composition::*;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, ScreenToClient, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_RETURN, VK_SPACE, VK_UP};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, SetForegroundWindow};

use crate::gfx::{Gfx, TextStyle};
use crate::ui::{self, theme, v2, v3, Popup};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Item,
    Separator,
    Header,
}

#[derive(Clone, Debug)]
pub struct MenuItem {
    pub kind: Kind,
    pub label: String,
    pub shortcut: Option<String>,
    pub cmd: usize,
    pub checked: bool,
    pub enabled: bool,
    pub danger: bool,
}

impl MenuItem {
    pub fn item(label: impl Into<String>, cmd: usize) -> Self {
        Self { kind: Kind::Item, label: label.into(), shortcut: None, cmd, checked: false, enabled: true, danger: false }
    }
    pub fn sep() -> Self {
        Self { kind: Kind::Separator, ..Self::item("", 0) }
    }
    pub fn header(label: impl Into<String>) -> Self {
        Self { kind: Kind::Header, ..Self::item(label, 0) }
    }
    pub fn checked(mut self, on: bool) -> Self {
        self.checked = on;
        self
    }
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
    pub fn shortcut(mut self, s: impl Into<String>) -> Self {
        self.shortcut = Some(s.into());
        self
    }
}

struct Row {
    y: f32,
    h: f32,
    item: usize,
}

#[derive(Default)]
struct Viewport {
    pad: f32,
    height: f32,
    content_h: f32,
    offset: f32,
}

impl Viewport {
    fn limit(&self) -> f32 {
        (self.content_h - self.height).max(0.0)
    }

    fn hit_y(&self, y: f32) -> Option<f32> {
        (y >= self.pad && y < self.pad + self.height).then_some(y + self.offset)
    }

    fn offset_to_show(&self, row: &Row) -> f32 {
        let top = row.y - self.pad;
        if top < self.offset {
            top
        } else if top + row.h > self.offset + self.height {
            top + row.h - self.height
        } else {
            self.offset
        }
    }

    fn indicator_height(&self, scale: f32) -> f32 {
        (self.height * self.height / self.content_h).max(14.0 * scale).min(self.height)
    }
}

pub struct Menu {
    pub popup: Popup,
    items: Vec<MenuItem>,
    rows: Vec<Row>,
    highlight: Option<ShapeVisual>,
    hover: Option<usize>,
    origin: (f32, f32), // panel top-left inside the window
    panel_w: f32,
    viewport: Viewport,
    scroll_rows: Option<ContainerVisual>,
    scroll_indicator: Option<ShapeVisual>,
    scale: f32,
    restore_focus: HWND,
    pub open: bool,
}

impl Menu {
    pub fn new(c: &Compositor) -> Result<Self> {
        Ok(Self {
            popup: Popup::new(c, true)?,
            items: Vec::new(),
            rows: Vec::new(),
            highlight: None,
            hover: None,
            origin: (0.0, 0.0),
            panel_w: 0.0,
            viewport: Viewport::default(),
            scroll_rows: None,
            scroll_indicator: None,
            scale: 1.0,
            restore_focus: HWND::default(),
            open: false,
        })
    }

    pub fn hwnd(&self) -> HWND {
        self.popup.hwnd
    }

    /// Show at `anchor` (screen px). `above`: open upwards from the anchor (dock menus).
    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        c: &Compositor,
        gfx: &Gfx,
        backdrop: &CompositionBrush,
        items: Vec<MenuItem>,
        anchor: POINT,
        above: bool,
        scale: f32,
        monitor: RECT,
    ) -> Result<()> {
        let s = scale;
        self.scale = s;
        self.items = items;
        self.rows.clear();
        self.hover = None;
        self.scroll_rows = None;
        self.scroll_indicator = None;
        let root = &self.popup.root;
        root.Children()?.RemoveAll()?;

        // Use the work area of the dock's monitor, including any other desktop
        // bars. Leave room for the shadow added around the glass panel.
        let center = POINT { x: monitor.left + (monitor.right - monitor.left) / 2, y: monitor.top + (monitor.bottom - monitor.top) / 2 };
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let work = if unsafe { GetMonitorInfoW(MonitorFromPoint(center, MONITOR_DEFAULTTONEAREST), &mut info).as_bool() } {
            info.rcWork
        } else {
            monitor
        };
        let shadow_room = (30.0 * s).ceil();
        let work_w = ((work.right - work.left) as f32 - 2.0 * shadow_room).max(1.0);
        let work_h = ((work.bottom - work.top) as f32 - 2.0 * shadow_room).max(1.0);
        let pad = 5.0 * s;
        let row_h = 26.0 * s;
        let sep_h = 9.0 * s;
        let head_h = 22.0 * s;
        let mut y = pad;
        for (i, it) in self.items.iter().enumerate() {
            let h = match it.kind {
                Kind::Separator => sep_h,
                Kind::Header => head_h,
                Kind::Item => row_h,
            };
            self.rows.push(Row { y, h, item: i });
            y += h;
        }
        let full_height = (y + pad).ceil();
        let h = full_height.min(work_h);
        self.viewport = Viewport { pad, height: (h - 2.0 * pad).max(0.0), content_h: full_height - 2.0 * pad, offset: 0.0 };
        let scrollable = self.viewport.limit() > 0.0;

        let gutter = if scrollable { 10.0 * s } else { 0.0 };
        let label_room = (work_w - gutter - 2.0 * pad).max(1.0);
        let text_x = 26.0 * s;
        let label_inset = text_x + 14.0 * s;
        let shortcut_gap = 24.0 * s;
        let mut labels = Vec::new();
        let mut max_w = (200.0 * s).min(label_room);
        for it in &self.items {
            match it.kind {
                Kind::Separator => labels.push(None),
                _ => {
                    let col = if !it.enabled || it.kind == Kind::Header {
                        theme::text_3()
                    } else if it.danger {
                        theme::DANGER
                    } else {
                        theme::text()
                    };
                    let weight = if it.kind == Kind::Header { 600 } else { 400 };
                    let px = if it.kind == Kind::Header { 11.5 } else { 13.0 } * s;
                    let shortcut_room = label_room - label_inset - shortcut_gap - 60.0 * s;
                    let sc = match &it.shortcut {
                        Some(t) if shortcut_room > 0.0 => Some(ui::text(c, gfx, t, &TextStyle { px: 12.0 * s, color: theme::text_3(), max_w: Some(shortcut_room), ..Default::default() })?),
                        _ => None,
                    };
                    let sw = sc.as_ref().map(|x| x.1 + shortcut_gap).unwrap_or(0.0);
                    let text_room = (label_room - label_inset - sw).clamp(1.0, 300.0 * s);
                    let (lab, lw, lh) = ui::text(c, gfx, &it.label, &TextStyle { px, weight, color: col, max_w: Some(text_room), ..Default::default() })?;
                    max_w = max_w.max(label_inset + lw + sw);
                    labels.push(Some((lab, lw, lh, sc)));
                }
            }
        }
        let w = (max_w.min(label_room) + 2.0 * pad).ceil();
        let panel_w = w + gutter;
        let radius = 12.0 * s;
        let panel = ui::panel(c, gfx, backdrop, panel_w, h, radius, theme::surface(0.74), s, 0.42)?;
        let m = panel.margin;
        self.origin = (m, m);
        self.panel_w = w;

        let rows = if scrollable {
            let clip = c.CreateContainerVisual()?;
            clip.SetSize(v2(w, self.viewport.height))?;
            clip.SetOffset(v3(0.0, pad, 0.0))?;
            clip.SetClip(&c.CreateInsetClip()?)?;
            panel.content.Children()?.InsertAtTop(&clip)?;
            let rows = c.CreateContainerVisual()?;
            rows.SetOffset(v3(0.0, -pad, 0.0))?;
            clip.Children()?.InsertAtTop(&rows)?;
            self.scroll_rows = Some(rows.clone());
            let (indicator, _, _) = ui::rounded(c, 3.0 * s, self.viewport.indicator_height(s), 1.5 * s, theme::ink(0.32))?;
            indicator.SetOffset(v3(w + 2.0 * s, pad, 0.0))?;
            panel.content.Children()?.InsertAtTop(&indicator)?;
            self.scroll_indicator = Some(indicator);
            rows
        } else {
            panel.content.clone()
        };

        // Hover highlight (moves between rows).
        let (hl, _, _) = ui::rounded(c, w - 2.0 * pad, row_h, 6.0 * s, theme::accent())?;
        hl.SetOpacity(0.0)?;
        hl.SetOffset(v3(pad, pad, 0.0))?;
        rows.Children()?.InsertAtTop(&hl)?;
        self.highlight = Some(hl);

        for (row, lab) in self.rows.iter().zip(labels) {
            let it = &self.items[row.item];
            match (it.kind, lab) {
                (Kind::Separator, _) => {
                    let (line, _, _) = ui::rounded(c, w - 2.0 * pad - 16.0 * s, 1.0, 0.0, theme::hair())?;
                    line.SetOffset(v3(pad + 8.0 * s, row.y + (row.h / 2.0).floor(), 0.0))?;
                    rows.Children()?.InsertAtTop(&line)?;
                }
                (_, Some((lab, _lw, lh, sc))) => {
                    let x = if it.kind == Kind::Header { pad + 10.0 * s } else { pad + text_x };
                    lab.SetOffset(v3(x, (row.y + (row.h - lh) / 2.0).round(), 0.0))?;
                    rows.Children()?.InsertAtTop(&lab)?;
                    if it.checked {
                        let (ck, _, ch) = ui::text(c, gfx, "\u{2713}", &TextStyle { px: 13.0 * s, weight: 600, ..Default::default() })?;
                        ck.SetOffset(v3(pad + 9.0 * s, (row.y + (row.h - ch) / 2.0).round(), 0.0))?;
                        rows.Children()?.InsertAtTop(&ck)?;
                    }
                    if let Some((sv, sw, sh)) = sc {
                        sv.SetOffset(v3(w - pad - 12.0 * s - sw, (row.y + (row.h - sh) / 2.0).round(), 0.0))?;
                        rows.Children()?.InsertAtTop(&sv)?;
                    }
                }
                _ => {}
            }
        }
        root.Children()?.InsertAtTop(&panel.root)?;

        // Position: next to the anchor, kept on screen.
        let (ww, wh) = ((panel_w + 2.0 * m).ceil() as i32, (h + 2.0 * m).ceil() as i32);
        let left = anchor.x - m as i32;
        let top = if above { anchor.y - wh + m as i32 - (4.0 * s) as i32 } else { anchor.y - m as i32 };
        let r = ui::clamp_rect(RECT { left, top, right: left + ww, bottom: top + wh }, work);

        // Open animation: fade + slight scale from the anchor corner.
        let cx = (anchor.x - r.left) as f32 - m;
        let cy = if above { h } else { 0.0 };
        panel.body.SetCenterPoint(v3(cx, cy, 0.0))?;
        let body: CompositionObject = panel.body.cast()?;
        ui::animate_v3_from(c, &body, "Scale", v3(0.94, 0.94, 1.0), v3(1.0, 1.0, 1.0), 180)?;
        root.SetOpacity(0.0)?;
        ui::animate_scalar(c, &root.cast()?, "Opacity", 1.0, 110)?;

        self.restore_focus = unsafe { GetForegroundWindow() };
        self.popup.show(r, true);
        self.open = true;
        Ok(())
    }

    pub fn hide(&mut self, restore_focus: bool) {
        if !self.open {
            return;
        }
        self.open = false;
        self.popup.hide();
        if restore_focus && !self.restore_focus.is_invalid() {
            unsafe {
                let _ = SetForegroundWindow(self.restore_focus);
            }
        }
    }

    fn row_at(&self, x: f32, y: f32) -> Option<usize> {
        let (ox, oy) = self.origin;
        if x < ox || x > ox + self.panel_w {
            return None;
        }
        let y = self.viewport.hit_y(y - oy)?;
        self.rows.iter().position(|r| y >= r.y && y < r.y + r.h)
    }

    fn scroll_to(&mut self, offset: f32) -> bool {
        let limit = self.viewport.limit();
        let offset = offset.clamp(0.0, limit);
        if offset == self.viewport.offset {
            return false;
        }
        self.viewport.offset = offset;
        if let Some(rows) = &self.scroll_rows {
            let _ = rows.SetOffset(v3(0.0, -self.viewport.pad - offset, 0.0));
        }
        if let Some(indicator) = &self.scroll_indicator {
            let travel = self.viewport.height - self.viewport.indicator_height(self.scale);
            let y = self.viewport.pad + travel * offset / limit;
            let _ = indicator.SetOffset(v3(self.panel_w + 2.0 * self.scale, y, 0.0));
        }
        true
    }

    fn selectable(&self, row: usize) -> bool {
        let it = &self.items[self.rows[row].item];
        it.kind == Kind::Item && it.enabled
    }

    fn set_hover(&mut self, c: &Compositor, row: Option<usize>, scrolled: bool) {
        let row = row.filter(|r| self.selectable(*r));
        if row == self.hover && !scrolled {
            return;
        }
        let snap = self.hover.is_none() || scrolled;
        self.hover = row;
        let Some(hl) = &self.highlight else { return };
        let Ok(obj) = hl.cast::<CompositionObject>() else { return };
        match row {
            Some(r) => {
                let y = self.rows[r].y;
                let pad = 5.0 * self.scale;
                if snap {
                    let _ = obj.StopAnimation(&crate::ui::hs("Offset"));
                    let _ = hl.SetOffset(v3(pad, y, 0.0));
                } else {
                    let _ = ui::animate_v3(c, &obj, "Offset", v3(pad, y, 0.0), 90);
                }
                let _ = ui::animate_scalar(c, &obj, "Opacity", 1.0, 60);
            }
            None => {
                let _ = ui::animate_scalar(c, &obj, "Opacity", 0.0, 90);
            }
        }
    }

    pub fn on_move(&mut self, c: &Compositor, x: f32, y: f32) {
        let r = self.row_at(x, y);
        self.set_hover(c, r, false);
    }

    /// Wheel messages carry a point in screen coordinates, even inside this popup.
    pub fn on_wheel(&mut self, c: &Compositor, delta: i16, mut point: POINT) {
        if self.viewport.limit() == 0.0 || !unsafe { ScreenToClient(self.hwnd(), &mut point).as_bool() } {
            return;
        }
        let (x, y) = (point.x as f32, point.y as f32);
        let (ox, oy) = self.origin;
        if x < ox || x >= ox + self.panel_w + 10.0 * self.scale || self.viewport.hit_y(y - oy).is_none() {
            return;
        }
        let distance = delta as f32 * (3.0 * 26.0 * self.scale / 120.0);
        if self.scroll_to(self.viewport.offset - distance) {
            self.set_hover(c, self.row_at(x, y), true);
        }
    }

    /// A click: returns the command to run (the caller hides the menu).
    pub fn on_click(&mut self, x: f32, y: f32) -> Option<usize> {
        let r = self.row_at(x, y)?;
        if self.selectable(r) {
            Some(self.items[self.rows[r].item].cmd)
        } else {
            None
        }
    }

    /// Keyboard: returns Some(Some(cmd)) to run a command, Some(None) to close, None to keep open.
    pub fn on_key(&mut self, c: &Compositor, vk: u16) -> Option<Option<usize>> {
        let n = self.rows.len();
        let step = |from: Option<usize>, d: i32| -> Option<usize> {
            let mut i = from.map(|v| v as i32).unwrap_or(if d > 0 { -1 } else { n as i32 });
            for _ in 0..n {
                i = (i + d).rem_euclid(n as i32);
                if self.selectable(i as usize) {
                    return Some(i as usize);
                }
            }
            None
        };
        let target = match vk {
            key if key == VK_DOWN.0 => step(self.hover, 1),
            key if key == VK_UP.0 => step(self.hover, -1),
            key if key == VK_HOME.0 => step(None, 1),
            key if key == VK_END.0 => step(None, -1),
            key if key == VK_RETURN.0 || key == VK_SPACE.0 => return self.hover.map(|r| Some(self.items[self.rows[r].item].cmd)),
            key if key == VK_ESCAPE.0 => return Some(None),
            _ => return None,
        };
        let scrolled = target.is_some_and(|row| self.scroll_to(self.viewport.offset_to_show(&self.rows[row])));
        self.set_hover(c, target, scrolled);
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyboard_reveal_brings_the_bottom_and_top_rows_into_view() {
        let mut view = Viewport { pad: 5.0, height: 104.0, content_h: 260.0, offset: 0.0 };
        let first = Row { y: 5.0, h: 26.0, item: 0 };
        let last = Row { y: 239.0, h: 26.0, item: 9 };

        view.offset = view.offset_to_show(&last);
        assert_eq!(view.offset, view.limit());
        assert_eq!(view.hit_y(84.0), Some(240.0));
        assert_eq!(view.offset_to_show(&first), 0.0);
    }

    #[test]
    fn menu_hit_testing_rejects_the_hidden_rows_and_padding() {
        let view = Viewport { pad: 5.0, height: 52.0, content_h: 260.0, offset: 104.0 };
        assert_eq!(view.hit_y(4.0), None);
        assert_eq!(view.hit_y(5.0), Some(109.0));
        assert_eq!(view.hit_y(56.0), Some(160.0));
        assert_eq!(view.hit_y(57.0), None);
    }
}
