//! Output of layout, input of paint. Coordinates are CSS px on the page.
use rl_dom::NodeId;
use rustc_hash::FxHashMap;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Color { pub r: u8, pub g: u8, pub b: u8, pub a: f32 }
impl Color {
    pub const TRANSPARENT: Color = Color { r: 0, g: 0, b: 0, a: 0.0 };
    pub const BLACK: Color = Color { r: 0, g: 0, b: 0, a: 1.0 };
    pub const WHITE: Color = Color { r: 255, g: 255, b: 255, a: 1.0 };
    pub fn css(&self) -> String {
        if self.a >= 1.0 { format!("rgb({}, {}, {})", self.r, self.g, self.b) } else { format!("rgba({}, {}, {}, {})", self.r, self.g, self.b, (self.a * 1000.0).round() / 1000.0) }
    }
}
/// Percent is a fraction (0.5 = 50%). Calc = px + fraction of the basis.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum Length { #[default] Auto, Px(f32), Percent(f32), Calc { px: f32, pct: f32 }, MinContent, MaxContent, FitContent }
impl Length {
    pub const ZERO: Length = Length::Px(0.0);
    /// Pixel value against `basis`; None for auto and the content keywords.
    pub fn resolve(&self, basis: f32) -> Option<f32> {
        match *self { Length::Px(v) => Some(v), Length::Percent(p) => Some(p * basis), Length::Calc { px, pct } => Some(px + pct * basis), _ => None }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Display { None, #[default] Inline, Block, InlineBlock, Flex, InlineFlex, Grid, InlineGrid, Table, InlineTable, TableRow, TableRowGroup, TableCell, TableCaption, TableColumn, ListItem, FlowRoot, Contents }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Position { #[default] Static, Relative, Absolute, Fixed, Sticky }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Overflow { #[default] Visible, Hidden, Clip, Scroll, Auto }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Visibility { #[default] Visible, Hidden, Collapse }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum BorderStyle { #[default] None, Hidden, Solid, Dashed, Dotted, Double, Groove, Ridge, Inset, Outset }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FontStyle { #[default] Normal, Italic, Oblique }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TextAlign { #[default] Start, End, Left, Right, Center, Justify }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum WhiteSpace { #[default] Normal, Nowrap, Pre, PreWrap, PreLine, BreakSpaces }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TextTransform { #[default] None, Uppercase, Lowercase, Capitalize }
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum VerticalAlign { #[default] Baseline, Top, Middle, Bottom, TextTop, TextBottom, Sub, Super, Px(f32) }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ListStyle { None, #[default] Disc, Circle, Square, Decimal, DecimalLeadingZero, LowerAlpha, UpperAlpha, LowerRoman, UpperRoman }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Float { #[default] None, Left, Right }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Clear { #[default] None, Left, Right, Both }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct TextDecoration { pub underline: bool, pub overline: bool, pub line_through: bool }
impl TextDecoration { pub fn any(&self) -> bool { self.underline || self.overline || self.line_through } }
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Shadow { pub x: f32, pub y: f32, pub blur: f32, pub spread: f32, pub color: Color, pub inset: bool }
#[derive(Clone, Debug, PartialEq)]
pub struct ColorStop { pub color: Color, pub pos: Option<Length> }
#[derive(Clone, Debug, PartialEq)]
pub enum BgImage {
    /// As written in the stylesheet; relative to the page URL
    Url(String),
    /// CSS angle in degrees: 0 = to top, 90 = to right, 180 = to bottom
    Linear { angle: f32, stops: Vec<ColorStop>, repeating: bool },
    /// Centred, farthest-corner
    Radial { circle: bool, stops: Vec<ColorStop>, repeating: bool },
}
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum BgSize { #[default] Auto, Cover, Contain, Size(Length, Length) }
#[derive(Clone, Debug, PartialEq)]
pub struct BgLayer { pub image: BgImage, pub size: BgSize, pub pos: (Length, Length), pub repeat: (bool, bool) }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ObjectFit { #[default] Fill, Contain, Cover, None, ScaleDown }

/// Sides are always top, right, bottom, left. Corners: tl, tr, br, bl.
#[derive(Clone, Debug)]
pub struct ComputedStyle {
    pub display: Display, pub position: Position, pub float: Float, pub clear: Clear,
    pub visibility: Visibility, pub opacity: f32,
    pub overflow_x: Overflow, pub overflow_y: Overflow,
    pub z_index: Option<i32>,
    pub pointer_events_none: bool,
    pub color: Color, pub background_color: Color, pub background: Vec<BgLayer>, pub mask: Vec<BgLayer>,
    pub border_width: [f32; 4], pub border_style: [BorderStyle; 4], pub border_color: [Color; 4], pub border_radius: [Length; 4],
    pub outline_width: f32, pub outline_style: BorderStyle, pub outline_color: Color,
    pub box_shadow: Vec<Shadow>, pub text_shadow: Vec<Shadow>,
    pub font_family: Arc<[String]>, pub font_size: f32, pub font_weight: u16, pub font_style: FontStyle,
    /// Used line height in px
    pub line_height: f32, pub line_height_normal: bool,
    pub letter_spacing: f32, pub word_spacing: f32,
    pub text_align: TextAlign, pub text_indent: Length, pub text_transform: TextTransform, pub white_space: WhiteSpace, pub vertical_align: VerticalAlign,
    pub break_word: bool, pub ellipsis: bool, pub rtl: bool,
    pub text_decoration: TextDecoration, pub text_decoration_color: Option<Color>,
    pub list_style: ListStyle, pub list_inside: bool,
    /// 2D matrix [a, b, c, d, e, f] with percentages already resolved against the border box
    pub transform: Option<[f32; 6]>, pub transform_origin: (Length, Length),
    pub object_fit: ObjectFit,
    pub width: Length, pub height: Length, pub min_width: Length, pub min_height: Length, pub max_width: Length, pub max_height: Length,
    pub margin: [Length; 4], pub padding: [Length; 4], pub inset: [Length; 4], pub border_box: bool, pub aspect_ratio: Option<f32>,
    /// All winning declarations that have no typed field (flex, grid, cursor, custom properties ...), as CSS text
    pub other: Arc<FxHashMap<Arc<str>, Arc<str>>>,
}
impl Default for ComputedStyle {
    fn default() -> Self {
        let z = Length::ZERO; let c = Color::BLACK;
        ComputedStyle { display: Display::Inline, position: Position::Static, float: Float::None, clear: Clear::None, visibility: Visibility::Visible, opacity: 1.0,
            overflow_x: Overflow::Visible, overflow_y: Overflow::Visible, z_index: None, pointer_events_none: false, color: c, background_color: Color::TRANSPARENT, background: vec![], mask: vec![],
            border_width: [0.0; 4], border_style: [BorderStyle::None; 4], border_color: [c; 4], border_radius: [z; 4], outline_width: 0.0, outline_style: BorderStyle::None, outline_color: c,
            box_shadow: vec![], text_shadow: vec![], font_family: Arc::from(vec!["serif".to_string()]), font_size: 16.0, font_weight: 400, font_style: FontStyle::Normal,
            line_height: 18.4, line_height_normal: true, letter_spacing: 0.0, word_spacing: 0.0, text_align: TextAlign::Start, text_indent: z, text_transform: TextTransform::None,
            white_space: WhiteSpace::Normal, vertical_align: VerticalAlign::Baseline, break_word: false, ellipsis: false, rtl: false, text_decoration: TextDecoration::default(), text_decoration_color: None,
            list_style: ListStyle::Disc, list_inside: false, transform: None, transform_origin: (Length::Percent(0.5), Length::Percent(0.5)), object_fit: ObjectFit::Fill,
            width: Length::Auto, height: Length::Auto, min_width: Length::Auto, min_height: Length::Auto, max_width: Length::Auto, max_height: Length::Auto,
            margin: [z; 4], padding: [z; 4], inset: [Length::Auto; 4], border_box: false, aspect_ratio: None, other: Arc::default() }
    }
}
/// One piece of text on one line, in one style. Already transformed (text-transform, collapsed spaces).
#[derive(Clone, Debug)]
pub struct TextRun {
    pub node: NodeId,
    pub text: String,
    /// Left edge and top of the line box
    pub x: f32, pub y: f32, pub width: f32,
    /// Absolute page y of the baseline
    pub baseline: f32, pub line_height: f32,
    /// Style of the inline element holding the text (color, font, decoration)
    pub style: Arc<ComputedStyle>,
}
#[derive(Clone, Debug, Default)]
pub struct LayoutBox {
    /// Element, or the text node's parent for anonymous boxes
    pub node: NodeId,
    pub anonymous: bool,
    /// Border box x, y, w, h in page coordinates, before transforms
    pub rect: [f32; 4],
    pub content: [f32; 4],
    pub border: [f32; 4],
    pub style: Arc<ComputedStyle>,
    pub text: Vec<TextRun>,
    /// Effective z-index (0 when auto)
    pub z: i32,
    /// Paints as an atomic group above in-flow content: positioned, opacity < 1, transform
    pub stacking: bool,
    /// Clip rect (padding box) for descendants when overflow is not visible
    pub clip: Option<[f32; 4]>,
    /// img, svg, canvas, video, input ...: paint draws the content into `content`
    pub replaced: bool,
    /// Extra fragments of an inline box broken over lines; empty for normal boxes. `rect` is their union.
    pub fragments: Vec<[f32; 4]>,
    /// Indexes into LayoutTree.boxes in document order
    pub children: Vec<usize>,
}
/// boxes[0] is the root element's box when `boxes` is not empty.
#[derive(Clone, Debug, Default)]
pub struct LayoutTree { pub boxes: Vec<LayoutBox>, pub width: f32, pub height: f32, pub background: Color, pub by_node: FxHashMap<NodeId, usize> }
