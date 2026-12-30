//! Draws into a frame buffer in normal memory. Colours are 0xAARRGGBB.

/// Whole pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(&self) -> i32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }

    pub fn moved(&self, x: i32, y: i32) -> Rect {
        Rect::new(self.x + x, self.y + y, self.w, self.h)
    }

    pub fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    pub fn intersect(&self, other: Rect) -> Rect {
        let (x, y) = (self.x.max(other.x), self.y.max(other.y));

        Rect::new(
            x,
            y,
            (self.right().min(other.right()) - x).max(0),
            (self.bottom().min(other.bottom()) - y).max(0),
        )
    }

    pub fn union(&self, other: Rect) -> Rect {
        if self.is_empty() {
            return other;
        }

        if other.is_empty() {
            return *self;
        }

        let (x, y) = (self.x.min(other.x), self.y.min(other.y));

        Rect::new(
            x,
            y,
            self.right().max(other.right()) - x,
            self.bottom().max(other.bottom()) - y,
        )
    }

    pub fn inset(&self, by: i32) -> Rect {
        Rect::new(self.x + by, self.y + by, self.w - 2 * by, self.h - 2 * by)
    }

    /// Cuts a part off this rect and returns it.
    pub fn cut_top(&mut self, h: i32) -> Rect {
        let h = h.clamp(0, self.h.max(0));
        let part = Rect::new(self.x, self.y, self.w, h);
        self.y += h;
        self.h -= h;

        part
    }

    pub fn cut_bottom(&mut self, h: i32) -> Rect {
        let h = h.clamp(0, self.h.max(0));
        self.h -= h;

        Rect::new(self.x, self.y + self.h, self.w, h)
    }

    pub fn cut_left(&mut self, w: i32) -> Rect {
        let w = w.clamp(0, self.w.max(0));
        let part = Rect::new(self.x, self.y, w, self.h);
        self.x += w;
        self.w -= w;

        part
    }

    pub fn cut_right(&mut self, w: i32) -> Rect {
        let w = w.clamp(0, self.w.max(0));
        self.w -= w;

        Rect::new(self.x + self.w, self.y, w, self.h)
    }
}

pub const fn rgb(color: u32) -> u32 {
    0xFF00_0000 | color
}

pub const fn with_alpha(color: u32, alpha: u8) -> u32 {
    (color & 0x00FF_FFFF) | (alpha as u32) << 24
}

/// Mixes two colours; `t` = 0 gives `a`, 255 gives `b`.
pub fn mix(a: u32, b: u32, t: u32) -> u32 {
    blend(a | 0xFF00_0000, b, t)
}

#[inline(always)]
fn blend(dst: u32, src: u32, alpha: u32) -> u32 {
    // Two channels at a time; 0..=256 makes the division a shift.
    let a = alpha + (alpha >> 7);
    let rb = dst & 0x00FF_00FF;
    let g = dst & 0x0000_FF00;
    let src_rb = src & 0x00FF_00FF;
    let src_g = src & 0x0000_FF00;
    let rb = (rb * (256 - a) + src_rb * a) >> 8 & 0x00FF_00FF;
    let g = (g * (256 - a) + src_g * a) >> 8 & 0x0000_FF00;

    0xFF00_0000 | rb | g
}

pub struct Image {
    pub width: i32,
    pub height: i32,
    /// Straight (not premultiplied) alpha.
    pub pixels: Vec<u32>,
}

/// Holds a few rows of the window at a time. Such a band fits into the cache of the processor, which
/// makes drawing faster than into a picture of the whole window, and costs less memory.
#[derive(Default)]
pub struct Canvas {
    pixels: Vec<u32>,
    width: i32,
    height: i32,
    band: Rect,
    clip: Rect,
    /// Text colour and its coverage curve, for the last few colours.
    curves: Vec<(u32, [u8; 256])>,
    cover: Vec<f32>,
}

impl Canvas {
    pub fn resize(&mut self, width: i32, height: i32) {
        self.width = width.max(1);
        self.height = height.max(1);
        self.set_band(0, 0);
    }

