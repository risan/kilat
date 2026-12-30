//! Colours as 0xRRGGBB, and the theme colours of Office files.

use super::xml::{Node, Tree};

/// Colours in the order of the theme file: dk1, lt1, dk2, lt2, accent1 to 6, hlink, folHlink.
pub struct Theme {
    pub colors: [u32; 12],
    pub major_font: String,
    pub minor_font: String,
}

const NAMES: [&str; 12] = [
    "dk1", "lt1", "dk2", "lt2", "accent1", "accent2", "accent3", "accent4", "accent5", "accent6", "hlink",
    "folHlink",
];

impl Default for Theme {
    fn default() -> Theme {
        Theme {
            colors: [
                0x000000, 0xFFFFFF, 0x44546A, 0xE7E6E6, 0x4472C4, 0xED7D31, 0xA5A5A5, 0xFFC000, 0x5B9BD5,
                0x70AD47, 0x0563C1, 0x954F72,
            ],
            major_font: String::new(),
            minor_font: String::new(),
        }
    }
}

impl Theme {
    pub fn read(tree: &Tree) -> Theme {
        let mut theme = Theme::default();
        let Some(elements) = tree.root().and_then(|root| root.child("themeElements")) else {
            return theme;
        };

        if let Some(scheme) = elements.child("clrScheme") {
            for node in scheme.children() {
                let slot = NAMES.iter().position(|name| *name == node.name());
                let color = node
                    .children()
                    .next()
                    .and_then(|color| theme.drawing_color(color));
                if let (Some(slot), Some(color)) = (slot, color) {
                    theme.colors[slot] = color;
                }
            }
        }

        if let Some(fonts) = elements.child("fontScheme") {
            let latin = |kind: &str| {
                let face = fonts.child(kind)?.child("latin")?.attr("typeface")?;
                Some(face.to_string())
            };
            theme.major_font = latin("majorFont").unwrap_or_default();
            theme.minor_font = latin("minorFont").unwrap_or_default();
        }

        theme
    }

    /// Default colour of the n-th series or pie slice. After six it varies the brightness.
    pub fn accent(&self, index: usize) -> u32 {
        let color = self.colors[4 + index % 6];
        let (factor, offset) = match index / 6 % 6 {
            0 => return color,
            1 => (0.6, 0.0),
            2 => (0.8, 0.2),
            3 => (0.8, 0.0),
            4 => (0.6, 0.4),
            _ => (0.5, 0.0),
        };

        with_luminance(color, |luminance| luminance * factor + offset)
    }

    /// The colour that fills the shape or line `parent`. Of a gradient it is the first one.
    pub fn fill_color(&self, parent: Node) -> Option<u32> {
        let color = match parent.child("solidFill") {
            Some(fill) => fill.children().next()?,
            None => parent.child("gradFill")?.find("gs")?.children().next()?,
        };

        self.drawing_color(color)
    }

    /// Reads an element such as `srgbClr` or `schemeClr`.
    fn drawing_color(&self, node: Node) -> Option<u32> {
        let mut color = match node.name() {
            "srgbClr" => parse_hex(node.val()?)?,
            "sysClr" => node
                .attr("lastClr")
                .and_then(parse_hex)
                .unwrap_or(match node.val() {
                    Some("window") => 0xFFFFFF,
                    _ => 0,
                }),
            "schemeClr" => {
                let name = match node.val()? {
                    "tx1" => "dk1",
                    "bg1" => "lt1",
                    "tx2" => "dk2",
                    "bg2" => "lt2",
                    name => name,
                };
                self.colors[NAMES.iter().position(|known| *known == name)?]
            }
            "prstClr" => match node.val()? {
                "green" => 0x008000,
                name => named(name)?,
            },
            _ => return None,
        };

        for change in node.children() {
            let amount = change.number::<f64>("val").unwrap_or(0.0) / 100_000.0;
            color = match change.name() {
                "lumMod" => with_luminance(color, |luminance| luminance * amount),
                "lumOff" => with_luminance(color, |luminance| luminance + amount),
                "shade" => mix(0x000000, color, amount),
                "tint" => mix(0xFFFFFF, color, amount),
                _ => color,
            };
        }

        Some(color)
    }
}

