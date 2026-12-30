//! Text with DirectWrite: finds fonts, shapes text and keeps the drawn glyphs in memory.

use kilat_core::canvas::Canvas;
use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use unicode_segmentation::UnicodeSegmentation;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::DirectWrite::*;
use windows::core::{BOOL, HSTRING, IUnknown, Interface, Ref, Result, implement, w};

const MAX_GLYPH_BYTES: usize = 6 << 20;
const MAX_SHAPED: usize = 8192;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Family {
    Mono,
    Ui,
    Serif,
    Icons,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Font(u16);

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct FontKey {
    family: Family,
    size: u32,
    bold: bool,
    italic: bool,
}

struct FontData {
    face: u16,
    px: f32,
    ascent: f32,
    descent: f32,
    glyphs: [u16; 128],
    advances: [f32; 128],
    /// All ASCII characters have the same width.
    fixed: bool,
    format: IDWriteTextFormat,
}

struct Glyph {
    offset: u32,
    left: i16,
    top: i16,
    width: u16,
    height: u16,
}

#[derive(Clone, Copy)]
struct Placed {
    face: u16,
    glyph: u16,
    px: f32,
    x: f32,
    y: f32,
    /// Colour of an emoji layer; None is the text colour.
    color: Option<u32>,
}

/// Text that is not plain ASCII, after fallback fonts and shaping.
struct Shaped {
    glyphs: Vec<Placed>,
    width: f32,
}

pub struct TextEngine {
    factory: IDWriteFactory4,
    fonts: Vec<FontData>,
    by_key: HashMap<FontKey, Font>,
    faces: Vec<IDWriteFontFace>,
    glyphs: HashMap<(u16, u16, u32, u8), Glyph>,
    pixels: Vec<u8>,
    shaped: HashMap<(Font, Box<str>), Rc<Shaped>>,
    pub mono_family: String,
    /// Grows when all fonts are forgotten. Until then a `Font` stays valid.
    pub generation: u32,
}

/// One piece of a line that is measured and drawn in its own way.
enum Piece<'a> {
    Ascii(&'a str),
    Tab,
    Other(&'a str),
}

fn joins_previous(c: char) -> bool {
    matches!(c as u32, 0x300..=0x36F | 0x200C..=0x200D | 0x20D0..=0x20FF | 0xFE00..=0xFE0F | 0x1F3FB..=0x1F3FF)
}

/// Scripts whose letters change with their neighbours, or that run right to left.
fn needs_context(c: char) -> bool {
    matches!(c as u32, 0x590..=0x109F | 0x1780..=0x18AF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFC | 0x200C..=0x200F)
}

fn next_piece(text: &str) -> Piece<'_> {
    let bytes = text.as_bytes();

    if bytes[0] == b'\t' {
        return Piece::Tab;
    }

    let mut ascii = bytes
        .iter()
        .position(|b| !(0x20..0x80).contains(b))
        .unwrap_or(bytes.len());

    // Control characters have no glyph; they take the place of a blank.
    if ascii == 0 && bytes[0] < 0x20 {
        ascii = 1;
    }

    if ascii > 0 && text[ascii..].chars().next().is_some_and(joins_previous) {
        ascii -= 1;
    }

    if ascii > 0 {
        return Piece::Ascii(&text[..ascii]);
    }

    let run: usize = text
        .chars()
        .take_while(|c| needs_context(*c) || joins_previous(*c))
        .map(char::len_utf8)
        .sum();

    if run > 0 && text.chars().next().is_some_and(needs_context) {
        return Piece::Other(&text[..run]);
    }

    Piece::Other(text.graphemes(true).next().unwrap_or(text))
}

impl TextEngine {
    pub fn new() -> Result<Self> {
        let factory: IDWriteFactory4 = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };

        Ok(Self {
            factory,
            fonts: Vec::new(),
            by_key: HashMap::new(),
            faces: Vec::new(),
            glyphs: HashMap::new(),
            pixels: Vec::new(),
            shaped: HashMap::new(),
            mono_family: String::new(),
            generation: 0,
        })
    }

    /// Forgets all fonts, after the font or the scale of the screen changed.
    pub fn clear(&mut self) {
        self.generation += 1;
        self.fonts.clear();
        self.by_key.clear();
        self.faces.clear();
        self.glyphs.clear();
        self.pixels.clear();
        self.shaped.clear();
    }

    pub fn font(&mut self, family: Family, px: f32, bold: bool, italic: bool) -> Font {
        let key = FontKey {
            family,
            size: (px * 8.0) as u32,
            bold,
            italic,
        };

        if let Some(&font) = self.by_key.get(&key) {
            return font;
        }

        let data = self
            .load_font(family, px, bold, italic)
            .expect("Windows has no usable font");
        let font = Font(self.fonts.len() as u16);
        self.fonts.push(data);
        self.by_key.insert(key, font);

        font
    }

    fn load_font(&mut self, family: Family, px: f32, bold: bool, italic: bool) -> Result<FontData> {
        let mono = [
            self.mono_family.as_str(),
            "Cascadia Mono",
            "Consolas",
            "Courier New",
        ];
        let names: &[&str] = match family {
            Family::Mono => &mono,
            Family::Ui => &["Segoe UI Variable Text", "Segoe UI", "Arial"],
            Family::Serif => &["Cambria", "Times New Roman", "Arial"],
            Family::Icons => &["Segoe Fluent Icons", "Segoe MDL2 Assets", "Arial"],
        };
        let weight = if bold {
            DWRITE_FONT_WEIGHT_SEMI_BOLD
        } else {
            DWRITE_FONT_WEIGHT_NORMAL
        };
        let style = if italic {
            DWRITE_FONT_STYLE_ITALIC
        } else {
            DWRITE_FONT_STYLE_NORMAL
        };

        unsafe {
            let mut collection = None;
            (**self.factory).GetSystemFontCollection(&mut collection, false)?;
            let collection = collection.unwrap();
            let mut found = (0, "Arial");

            for name in names.iter().filter(|n| !n.is_empty()) {
                let (mut index, mut exists) = (0, BOOL(0));
                collection.FindFamilyName(&HSTRING::from(*name), &mut index, &mut exists)?;

                if exists.as_bool() {
                    found = (index, name);
                    break;
                }
            }

            let family = collection.GetFontFamily(found.0)?;
            let face = family
                .GetFirstMatchingFont(weight, DWRITE_FONT_STRETCH_NORMAL, style)?
                .CreateFontFace()?;
            let mut metrics = DWRITE_FONT_METRICS::default();
            face.GetMetrics(&mut metrics);
            let per_em = metrics.designUnitsPerEm as f32;
            let codes: [u32; 128] = std::array::from_fn(|i| if i < 32 || i == 127 { 32 } else { i as u32 });
            let mut glyphs = [0u16; 128];
            face.GetGlyphIndices(codes.as_ptr(), 128, glyphs.as_mut_ptr())?;
            let mut widths = [DWRITE_GLYPH_METRICS::default(); 128];
            face.GetDesignGlyphMetrics(glyphs.as_ptr(), 128, widths.as_mut_ptr(), false)?;
            let fixed = widths.iter().all(|w| w.advanceWidth == widths[0].advanceWidth);
            let mut px = px;

            // Whole pixels per character: every letter looks the same wherever it stands.
            if fixed {
                let advance = widths[0].advanceWidth as f32 / per_em * px;
                px *= advance.round().max(1.0) / advance;
            }

            let scale = px / per_em;
            let mut advances = widths.map(|w| w.advanceWidth as f32 * scale);

            if fixed {
                advances = advances.map(f32::round);
            }

            let format = self.factory.CreateTextFormat(
                &HSTRING::from(found.1),
                None,
                weight,
                style,
                DWRITE_FONT_STRETCH_NORMAL,
                px,
                w!("en-us"),
            )?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;

            Ok(FontData {
                face: face_index(&mut self.faces, &face),
                px,
                ascent: metrics.ascent as f32 * scale,
                descent: metrics.descent as f32 * scale,
                glyphs,
                advances,
                fixed,
                format,
            })
        }
    }

    pub fn ascent(&self, font: Font) -> f32 {
        self.fonts[font.0 as usize].ascent
    }

    pub fn height(&self, font: Font) -> f32 {
        let data = &self.fonts[font.0 as usize];
        data.ascent + data.descent
    }

    /// Where the baseline must be to centre a line of text in a row.
    pub fn baseline(&self, font: Font, top: i32, height: i32) -> i32 {
        let data = &self.fonts[font.0 as usize];
        top + ((height as f32 - data.ascent - data.descent) / 2.0 + data.ascent).round() as i32
    }

    /// The width of a blank, which is the width of every character in a monospaced font.
    pub fn advance(&self, font: Font) -> f32 {
        self.fonts[font.0 as usize].advances[32]
    }

    fn ascii_width(&self, font: Font, text: &str) -> f32 {
        let data = &self.fonts[font.0 as usize];

        if data.fixed {
            return text.len() as f32 * data.advances[32];
        }

        text.bytes().map(|b| data.advances[b as usize]).sum()
    }

    /// The width of `text`. `x` is where it starts, `tab` the distance of tab stops.
    pub fn width_from(&mut self, font: Font, mut text: &str, x: f32, tab: f32) -> f32 {
        let mut at = x;

        while !text.is_empty() {
            let used = match next_piece(text) {
                Piece::Ascii(piece) => {
                    at += self.ascii_width(font, piece);
                    piece.len()
                }
                Piece::Tab => {
                    at = next_tab(at, tab);
                    1
                }
                Piece::Other(piece) => {
                    at += self.shape(font, piece).width;
                    piece.len()
                }
            };
            text = &text[used..];
        }

        at - x
    }

    pub fn width(&mut self, font: Font, text: &str) -> f32 {
        let tab = self.advance(font) * 4.0;
        self.width_from(font, text, 0.0, tab)
    }

    /// The byte offset in `text` nearest to `x`, for a line that starts at 0.
    pub fn offset_at(&mut self, font: Font, text: &str, x: f32, tab: f32) -> usize {
        let mut at = 0.0;
        let mut offset = 0;

        while offset < text.len() {
            let rest = &text[offset..];

            match next_piece(rest) {
                Piece::Ascii(piece) => {
                    let data = &self.fonts[font.0 as usize];

                    if data.fixed {
                        let count = ((x - at) / data.advances[32]).round().max(0.0) as usize;

                        if count < piece.len() {
                            return offset + count;
                        }

                        at += piece.len() as f32 * data.advances[32];
                    } else {
                        for (i, b) in piece.bytes().enumerate() {
                            let width = data.advances[b as usize];

                            if x < at + width / 2.0 {
                                return offset + i;
                            }

                            at += width;
                        }
                    }

                    offset += piece.len();
                }
                Piece::Tab => {
                    let end = next_tab(at, tab);

                    if x < (at + end) / 2.0 {
                        return offset;
                    }

                    at = end;
                    offset += 1;
                }
                Piece::Other(piece) => {
                    let width = self.shape(font, piece).width;

                    if x < at + width {
                        // Inside a shaped word the letters are taken as equally wide.
                        let count = piece.graphemes(true).count();
                        let nearest = ((x - at) / width.max(0.1) * count as f32).round().max(0.0) as usize;

                        return offset
                            + piece
                                .grapheme_indices(true)
                                .nth(nearest)
                                .map_or(piece.len(), |(i, _)| i);
                    }

                    at += width;
                    offset += piece.len();
                }
            }
        }

        text.len()
    }

    /// Draws text and returns the x after it. Text left and right of the clip costs nothing.
    pub fn draw(
        &mut self,
        canvas: &mut Canvas,
        font: Font,
        x: f32,
        baseline: i32,
        text: &str,
        color: u32,
    ) -> f32 {
        let tab = self.advance(font) * 4.0;
        self.draw_tabs(canvas, font, (x, x, tab), baseline, text, color)
    }

    /// `place`: x, the x where the line starts, the distance of tab stops.
    pub fn draw_tabs(
        &mut self,
        canvas: &mut Canvas,
        font: Font,
        place: (f32, f32, f32),
        baseline: i32,
        mut text: &str,
        color: u32,
    ) -> f32 {
        let (mut x, origin, tab) = place;
        let clip = canvas.clip();
        let (left, right) = (clip.x as f32, clip.right() as f32);

        while !text.is_empty() {
            let used = match next_piece(text) {
                Piece::Ascii(piece) => {
                    let data = &self.fonts[font.0 as usize];
                    let (face, px, fixed, advance) = (data.face, data.px, data.fixed, data.advances[32]);
                    let mut skip = 0;
                    let mut at = x;

                    if fixed && x < left - advance {
                        skip = (((left - x) / advance) as usize)
                            .saturating_sub(1)
                            .min(piece.len());
                        at += skip as f32 * advance;
                    }

                    for b in piece.bytes().skip(skip) {
                        if at > right {
                            break;
                        }

                        let data = &self.fonts[font.0 as usize];
                        let (glyph, width) = (data.glyphs[b as usize], data.advances[b as usize]);

                        if b > 32 && at + width * 2.0 >= left {
                            self.draw_glyph(canvas, (face, glyph, px), at, baseline as f32, color);
                        }

                        at += width;
                    }

                    x += if fixed {
                        piece.len() as f32 * advance
                    } else {
                        self.ascii_width(font, piece)
                    };
                    piece.len()
                }
                Piece::Tab => {
                    x = origin + next_tab(x - origin, tab);
                    1
                }
                Piece::Other(piece) => {
                    let shaped = self.shape(font, piece);

                    if x + shaped.width >= left && x <= right {
                        for g in &shaped.glyphs {
                            let color = g.color.unwrap_or(color);
                            self.draw_glyph(
                                canvas,
                                (g.face, g.glyph, g.px),
                                x + g.x,
                                baseline as f32 + g.y,
                                color,
                            );
                        }
                    }

                    x += shaped.width;
                    piece.len()
                }
            };
            text = &text[used..];
        }

        x
    }

    /// Draws a single icon in the middle of a rect.
    pub fn draw_icon(
        &mut self,
        canvas: &mut Canvas,
        rect: kilat_core::canvas::Rect,
        icon: char,
        px: f32,
        color: u32,
    ) {
        let font = self.font(Family::Icons, px, false, false);
        let mut buffer = [0; 4];
        let text = icon.encode_utf8(&mut buffer);
        let width = self.width(font, text);
        let x = (rect.x as f32 + (rect.w as f32 - width) / 2.0).round();
        let baseline = self.baseline(font, rect.y, rect.h);
        self.draw(canvas, font, x, baseline, text, color);
    }

    fn draw_glyph(&mut self, canvas: &mut Canvas, what: (u16, u16, f32), x: f32, y: f32, color: u32) {
        let (face, glyph, px) = what;
        let quarter = (x * 4.0).round() as i32;
        let (column, sub) = (quarter.div_euclid(4), quarter.rem_euclid(4) as u8);
        let key = (face, glyph, px.to_bits(), sub);

        if !self.glyphs.contains_key(&key) {
            if self.pixels.len() > MAX_GLYPH_BYTES {
                self.glyphs.clear();
                self.pixels.clear();
            }

            let drawn = self
                .rasterize(face, glyph, px, sub as f32 / 4.0)
                .unwrap_or(Glyph {
                    offset: 0,
                    left: 0,
                    top: 0,
                    width: 0,
                    height: 0,
                });
            self.glyphs.insert(key, drawn);
        }

        let g = &self.glyphs[&key];

        if g.width > 0 {
            let size = g.width as usize * g.height as usize;
            let mask = &self.pixels[g.offset as usize..g.offset as usize + size];
            let (left, top) = (column + g.left as i32, y.round() as i32 + g.top as i32);
            canvas.mask(left, top, g.width as i32, g.height as i32, mask, color);
        }
    }

    fn rasterize(&mut self, face: u16, glyph: u16, px: f32, sub: f32) -> Result<Glyph> {
        let advance = 0.0;
        let offset = DWRITE_GLYPH_OFFSET::default();
        let mut run = DWRITE_GLYPH_RUN {
            fontFace: ManuallyDrop::new(Some(self.faces[face as usize].clone())),
            fontEmSize: px,
            glyphCount: 1,
            glyphIndices: &glyph,
            glyphAdvances: &advance,
            glyphOffsets: &offset,
            isSideways: BOOL(0),
            bidiLevel: 0,
        };

        unsafe {
            let analysis = self.factory.CreateGlyphRunAnalysis(
                &run,
                None,
                DWRITE_RENDERING_MODE1_NATURAL_SYMMETRIC,
                DWRITE_MEASURING_MODE_NATURAL,
                DWRITE_GRID_FIT_MODE_ENABLED,
                DWRITE_TEXT_ANTIALIAS_MODE_GRAYSCALE,
                sub,
                0.0,
            );
            ManuallyDrop::drop(&mut run.fontFace);
            let analysis = analysis?;
            // With grayscale smoothing this texture type has one byte of coverage per pixel.
            let bounds = analysis.GetAlphaTextureBounds(DWRITE_TEXTURE_ALIASED_1x1)?;
            let (width, height) = (bounds.right - bounds.left, bounds.bottom - bounds.top);
            let start = self.pixels.len();

            if width > 0 && height > 0 {
                self.pixels.resize(start + (width * height) as usize, 0);
                let bounds = RECT { ..bounds };
                analysis.CreateAlphaTexture(
                    DWRITE_TEXTURE_ALIASED_1x1,
                    &bounds,
                    &mut self.pixels[start..],
                )?;
            }

            Ok(Glyph {
                offset: start as u32,
                left: bounds.left as i16,
                top: bounds.top as i16,
                width: width.max(0) as u16,
                height: height.max(0) as u16,
            })
        }
    }

    fn shape(&mut self, font: Font, text: &str) -> Rc<Shaped> {
        // The lookup needs an owned key; shaped text is short and rare.
        let key = (font, Box::from(text));

        if let Some(shaped) = self.shaped.get(&key) {
            return shaped.clone();
        }

        if self.shaped.len() > MAX_SHAPED {
            self.shaped.clear();
        }

        let shaped = Rc::new(self.shape_new(font, text).unwrap_or(Shaped {
            glyphs: Vec::new(),
            width: 0.0,
        }));
        self.shaped.insert(key, shaped.clone());

        shaped
    }

    fn shape_new(&mut self, font: Font, text: &str) -> Result<Shaped> {
        let data = &self.fonts[font.0 as usize];
        let units: Vec<u16> = text.encode_utf16().collect();
        let collector = Arc::new(Mutex::new(Vec::new()));

        let (mut width, runs) = unsafe {
            let layout = self.factory.CreateTextLayout(&units, &data.format, 1e6, 1e6)?;
            let mut metrics = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut metrics)?;
            let sink: IDWriteTextRenderer = Collector {
                factory: self.factory.clone(),
                runs: collector.clone(),
            }
            .into();
            layout.Draw(None, &sink, 0.0, 0.0)?;

            (
                metrics.widthIncludingTrailingWhitespace,
                std::mem::take(&mut *collector.lock().unwrap()),
            )
        };

        // Wide characters take exactly two columns, so that text in columns stays aligned.
        if data.fixed && !text.starts_with(needs_context) {
            let advance = data.advances[32];
            width = (width / advance - 0.2).ceil().max(0.0) * advance;
        }

        let glyphs = runs
            .into_iter()
            .map(|r| Placed {
                face: face_index(&mut self.faces, &r.face),
                glyph: r.glyph,
                px: r.px,
                x: r.x,
                y: r.y,
                color: r.color,
            })
            .collect();

        Ok(Shaped { glyphs, width })
    }
}