    /// Moves the band to the rows from `y` on. Drawing changes only pixels inside the band.
    pub fn set_band(&mut self, y: i32, rows: i32) {
        self.band = Rect::new(0, y, self.width, rows).intersect(self.bounds());
        self.pixels
            .resize((self.width * self.band.h) as usize, 0xFF00_0000);
        self.clip = self.band;
    }

    pub fn band(&self) -> Rect {
        self.band
    }

    pub fn bounds(&self) -> Rect {
        Rect::new(0, 0, self.width, self.height)
    }

    /// The pixels of the band.
    pub fn pixels(&self) -> &[u32] {
        &self.pixels
    }

    pub fn clip(&self) -> Rect {
        self.clip
    }

    /// Limits drawing to a part of the current clip. Returns the old one, for `set_clip`.
    pub fn push_clip(&mut self, rect: Rect) -> Rect {
        let old = self.clip;
        self.clip = old.intersect(rect);

        old
    }

    pub fn set_clip(&mut self, clip: Rect) {
        self.clip = clip.intersect(self.band);
    }

    fn row(&mut self, y: i32, x: i32, w: i32) -> &mut [u32] {
        let start = ((y - self.band.y) * self.width + x) as usize;
        &mut self.pixels[start..start + w as usize]
    }

    pub fn fill(&mut self, rect: Rect, color: u32) {
        let r = rect.intersect(self.clip);
        let alpha = color >> 24;

        if r.is_empty() || alpha == 0 {
            return;
        }

        for y in r.y..r.bottom() {
            let row = self.row(y, r.x, r.w);

            if alpha == 255 {
                row.fill(color);
            } else {
                row.iter_mut().for_each(|p| *p = blend(*p, color, alpha));
            }
        }
    }

    /// The one pixel wide frame inside `rect`.
    pub fn frame(&mut self, rect: Rect, color: u32) {
        let mut r = rect;
        let lines = [r.cut_top(1), r.cut_bottom(1), r.cut_left(1), r.cut_right(1)];
        lines.into_iter().for_each(|line| self.fill(line, color));
    }

    pub fn fill_round(&mut self, rect: Rect, radius: f32, color: u32) {
        self.round(rect, radius, None, color);
    }

    /// A soft shadow around a rounded box, `size` pixels wide.
    pub fn shadow(&mut self, rect: Rect, radius: f32, size: f32, color: u32) {
        let reach = size.ceil() as i32;
        let around = Rect::new(
            rect.x - reach,
            rect.y - reach,
            rect.w + 2 * reach,
            rect.h + 2 * reach,
        );
        let r = around.intersect(self.clip);
        let (half_w, half_h) = (rect.w as f32 / 2.0, rect.h as f32 / 2.0);
        let alpha = (color >> 24) as f32;

        if r.is_empty() {
            return;
        }

        for y in r.y..r.bottom() {
            let py = (y as f32 + 0.5 - rect.y as f32 - half_h).abs() - (half_h - radius);

            for (i, pixel) in self.row(y, r.x, r.w).iter_mut().enumerate() {
                let px = ((r.x + i as i32) as f32 + 0.5 - rect.x as f32 - half_w).abs() - (half_w - radius);

                // The box itself covers the middle.
                if px <= 0.0 && py <= 0.0 {
                    continue;
                }

                let (px, py) = (px.max(0.0), py.max(0.0));
                let distance = (px * px + py * py).sqrt() - radius;
                let near = 1.0 - (distance / size).clamp(0.0, 1.0);
                *pixel = blend(*pixel, color, (alpha * near * near) as u32);
            }
        }
    }

    pub fn stroke_round(&mut self, rect: Rect, radius: f32, width: f32, color: u32) {
        self.round(rect, radius, Some(width), color);
    }

