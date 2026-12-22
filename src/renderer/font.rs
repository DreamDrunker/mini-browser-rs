use fontdb::{Database, Family, Query, Style, Weight};
use fontdue::{Font, FontSettings};

use crate::{
    css::{FontStyle, FontWeight},
    layout::{TextMeasurer, TextMetrics},
};

pub struct FontEngine {
    regular: Font,
    bold: Option<Font>,
    italic: Option<Font>,
    bold_italic: Option<Font>,
    fallback: Option<Font>,
}

impl FontEngine {
    pub fn load_system() -> Result<Self, String> {
        let mut db = Database::new();
        db.load_system_fonts();

        let sans = &[
            Family::SansSerif,
            Family::Name("Helvetica"),
            Family::Name("DejaVu Sans"),
        ];
        let cjk = &[
            Family::Name("PingFang SC"),
            Family::Name("Hiragino Sans GB"),
            Family::Name("Microsoft YaHei"),
            Family::Name("Noto Sans CJK SC"),
            Family::Name("Arial Unicode MS"),
        ];

        let regular = load_face(&db, sans, Weight::NORMAL, Style::Normal)
            .ok_or_else(|| "no usable system sans-serif font found".to_string())?;
        let bold = load_face(&db, sans, Weight::BOLD, Style::Normal);
        let italic = load_face(&db, sans, Weight::NORMAL, Style::Italic);
        let bold_italic = load_face(&db, sans, Weight::BOLD, Style::Italic);
        let fallback = load_face(&db, cjk, Weight::NORMAL, Style::Normal);

        Ok(Self {
            regular,
            bold,
            italic,
            bold_italic,
            fallback,
        })
    }
    pub(super) fn font_for(&self, ch: char, weight: FontWeight, style: FontStyle) -> &Font {
        let primary = self.style_font(weight, style);
        if primary.lookup_glyph_index(ch) != 0 {
            return primary;
        }
        self.fallback
            .as_ref()
            .filter(|fb| fb.lookup_glyph_index(ch) != 0)
            .unwrap_or(primary)
    }
    pub(super) fn line_metrics(
        &self,
        font_size: f32,
        weight: FontWeight,
        style: FontStyle,
    ) -> (f32, f32) {
        let font = self.style_font(weight, style);
        match font.horizontal_line_metrics(font_size) {
            Some(m) => (m.ascent, -m.descent),
            None => (font_size * 0.8, font_size * 0.2),
        }
    }
    fn style_font(&self, weight: FontWeight, style: FontStyle) -> &Font {
        match (weight, style) {
            (FontWeight::Bold, FontStyle::Italic) => self.bold_italic.as_ref(),
            (FontWeight::Bold, FontStyle::Normal) => self.bold.as_ref(),
            (FontWeight::Normal, FontStyle::Italic) => self.italic.as_ref(),
            (FontWeight::Normal, FontStyle::Normal) => None,
        }
        .unwrap_or(&self.regular)
    }
}

fn load_face(db: &Database, families: &[Family<'_>], weight: Weight, style: Style) -> Option<Font> {
    let id = db.query(&Query {
        families,
        weight,
        style,
        ..Query::default()
    })?;
    db.with_face_data(id, |bytes, face_index| {
        let settings = FontSettings {
            collection_index: face_index,
            ..FontSettings::default()
        };
        Font::from_bytes(bytes, settings).ok()
    })
    .flatten()
}

impl TextMeasurer for FontEngine {
    fn measure(
        &self,
        text: &str,
        font_size: f32,
        weight: FontWeight,
        style: FontStyle,
    ) -> TextMetrics {
        let (ascent, descent) = self.line_metrics(font_size, weight, style);
        let width = text
            .chars()
            .map(|ch| {
                self.font_for(ch, weight, style)
                    .metrics(ch, font_size)
                    .advance_width
            })
            .sum();
        TextMetrics {
            width,
            ascent,
            descent,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 验证系统字体发现、真实比例字宽测算（宽字大于窄字、大字号大于小字号）与中文回退。
    #[test]
    fn loads_system_fonts_and_measures_ascii_and_cjk() {
        let fonts = FontEngine::load_system().expect("system font should load");

        let narrow = fonts.measure("iiii", 16.0, FontWeight::Normal, FontStyle::Normal);
        let wide = fonts.measure("WWWW", 16.0, FontWeight::Normal, FontStyle::Normal);
        let large = fonts.measure("WWWW", 32.0, FontWeight::Bold, FontStyle::Italic);
        let cjk = fonts.measure("你好世界", 16.0, FontWeight::Normal, FontStyle::Normal);

        assert!(narrow.width > 0.0 && wide.width > narrow.width);
        assert!(large.width > wide.width);
        assert!(narrow.ascent > 0.0 && narrow.descent > 0.0);
        assert!(cjk.width > 0.0);
    }
}
