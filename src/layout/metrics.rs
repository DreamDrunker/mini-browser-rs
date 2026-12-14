use crate::css::{FontStyle, FontWeight};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextMetrics {
    pub width: f32,
    pub ascent: f32,
    pub descent: f32,
}

impl TextMetrics {
    pub fn line_height(self) -> f32 {
        self.ascent + self.descent
    }
}

pub trait TextMeasurer {
    fn measure(
        &self,
        text: &str,
        font_size: f32,
        weight: FontWeight,
        style: FontStyle,
    ) -> TextMetrics;

    fn space_width(&self, font_size: f32, weight: FontWeight, style: FontStyle) -> f32 {
        self.measure(" ", font_size, weight, style).width
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct MockMeasurer;

impl TextMeasurer for MockMeasurer {
    fn measure(
        &self,
        text: &str,
        font_size: f32,
        _weight: FontWeight,
        _style: FontStyle,
    ) -> TextMetrics {
        TextMetrics {
            width: text.chars().count() as f32 * font_size * 0.5,
            ascent: font_size * 0.8,
            descent: font_size * 0.2,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_ascii_and_unicode_via_trait_object() {
        let measurer: &dyn TextMeasurer = &MockMeasurer;
        let m = measurer.measure("hello", 20.0, FontWeight::Normal, FontStyle::Normal);
        assert_eq!(m.width, 50.0);
        assert_eq!(m.ascent, 16.0);
        assert_eq!(m.descent, 4.0);
        assert_eq!(m.line_height(), 20.0);

        let zh = measurer.measure("你好", 16.0, FontWeight::Bold, FontStyle::Italic);
        assert_eq!(zh.width, 16.0);
        assert_eq!(
            measurer.space_width(16.0, FontWeight::Normal, FontStyle::Normal),
            8.0
        );
    }
}