    fn round(&mut self, rect: Rect, radius: f32, stroke: Option<f32>, color: u32) {
        let r = rect.intersect(self.clip);

        if r.is_empty() {
            return;
        }

        let alpha = (color >> 24) as f32;
        let (half_w, half_h) = (rect.w as f32 / 2.0, rect.h as f32 / 2.0);
        let radius = radius.min(half_w).min(half_h);
        let edge = radius.ceil() as i32 + stroke.map_or(0, |s| s.ceil() as i32);

        for y in r.y..r.bottom() {
            let py = (y as f32 + 0.5 - rect.y as f32 - half_h).abs() - (half_h - radius);
            let inner_row = y >= rect.y + edge && y < rect.bottom() - edge;

            for x in r.x..r.right() {
                let inner = x >= rect.x + edge && x < rect.right() - edge;

                // Far from the edge every pixel is the same.
                if inner && (inner_row || stroke.is_none()) {
                    if stroke.is_none() {
                        let run = r.right().min(rect.right() - edge) - x;
                        self.fill(Rect::new(x, y, 1, 1).union(Rect::new(x, y, run, 1)), color);
                        self.round_tail(rect, (x + run, y), (half_w, half_h, radius), color);
                    }

                    if stroke.is_none() {
                        break;
                    }

                    continue;
                }

                let cover = coverage(rect, x, py, (half_w, radius), stroke);

                if cover > 0.0 {
                    let pixel = &mut self.row(y, x, 1)[0];
                    *pixel = blend(*pixel, color, (alpha * cover + 0.5) as u32);
                }
            }
        }
    }

    /// The right end of a filled row, after its solid middle.
    fn round_tail(&mut self, rect: Rect, from: (i32, i32), shape: (f32, f32, f32), color: u32) {
        let (half_w, half_h, radius) = shape;
        let y = from.1;
        let py = (y as f32 + 0.5 - rect.y as f32 - half_h).abs() - (half_h - radius);

        for x in from.0..rect.right().min(self.clip.right()) {
            let cover = coverage(rect, x, py, (half_w, radius), None);

            if cover > 0.0 {
                let pixel = &mut self.row(y, x, 1)[0];
                *pixel = blend(*pixel, color, ((color >> 24) as f32 * cover + 0.5) as u32);
            }
        }
    }

    /// Draws glyph coverage with the contrast that DirectWrite uses, so that light text on a dark
    /// background does not look bold and dark text on a light one does not look thin.
    pub fn mask(&mut self, x: i32, y: i32, w: i32, h: i32, mask: &[u8], color: u32) {
        let r = Rect::new(x, y, w, h).intersect(self.clip);

        if r.is_empty() {
            return;
        }

        let index = self.curve(color);
        let curve = self.curves[index].1;

        for row in r.y..r.bottom() {
            let from = ((row - y) * w + r.x - x) as usize;
            let source = &mask[from..from + r.w as usize];

            for (pixel, &m) in self.row(row, r.x, r.w).iter_mut().zip(source) {
                if m != 0 {
                    *pixel = blend(*pixel, color, curve[m as usize] as u32);
                }
            }
        }
    }

    fn curve(&mut self, color: u32) -> usize {
        if let Some(i) = self.curves.iter().position(|c| c.0 == color) {
            return i;
        }

        if self.curves.len() >= 64 {
            self.curves.clear();
        }

        self.curves.push((color, text_curve(color)));

        self.curves.len() - 1
    }

    pub fn image(&mut self, x: i32, y: i32, image: &Image) {
        let r = Rect::new(x, y, image.width, image.height).intersect(self.clip);

        if r.is_empty() {
            return;
        }

        for row in r.y..r.bottom() {
            let from = ((row - y) * image.width + r.x - x) as usize;
            let source = &image.pixels[from..from + r.w as usize];

            for (pixel, &color) in self.row(row, r.x, r.w).iter_mut().zip(source) {
                *pixel = blend(*pixel, color, color >> 24);
            }
        }
    }

