use crate::core::art::{AsciiFrame, Rgb};
use crate::core::fft::{AnalysisFrame, NUM_BANDS};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;
use ratatui::widgets::Widget;

pub struct AsciiFrameWidget<'a> {
    pub frame: &'a AsciiFrame,
}

impl Widget for AsciiFrameWidget<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let w = (area.width as usize).min(self.frame.width);
        let h = (area.height as usize).min(self.frame.height);
        for row in 0..h {
            for col in 0..w {
                let src = self.frame.cells[row * self.frame.width + col];
                if let Some(cell) = buf.cell_mut((area.x + col as u16, area.y + row as u16)) {
                    cell.set_char(src.ch);
                    if src.ch != ' ' {
                        cell.set_fg(Color::Rgb(src.fg.r, src.fg.g, src.fg.b));
                    }
                    if let Some(bg) = src.bg {
                        cell.set_bg(Color::Rgb(bg.r, bg.g, bg.b));
                    }
                }
            }
        }
    }
}

pub struct FullscreenTowersWidget<'a> {
    pub analysis: &'a AnalysisFrame,
    pub accent1: Rgb,
    pub accent2: Rgb,
}

impl Widget for FullscreenTowersWidget<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        const BLOCKS: [char; 9] = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
        let w = area.width as usize;
        let h = area.height as usize;
        if w < 4 || h == 0 {
            return;
        }

        let (bar_w, gap) = if w >= NUM_BANDS * 4 {
            (3usize, 1usize)
        } else if w >= NUM_BANDS * 3 {
            (2usize, 1usize)
        } else if w >= NUM_BANDS * 2 {
            (1usize, 1usize)
        } else {
            (1usize, 0usize)
        };
        let stride = bar_w + gap;
        let count = (w / stride).min(NUM_BANDS).max(1);
        let used_w = count * stride - gap;
        let start_x = area.x + ((w.saturating_sub(used_w)) / 2) as u16;

        for i in 0..count {
            let b_idx = i * NUM_BANDS / count;
            let level = self.analysis.bands[b_idx].clamp(0.0, 1.0);
            let peak = self.analysis.peaks[b_idx].clamp(0.0, 1.0);
            let x0 = start_x + (i * stride) as u16;

            let total_eighths = (level * (h * 8) as f32).round() as usize;
            let peak_row_from_bottom = ((peak * h as f32).floor() as usize).min(h - 1);

            let t_x = i as f32 / count.max(1) as f32;
            let base_col = lerp_rgb(self.accent1, self.accent2, t_x);

            for r in 0..h {
                let from_bottom = h - 1 - r;
                let row_y = area.y + r as u16;
                let row_eighths = total_eighths.saturating_sub(from_bottom * 8).min(8);

                if row_eighths > 0 {
                    let t_y = from_bottom as f32 / h.max(1) as f32;
                    let bright = 0.45 + 0.65 * t_y;
                    let fg = Color::Rgb(
                        (base_col.r as f32 * bright + 35.0 * t_y).min(255.0) as u8,
                        (base_col.g as f32 * bright + 35.0 * t_y).min(255.0) as u8,
                        (base_col.b as f32 * bright + 35.0 * t_y).min(255.0) as u8,
                    );
                    let ch = BLOCKS[row_eighths];
                    for dx in 0..bar_w {
                        if let Some(cell) = buf.cell_mut((x0 + dx as u16, row_y)) {
                            cell.set_char(ch);
                            cell.set_fg(fg);
                        }
                    }
                } else if peak > 0.05 && from_bottom == peak_row_from_bottom {
                    for dx in 0..bar_w {
                        if let Some(cell) = buf.cell_mut((x0 + dx as u16, row_y)) {
                            cell.set_char('▔');
                            cell.set_fg(Color::Rgb(235, 242, 255));
                        }
                    }
                }
            }
        }
    }
}

#[inline]
fn lerp_rgb(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    Rgb::new(
        (a.r as f32 * (1.0 - t) + b.r as f32 * t).round() as u8,
        (a.g as f32 * (1.0 - t) + b.g as f32 * t).round() as u8,
        (a.b as f32 * (1.0 - t) + b.b as f32 * t).round() as u8,
    )
}