fn face_index(faces: &mut Vec<IDWriteFontFace>, face: &IDWriteFontFace) -> u16 {
    if let Some(i) = faces.iter().position(|f| f.as_raw() == face.as_raw()) {
        return i as u16;
    }

    faces.push(face.clone());

    (faces.len() - 1) as u16
}

fn next_tab(x: f32, tab: f32) -> f32 {
    ((x / tab + 0.01).floor() + 1.0) * tab
}

struct CollectedGlyph {
    face: IDWriteFontFace,
    glyph: u16,
    px: f32,
    x: f32,
    y: f32,
    color: Option<u32>,
}

/// Receives the glyphs of a text layout instead of drawing them.
#[implement(IDWriteTextRenderer)]
struct Collector {
    factory: IDWriteFactory4,
    runs: Arc<Mutex<Vec<CollectedGlyph>>>,
}

impl Collector {
    /// # Safety
    /// `run` must come from DirectWrite and be valid during the call.
    unsafe fn add(&self, run: &DWRITE_GLYPH_RUN, x: f32, y: f32, color: Option<u32>) {
        let Some(face) = run.fontFace.as_ref() else {
            return;
        };

        let mut at = 0.0;
        let right_to_left = run.bidiLevel % 2 == 1;

        for i in 0..run.glyphCount as usize {
            unsafe {
                let advance = if run.glyphAdvances.is_null() {
                    0.0
                } else {
                    *run.glyphAdvances.add(i)
                };
                let offset = if run.glyphOffsets.is_null() {
                    Default::default()
                } else {
                    *run.glyphOffsets.add(i)
                };
                let shift = if right_to_left {
                    -at - advance - offset.advanceOffset
                } else {
                    at + offset.advanceOffset
                };
                self.runs.lock().unwrap().push(CollectedGlyph {
                    face: face.clone(),
                    glyph: *run.glyphIndices.add(i),
                    px: run.fontEmSize,
                    x: x + shift,
                    y: y - offset.ascenderOffset,
                    color,
                });
                at += advance;
            }
        }
    }
}