    /// Fills polygons with smooth edges. Where polygons with the same direction overlap they add up
    /// to one shape.
    pub fn polygons(&mut self, polygons: &[Vec<(f32, f32)>], color: u32) {
        let points = || polygons.iter().flatten();
        let min_x = points().map(|p| p.0).fold(f32::MAX, f32::min).floor().max(-1e6);
        let max_x = points().map(|p| p.0).fold(f32::MIN, f32::max).ceil().min(1e6);
        let min_y = points().map(|p| p.1).fold(f32::MAX, f32::min).floor().max(-1e6);
        let max_y = points().map(|p| p.1).fold(f32::MIN, f32::max).ceil().min(1e6);

        if min_x > max_x || points().any(|p| !p.0.is_finite() || !p.1.is_finite()) {
            return;
        }

        let shape = Rect::new(
            min_x as i32,
            min_y as i32,
            (max_x - min_x) as i32 + 1,
            (max_y - min_y) as i32 + 1,
        );
        let r = shape.intersect(self.clip);

        if r.is_empty() {
            return;
        }

        let stride = r.w as usize + 2;
        let mut cover = std::mem::take(&mut self.cover);
        cover.clear();
        cover.resize(stride * r.h as usize, 0.0);

        for polygon in polygons {
            for (i, &a) in polygon.iter().enumerate() {
                let b = polygon[(i + 1) % polygon.len()];
                let shift = |p: (f32, f32)| (p.0 - r.x as f32, p.1 - r.y as f32);
                edge(&mut cover, stride, r.w, r.h, shift(a), shift(b));
            }
        }

        let alpha = (color >> 24) as f32;

        for y in 0..r.h {
            let mut sum = 0.0;
            let line = &cover[y as usize * stride..(y as usize + 1) * stride];

            for (pixel, delta) in self.row(r.y + y, r.x, r.w).iter_mut().zip(line) {
                sum += delta;
                let c = sum.abs().min(1.0);

                if c > 0.003 {
                    *pixel = blend(*pixel, color, (alpha * c + 0.5) as u32);
                }
            }
        }

        self.cover = cover;
    }

    /// A line through all points, with round corners and ends.
    pub fn polyline(&mut self, points: &[(f32, f32)], width: f32, color: u32) {
        let half = width / 2.0;
        let mut shapes = Vec::new();

        for pair in points.windows(2) {
            let ((ax, ay), (bx, by)) = (pair[0], pair[1]);
            let length = ((bx - ax).powi(2) + (by - ay).powi(2)).sqrt();

            if length < 0.01 {
                continue;
            }

            let (nx, ny) = (-(by - ay) / length * half, (bx - ax) / length * half);
            shapes.push(vec![
                (ax + nx, ay + ny),
                (ax - nx, ay - ny),
                (bx - nx, by - ny),
                (bx + nx, by + ny),
            ]);
        }

        if width > 1.6 {
            shapes.extend(points.iter().map(|p| ring(*p, half)));
        }

        // Every shape turns the same way, so overlaps add up instead of cancelling out.
        for shape in &mut shapes {
            let area: f32 = (0..shape.len())
                .map(|i| {
                    let (a, b) = (shape[i], shape[(i + 1) % shape.len()]);
                    a.0 * b.1 - b.0 * a.1
                })
                .sum();

            if area < 0.0 {
                shape.reverse();
            }
        }

        self.polygons(&shapes, color);
    }

    pub fn circle(&mut self, center: (f32, f32), radius: f32, color: u32) {
        self.polygons(&[ring(center, radius)], color);
    }
}

fn ring(center: (f32, f32), radius: f32) -> Vec<(f32, f32)> {
    let steps = (radius * 3.0).clamp(12.0, 90.0) as usize;

    (0..steps)
        .map(|i| {
            let angle = i as f32 / steps as f32 * std::f32::consts::TAU;
            (center.0 + angle.cos() * radius, center.1 + angle.sin() * radius)
        })
        .collect()
}