pub fn parse_hex(text: &str) -> Option<u32> {
    let digits = text.strip_prefix('#').unwrap_or(text);
    // Eight digits start with the alpha value, which Office itself ignores.
    let digits = if digits.len() == 8 {
        digits.get(2..)?
    } else {
        digits
    };
    if digits.len() != 6 {
        return None;
    }

    u32::from_str_radix(digits, 16).ok()
}

/// The colour names that Word uses for highlights, and DrawingML for presets.
pub fn named(name: &str) -> Option<u32> {
    Some(match name {
        "black" => 0x000000,
        "white" => 0xFFFFFF,
        "red" => 0xFF0000,
        "green" => 0x00FF00,
        "blue" => 0x0000FF,
        "yellow" => 0xFFFF00,
        "cyan" => 0x00FFFF,
        "magenta" => 0xFF00FF,
        "gray" => 0x808080,
        "orange" => 0xFFA500,
        "purple" => 0x800080,
        "darkBlue" => 0x000080,
        "darkCyan" => 0x008080,
        "darkGreen" => 0x008000,
        "darkMagenta" => 0x800080,
        "darkRed" => 0x800000,
        "darkYellow" => 0x808000,
        "darkGray" => 0x808080,
        "lightGray" => 0xC0C0C0,
        _ => return None,
    })
}

/// `amount` of `over` on top of `under`.
pub fn mix(under: u32, over: u32, amount: f64) -> u32 {
    let channel = |shift: u32| {
        let low = f64::from(under >> shift & 0xFF);
        let high = f64::from(over >> shift & 0xFF);
        ((low + (high - low) * amount).round().clamp(0.0, 255.0) as u32) << shift
    };

    channel(16) | channel(8) | channel(0)
}

/// The `tint` of a spreadsheet colour: below zero darker, above zero lighter.
pub fn tint(color: u32, tint: f64) -> u32 {
    if tint == 0.0 || !tint.is_finite() {
        return color;
    }

    with_luminance(color, |luminance| {
        if tint < 0.0 {
            luminance * (1.0 + tint)
        } else {
            luminance * (1.0 - tint) + tint
        }
    })
}

fn with_luminance(color: u32, change: impl Fn(f64) -> f64) -> u32 {
    let [red, green, blue] = [16, 8, 0].map(|shift: u32| f64::from(color >> shift & 0xFF) / 255.0);
    let max = red.max(green).max(blue);
    let min = red.min(green).min(blue);
    let range = max - min;
    let luminance = (max + min) / 2.0;
    let hue = if range == 0.0 {
        0.0
    } else if max == red {
        ((green - blue) / range).rem_euclid(6.0)
    } else if max == green {
        (blue - red) / range + 2.0
    } else {
        (red - green) / range + 4.0
    };
    let saturation = if range == 0.0 {
        0.0
    } else {
        range / (1.0 - (2.0 * luminance - 1.0).abs())
    };

    let luminance = change(luminance).clamp(0.0, 1.0);
    let chroma = (1.0 - (2.0 * luminance - 1.0).abs()) * saturation.min(1.0);
    let second = chroma * (1.0 - (hue % 2.0 - 1.0).abs());
    let base = luminance - chroma / 2.0;
    let (red, green, blue) = match hue as u32 {
        0 => (chroma, second, 0.0),
        1 => (second, chroma, 0.0),
        2 => (0.0, chroma, second),
        3 => (0.0, second, chroma),
        4 => (second, 0.0, chroma),
        _ => (chroma, 0.0, second),
    };
    let byte = |value: f64| ((value + base) * 255.0).round().clamp(0.0, 255.0) as u32;

    byte(red) << 16 | byte(green) << 8 | byte(blue)
}