impl IDWritePixelSnapping_Impl for Collector_Impl {
    fn IsPixelSnappingDisabled(&self, _: *const c_void) -> Result<BOOL> {
        Ok(BOOL(1))
    }

    fn GetCurrentTransform(&self, _: *const c_void, transform: *mut DWRITE_MATRIX) -> Result<()> {
        unsafe {
            *transform = DWRITE_MATRIX {
                m11: 1.0,
                m22: 1.0,
                ..Default::default()
            }
        };
        Ok(())
    }

    fn GetPixelsPerDip(&self, _: *const c_void) -> Result<f32> {
        Ok(1.0)
    }
}

impl IDWriteTextRenderer_Impl for Collector_Impl {
    fn DrawGlyphRun(
        &self,
        _: *const c_void,
        x: f32,
        _y: f32,
        mode: DWRITE_MEASURING_MODE,
        run: *const DWRITE_GLYPH_RUN,
        description: *const DWRITE_GLYPH_RUN_DESCRIPTION,
        _: Ref<IUnknown>,
    ) -> Result<()> {
        unsafe {
            // Emoji are several glyphs on top of each other, each in its own colour.
            let layers =
                (**self.factory).TranslateColorGlyphRun(x, 0.0, run, Some(description), mode, None, 0);

            let Ok(layers) = layers else {
                self.add(&*run, x, 0.0, None);
                return Ok(());
            };

            while layers.MoveNext()?.as_bool() {
                let layer = &*layers.GetCurrentRun()?;
                let c = layer.runColor;
                let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
                let color = byte(c.a) << 24 | byte(c.r) << 16 | byte(c.g) << 8 | byte(c.b);
                // 0xFFFF means "the colour of the text".
                let color = (layer.paletteIndex != 0xFFFF).then_some(color);
                self.add(
                    &layer.glyphRun,
                    layer.baselineOriginX,
                    layer.baselineOriginY,
                    color,
                );
            }
        }

        Ok(())
    }

    fn DrawUnderline(
        &self,
        _: *const c_void,
        _: f32,
        _: f32,
        _: *const DWRITE_UNDERLINE,
        _: Ref<IUnknown>,
    ) -> Result<()> {
        Ok(())
    }

    fn DrawStrikethrough(
        &self,
        _: *const c_void,
        _: f32,
        _: f32,
        _: *const DWRITE_STRIKETHROUGH,
        _: Ref<IUnknown>,
    ) -> Result<()> {
        Ok(())
    }

    fn DrawInlineObject(
        &self,
        _: *const c_void,
        _: f32,
        _: f32,
        _: Ref<IDWriteInlineObject>,
        _: BOOL,
        _: BOOL,
        _: Ref<IUnknown>,
    ) -> Result<()> {
        Ok(())
    }
}