/// How much of a pixel lies inside a rounded rect (or on its frame).
fn coverage(rect: Rect, x: i32, py: f32, shape: (f32, f32), stroke: Option<f32>) -> f32 {
    let (half_w, radius) = shape;
    let px = (x as f32 + 0.5 - rect.x as f32 - half_w).abs() - (half_w - radius);
    let outside = (px.max(0.0).powi(2) + py.max(0.0).powi(2)).sqrt() + px.max(py).min(0.0);
    let distance = radius - outside;
    let outer = (distance + 0.5).clamp(0.0, 1.0);

    match stroke {
        Some(width) => outer - (distance - width + 0.5).clamp(0.0, 1.0),
        None => outer,
    }
}

/// Adds the signed area that an edge covers, per pixel, as differences along the row.
fn edge(cover: &mut [f32], stride: usize, width: i32, height: i32, a: (f32, f32), b: (f32, f32)) {
    let (direction, top, bottom) = if a.1 < b.1 { (1.0, a, b) } else { (-1.0, b, a) };

    if top.1 == bottom.1 {
        return;
    }

    let slope = (bottom.0 - top.0) / (bottom.1 - top.1);
    let from = top.1.max(0.0);
    let to = bottom.1.min(height as f32);
    let mut y = from.floor() as i32;

    while (y as f32) < to && y < height {
        let y0 = (y as f32).max(from);
        let y1 = ((y + 1) as f32).min(to);
        let dy = y1 - y0;

        if dy > 0.0 {
            let line = &mut cover[y as usize * stride..(y as usize + 1) * stride];
            let xa = (top.0 + (y0 - top.1) * slope).clamp(0.0, width as f32);
            let xb = (top.0 + (y1 - top.1) * slope).clamp(0.0, width as f32);
            let (left, right) = (xa.min(xb), xa.max(xb));
            let d = dy * direction;
            let first = left.floor() as usize;
            let last = right.ceil().max(left.floor() + 1.0) as usize;

            if last - first == 1 {
                let middle = (left + right) / 2.0 - first as f32;
                line[first] += d * (1.0 - middle);
                line[first + 1] += d * middle;
            } else {
                let per_x = 1.0 / (right - left);
                let mut before = 0.0;

                for (x, delta) in line.iter_mut().enumerate().take(last + 1).skip(first) {
                    // The part of the pixel row that lies right of the edge, up to the end of this pixel.
                    let filled = |x: f32| {
                        let t = (x - left).clamp(0.0, right - left);
                        t * t * per_x / 2.0 + (x - right).max(0.0)
                    };
                    let area = filled(x as f32 + 1.0) - filled(x as f32);
                    *delta += d * (area - before);
                    before = area;
                }
            }
        }

        y += 1;
    }
}

