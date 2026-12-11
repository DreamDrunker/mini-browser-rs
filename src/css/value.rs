#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Display {
    Block,
    Inline,
    Flex,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontWeight {
    Normal,
    Bold,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontStyle {
    Normal,
    Italic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlexDirection {
    Row,
    Column,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JustifyContent {
    FlexStart,
    Center,
    FlexEnd,
    SpaceBetween,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlignItems {
    Stretch,
    FlexStart,
    Center,
    FlexEnd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const BLACK: Self = Self::rgb(0, 0, 0);
    pub const WHITE: Self = Self::rgb(255, 255, 255);
    pub const TRANSPARENT: Self = Self {
        r: 0,
        g: 0,
        b: 0,
        a: 0,
    };
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }
    pub fn parse(input: &str) -> Option<Self> {
        let s = input.trim().to_ascii_lowercase();
        if let Some(hex) = s.strip_prefix("#") {
            return Self::from_hex(hex);
        }
        match s.as_str() {
            "black" => Some(Self::BLACK),
            "white" => Some(Self::WHITE),
            "transparent" => Some(Self::TRANSPARENT),
            "red" => Some(Self::rgb(255, 0, 0)),
            "green" => Some(Self::rgb(0, 128, 0)),
            "blue" => Some(Self::rgb(0, 0, 255)),
            "gray" | "grey" => Some(Self::rgb(128, 128, 128)),
            "lightgray" | "lightgrey" => Some(Self::rgb(211, 211, 211)),
            "yellow" => Some(Self::rgb(255, 255, 0)),
            "orange" => Some(Self::rgb(255, 165, 0)),
            "purple" => Some(Self::rgb(128, 0, 128)),
            "lightblue" => Some(Self::rgb(173, 216, 230)),
            "lightgreen" => Some(Self::rgb(144, 238, 144)),
            _ => None,
        }
    }
    pub fn from_hex(hex: &str) -> Option<Self> {
        if !hex.is_ascii() {
            return None;
        }
        match hex.len() {
            3 => {
                let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
                let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
                let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
                Some(Self::rgb(r, g, b))
            }
            6 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                Some(Self::rgb(r, g, b))
            }
            8 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
                Some(Self { r, g, b, a })
            }
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Edges {
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub left: f32,
}

impl Edges {
    pub const ZERO: Self = Self::all(0.0);

    pub const fn all(v: f32) -> Self {
        Self {
            top: v,
            right: v,
            bottom: v,
            left: v,
        }
    }
    pub fn from_values(values: &[f32]) -> Option<Self> {
        match values {
            &[all] => Some(Self::all(all)),
            &[v, h] => Some(Self {
                top: v,
                right: h,
                bottom: v,
                left: h,
            }),
            &[top, h, bottom] => Some(Self {
                top,
                right: h,
                bottom,
                left: h,
            }),
            &[top, right, bottom, left] => Some(Self {
                top,
                right,
                bottom,
                left,
            }),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform {
    pub tx: f32,
    pub ty: f32,
}

impl Transform {
    pub const IDENTITY: Self = Self { tx: 0.0, ty: 0.0 };

    pub fn is_identity(self) -> bool {
        self.tx == 0.0 && self.ty == 0.0
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Transition {
    pub property: String,
    pub duration_secs: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FontSize {
    Px(f32),
    Percent(f32),
    Em(f32),
}

impl FontSize {
    pub fn resolve(self, parent_font_size: f32) -> f32 {
        match self {
            Self::Px(px) => px,
            Self::Percent(pct) => parent_font_size * (pct / 100.0),
            Self::Em(em) => parent_font_size * em,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ComputedStyle {
    pub display: Display,
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub margin: Edges,
    pub padding: Edges,

    pub flex_direction: FlexDirection,
    pub justify_content: JustifyContent,
    pub align_items: AlignItems,
    pub gap: f32,
    pub flex_grow: f32,

    pub color: Color,
    pub font_size: f32,
    pub font_weight: FontWeight,
    pub font_style: FontStyle,

    pub background_color: Option<Color>,
    pub transform: Transform,
    pub transition: Option<Transition>,
}

impl Default for ComputedStyle {
    fn default() -> Self {
        Self {
            display: Display::Inline,
            width: None,
            height: None,
            margin: Edges::ZERO,
            padding: Edges::ZERO,
            flex_direction: FlexDirection::Row,
            justify_content: JustifyContent::FlexStart,
            align_items: AlignItems::Stretch,
            gap: 0.0,
            flex_grow: 0.0,
            color: Color::BLACK,
            font_size: 16.0,
            font_weight: FontWeight::Normal,
            font_style: FontStyle::Normal,
            background_color: None,
            transform: Transform::IDENTITY,
            transition: None,
        }
    }
}

impl ComputedStyle {
    pub fn inherit_from(parent: &Self) -> Self {
        Self {
            color: parent.color,
            font_size: parent.font_size,
            font_weight: parent.font_weight,
            font_style: parent.font_style,
            ..Self::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_named_and_hex_colors_safely() {
        assert_eq!(Color::parse("  RED "), Some(Color::rgb(255, 0, 0)));
        assert_eq!(Color::parse("transparent"), Some(Color::TRANSPARENT));
        assert_eq!(Color::parse("#0f8"), Some(Color::rgb(0x00, 0xff, 0x88)));
        assert_eq!(Color::parse("#1a2b3c"), Some(Color::rgb(0x1a, 0x2b, 0x3c)));
        assert_eq!(
            Color::parse("#1a2b3c80"),
            Some(Color {
                r: 0x1a,
                g: 0x2b,
                b: 0x3c,
                a: 0x80,
            })
        );
        assert_eq!(Color::parse("#1234"), None);
        assert_eq!(Color::parse("#你好"), None);
        assert_eq!(Color::parse("unknown"), None);
    }

    #[test]
    fn expands_css_edge_shorthands() {
        assert_eq!(Edges::from_values(&[10.0]), Some(Edges::all(10.0)));
        assert_eq!(
            Edges::from_values(&[10.0, 20.0]),
            Some(Edges {
                top: 10.0,
                right: 20.0,
                bottom: 10.0,
                left: 20.0,
            })
        );
        assert_eq!(
            Edges::from_values(&[1.0, 2.0, 3.0]),
            Some(Edges {
                top: 1.0,
                right: 2.0,
                bottom: 3.0,
                left: 2.0,
            })
        );
        assert_eq!(
            Edges::from_values(&[1.0, 2.0, 3.0, 4.0]),
            Some(Edges {
                top: 1.0,
                right: 2.0,
                bottom: 3.0,
                left: 4.0,
            })
        );
        assert_eq!(Edges::from_values(&[]), None);
        assert_eq!(Edges::from_values(&[1.0, 2.0, 3.0, 4.0, 5.0]), None);
    }

    #[test]
    fn resolves_font_size_and_inherits_only_inherited_properties() {
        assert_eq!(FontSize::Px(20.0).resolve(16.0), 20.0);
        assert_eq!(FontSize::Percent(150.0).resolve(16.0), 24.0);
        assert_eq!(FontSize::Em(0.5).resolve(24.0), 12.0);

        let parent = ComputedStyle {
            display: Display::Flex,
            margin: Edges::all(12.0),
            background_color: Some(Color::rgb(255, 0, 0)),
            transform: Transform { tx: 10.0, ty: 0.0 },
            color: Color::rgb(0, 0, 255),
            font_size: 24.0,
            font_weight: FontWeight::Bold,
            font_style: FontStyle::Italic,
            ..ComputedStyle::default()
        };
        let child = ComputedStyle::inherit_from(&parent);

        assert_eq!(child.color, Color::rgb(0, 0, 255));
        assert_eq!(child.font_size, 24.0);
        assert_eq!(child.font_weight, FontWeight::Bold);
        assert_eq!(child.font_style, FontStyle::Italic);

        assert_eq!(child.display, Display::Inline);
        assert_eq!(child.margin, Edges::ZERO);
        assert_eq!(child.background_color, None);
        assert!(child.transform.is_identity());
    }
}