/// The curve of DirectWrite: more contrast for dark text, then a gamma of 1.8.
fn text_curve(color: u32) -> [u8; 256] {
    let channel = |shift: u32| (color >> shift & 255) as f32 / 255.0;
    let light = channel(16) * 0.30 + channel(8) * 0.59 + channel(0) * 0.11;
    let contrast = (4.0 * (0.75 - light)).clamp(0.0, 1.0);
    let g = [0.1469, -0.8911, 1.4644, -0.3234];
    let strength = (color >> 24) as f32 / 255.0;

    std::array::from_fn(|i| {
        let a = i as f32 / 255.0;
        let a = a * (contrast + 1.0) / (a * contrast + 1.0);
        let a = a + a * (1.0 - a) * ((g[0] * light + g[1]) * a + (g[2] * light + g[3]));

        (a.clamp(0.0, 1.0) * strength * 255.0 + 0.5) as u8
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canvas() -> Canvas {
        let mut canvas = Canvas::default();
        canvas.resize(40, 30);
        canvas.set_band(0, 30);

        canvas
    }

    fn at(canvas: &Canvas, x: i32, y: i32) -> u32 {
        canvas.pixels()[(y * 40 + x) as usize] & 0xFF
    }

    #[test]
    fn drawing_stays_inside_the_clip() {
        let mut c = canvas();
        c.push_clip(Rect::new(5, 5, 4, 4));
        c.fill(Rect::new(-10, -10, 100, 100), rgb(0xFFFFFF));
        c.polygons(
            &[vec![(-50.0, -50.0), (90.0, -50.0), (90.0, 90.0), (-50.0, 90.0)]],
            rgb(0xFFFFFF),
        );
        c.fill_round(Rect::new(-5, -5, 60, 60), 4.0, rgb(0xFFFFFF));
        let lit = c.pixels().iter().filter(|p| **p & 0xFFFFFF != 0).count();
        assert_eq!(lit, 16);
    }

    #[test]
    fn polygon_edges_cover_partly() {
        let mut c = canvas();
        c.polygons(
            &[vec![(2.5, 2.0), (6.0, 2.0), (6.0, 6.0), (2.5, 6.0)]],
            rgb(0xFFFFFF),
        );
        assert!((120..136).contains(&at(&c, 2, 3)), "{}", at(&c, 2, 3));
        assert_eq!(
            (at(&c, 1, 3), at(&c, 3, 3), at(&c, 5, 3), at(&c, 6, 3)),
            (0, 255, 255, 0)
        );
    }

    #[test]
    fn a_circle_has_the_right_area() {
        let mut c = canvas();
        c.circle((20.0, 15.0), 10.0, rgb(0xFFFFFF));
        let area: f32 = c.pixels().iter().map(|p| (p & 0xFF) as f32 / 255.0).sum();
        assert!((area - 314.0).abs() < 8.0, "{area}");
    }

    #[test]
    fn round_corners_are_cut_and_the_middle_is_solid() {
        let mut c = canvas();
        c.fill_round(Rect::new(2, 2, 30, 20), 6.0, rgb(0xFFFFFF));
        assert_eq!(
            (at(&c, 2, 2), at(&c, 31, 2), at(&c, 2, 21), at(&c, 31, 21)),
            (0, 0, 0, 0)
        );
        assert_eq!(
            (at(&c, 17, 2), at(&c, 2, 12), at(&c, 31, 12), at(&c, 17, 12)),
            (255, 255, 255, 255)
        );

        let mut c = canvas();
        c.stroke_round(Rect::new(2, 2, 30, 20), 6.0, 1.0, rgb(0xFFFFFF));
        assert_eq!((at(&c, 17, 2), at(&c, 2, 12), at(&c, 17, 12)), (255, 255, 0));
    }

    #[test]
    fn overlapping_line_segments_do_not_cancel_out() {
        let mut c = canvas();
        c.polyline(
            &[(5.0, 5.0), (20.0, 5.0), (5.0, 5.0), (5.0, 20.0)],
            4.0,
            rgb(0xFFFFFF),
        );
        assert_eq!((at(&c, 10, 5), at(&c, 5, 5), at(&c, 5, 12)), (255, 255, 255));
    }

    #[test]
    fn an_image_outside_the_clip_draws_nothing() {
        let image = Image {
            width: 4,
            height: 3,
            pixels: vec![rgb(0xFFFFFF); 12],
        };
        let mut c = canvas();
        c.push_clip(Rect::new(10, 0, 5, 30));
        c.image(2, 2, &image);
        c.image(20, 2, &image);
        c.image(10, 40, &image);
        assert!(c.pixels().iter().all(|p| p & 0xFFFFFF == 0));
        c.image(8, 2, &image);
        assert_eq!((at(&c, 9, 2), at(&c, 10, 2), at(&c, 12, 2)), (0, 255, 0));
    }

    #[test]
    fn a_band_has_only_its_rows() {
        let mut canvas = Canvas::default();
        canvas.resize(4, 10);
        canvas.set_band(6, 100);
        assert_eq!(canvas.band(), Rect::new(0, 6, 4, 4));
        canvas.fill(Rect::new(1, 0, 1, 8), rgb(0xFFFFFF));
        let lit: Vec<usize> = (0..16).filter(|i| canvas.pixels()[*i] & 1 == 1).collect();
        assert_eq!(lit, [1, 5]);
    }
}
