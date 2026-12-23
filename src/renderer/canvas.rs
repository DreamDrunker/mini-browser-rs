use std::collections::HashMap;

use tiny_skia::{Color as SkColor, Paint, PathBuilder, Pixmap, Rect as SkRect, Stroke, Transform};

use crate::{
    css::{Color, FontStyle, FontWeight},
    paint::{DisplayCommand, DisplayTree, LayerId},
    renderer::FontEngine,
};

/// 基于 `tiny-skia` 的纯 CPU 内存画布。
///
/// 将平台无关的 `DisplayTree` 光栅化为内存 RGBA 像素图，
/// 支持叠画多棵绘制树（例如先画页面内容再画顶部 Chrome 外壳），
/// 最后按 `0x00RRGGBB` 格式写入 `softbuffer` 窗口帧缓冲。
pub struct SoftwareCanvas {
    /// 存放最终画面的 RGBA 字节缓冲（每像素 4 字节：`[r, g, b, a]`）。
    pixmap: Pixmap,
}

impl SoftwareCanvas {
    /// 创建一个填充纯白背景的内存画布（最小钳制为 1x1，防止窗口最小化时出错）。
    pub fn new(width: u32, height: u32) -> Self {
        let mut pixmap =
            Pixmap::new(width.max(1), height.max(1)).expect("pixmap size clamped to at least 1x1");
        pixmap.fill(SkColor::WHITE);
        Self { pixmap }
    }

    /// 将一棵 `DisplayTree` 绘制到当前画布上。
    ///
    /// # 参数
    /// - `tree`: 绘制树（页面内容或浏览器顶栏）。
    /// - `fonts`: 字体引擎（供文字绘制查基线与光栅化字形）。
    /// - `layer_offsets`: 合成器维护的动态 `TransformLayer` 覆盖偏移表（O(1) 生效，无需重建绘制树）。
    /// - `offset_y`: 整棵树的垂直逻辑像素偏移（例如页面内容为 `CHROME_HEIGHT - scroll_y`，顶栏为 `0.0`）。
    /// - `scale`: 屏幕像素缩放比（Mac Retina 屏为 `2.0`，普通屏为 `1.0`）。
    pub fn paint(
        &mut self,
        tree: &DisplayTree,
        fonts: &FontEngine,
        layer_offsets: &HashMap<LayerId, (f32, f32)>,
        offset_y: f32,
        scale: f32,
    ) {
        paint_commands(
            &mut self.pixmap,
            tree.commands(),
            fonts,
            layer_offsets,
            0.0,
            offset_y,
            scale,
        );
    }

    /// 把 `tiny-skia` 的 RGBA 字节流写入 `softbuffer` 的 `0x00RRGGBB` 帧缓冲切片。
    ///
    /// # 参数
    /// - `dst`: `softbuffer` 提供的目标像素切片（每个 `u32` 代表一个像素）。
    pub fn write_to_argb(&self, dst: &mut [u32]) {
        for (dst_px, rgba) in dst.iter_mut().zip(self.pixmap.data().chunks_exact(4)) {
            *dst_px = ((rgba[0] as u32) << 16) | ((rgba[1] as u32) << 8) | (rgba[2] as u32);
        }
    }
}

/// 递归执行一组绘制命令，支持 `TransformLayer` 静态平移及合成器动态偏移覆盖。
fn paint_commands(
    pixmap: &mut Pixmap,
    commands: &[DisplayCommand],
    fonts: &FontEngine,
    layer_offsets: &HashMap<LayerId, (f32, f32)>,
    offset_x: f32,
    offset_y: f32,
    scale: f32,
) {
    let transform = Transform::from_scale(scale, scale);

    for cmd in commands {
        match cmd {
            DisplayCommand::Rect { rect, color } => {
                if let Some(sk_rect) = SkRect::from_xywh(
                    rect.x + offset_x,
                    rect.y + offset_y,
                    rect.width,
                    rect.height,
                ) {
                    pixmap.fill_rect(sk_rect, &solid_paint(*color), transform, None);
                }
            }
            DisplayCommand::Line {
                x1,
                y1,
                x2,
                y2,
                color,
                thickness,
            } => {
                let mut pb = PathBuilder::new();
                pb.move_to(x1 + offset_x, y1 + offset_y);
                pb.line_to(x2 + offset_x, y2 + offset_y);
                if let Some(path) = pb.finish() {
                    let stroke = Stroke {
                        width: *thickness,
                        ..Stroke::default()
                    };
                    pixmap.stroke_path(&path, &solid_paint(*color), &stroke, transform, None);
                }
            }
            DisplayCommand::Outline {
                rect,
                color,
                thickness,
            } => {
                if let Some(sk_rect) = SkRect::from_xywh(
                    rect.x + offset_x,
                    rect.y + offset_y,
                    rect.width,
                    rect.height,
                ) {
                    let path = PathBuilder::from_rect(sk_rect);
                    let stroke = Stroke {
                        width: *thickness,
                        ..Stroke::default()
                    };
                    pixmap.stroke_path(&path, &solid_paint(*color), &stroke, transform, None);
                }
            }
            DisplayCommand::Text {
                x,
                y,
                text,
                font_size,
                weight,
                style,
                color,
            } => {
                draw_text(
                    pixmap,
                    fonts,
                    x + offset_x,
                    y + offset_y,
                    text,
                    *font_size,
                    *weight,
                    *style,
                    *color,
                    scale,
                );
            }
            DisplayCommand::TransformLayer {
                id,
                tx,
                ty,
                children,
            } => {
                let (dx, dy) = layer_offsets.get(id).copied().unwrap_or((*tx, *ty));
                paint_commands(
                    pixmap,
                    children,
                    fonts,
                    layer_offsets,
                    offset_x + dx,
                    offset_y + dy,
                    scale,
                );
            }
        }
    }
}

/// 构造一个抗锯齿纯色画笔（供 Rect / Line / Outline 共用）。
fn solid_paint(color: Color) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color_rgba8(color.r, color.g, color.b, color.a);
    paint.anti_alias = true;
    paint
}

/// 逐字符按物理像素大小光栅化文字，并做抗锯齿 Alpha 混合贴到画布上。
#[allow(clippy::too_many_arguments)]
fn draw_text(
    pixmap: &mut Pixmap,
    fonts: &FontEngine,
    x: f32,
    y: f32,
    text: &str,
    font_size: f32,
    weight: FontWeight,
    style: FontStyle,
    color: Color,
    scale: f32,
) {
    let canvas_w = pixmap.width() as i32;
    let canvas_h = pixmap.height() as i32;
    let pixels = pixmap.data_mut();

    // DisplayCommand::Text 的 y 是字框顶边（baseline - ascent），因此基线 = y + ascent
    let (ascent, _) = fonts.line_metrics(font_size, weight, style);
    let baseline_y_px = (y + ascent) * scale;
    let px_size = font_size * scale;
    let mut cursor_x_px = x * scale;

    for ch in text.chars() {
        let (metrics, bitmap) = fonts.font_for(ch, weight, style).rasterize(ch, px_size);

        // fontdue 的 ymin 是字形底边相对基线的偏移（向上为正，如 g 垂下去为负）
        // 屏幕坐标系 y 向下增长，因此字形顶边 = baseline - ymin - height
        let glyph_x = (cursor_x_px + metrics.xmin as f32).round() as i32;
        let glyph_y = (baseline_y_px - metrics.ymin as f32 - metrics.height as f32).round() as i32;

        for gy in 0..metrics.height {
            let py = glyph_y + gy as i32;
            if py < 0 || py >= canvas_h {
                continue;
            }
            for gx in 0..metrics.width {
                let coverage = bitmap[gy * metrics.width + gx];
                if coverage == 0 {
                    continue;
                }
                let px = glyph_x + gx as i32;
                if px < 0 || px >= canvas_w {
                    continue;
                }

                // source-over 混合到不透明背景像素上
                let alpha = (coverage as u32 * color.a as u32) / 255;
                let inv = 255 - alpha;
                let idx = (py as usize * canvas_w as usize + px as usize) * 4;
                pixels[idx] = ((color.r as u32 * alpha + pixels[idx] as u32 * inv) / 255) as u8;
                pixels[idx + 1] =
                    ((color.g as u32 * alpha + pixels[idx + 1] as u32 * inv) / 255) as u8;
                pixels[idx + 2] =
                    ((color.b as u32 * alpha + pixels[idx + 2] as u32 * inv) / 255) as u8;
            }
        }

        cursor_x_px += metrics.advance_width;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        css::{StyledTree, Stylesheet},
        dom::DomTree,
        layout::LayoutTree,
        paint::DisplayTree,
    };

    /// 验证完整无头渲染链路（DOM -> Style -> Layout(FontEngine) -> DisplayTree -> SoftwareCanvas）：
    /// 确认背景矩形、文字像素、TransformLayer 静态与动态覆盖偏移、滚屏偏移与 ARGB 输出均生效。
    #[test]
    fn renders_rects_text_transform_layer_overrides_and_scroll_to_argb() {
        let html = r#"
            <style>
                .box { background-color: #ff0000; padding: 10px; }
                .shifted { background-color: #0000ff; transform: translate(40px, 20px); }
            </style>
            <div class="box"><p>Hello 你好</p></div>
            <div class="shifted"><p>Moved</p></div>
        "#;
        let dom = DomTree::parse(html);
        let sheets = Stylesheet::from_dom(&dom);
        let styled = StyledTree::compute(&dom, &sheets);
        let fonts = FontEngine::load_system().expect("system font should load");
        let layout = LayoutTree::build(&dom, &styled, &fonts, 300.0);
        let display_tree = DisplayTree::build(&dom, &layout, &styled);

        let empty = HashMap::new();
        let mut canvas = SoftwareCanvas::new(300, 200);
        canvas.paint(&display_tree, &fonts, &empty, 0.0, 1.0);
        let mut argb = vec![0u32; 300 * 200];
        canvas.write_to_argb(&mut argb);

        // 存在红色背景（0x00FF0000）、蓝色偏移背景（0x000000FF）以及深色文字像素
        assert!(argb.contains(&0x00FF_0000));
        assert!(argb.contains(&0x0000_00FF));
        assert!(
            argb.iter()
                .any(|&px| px != 0x00FF_FFFF && px != 0x00FF_0000 && px != 0x0000_00FF)
        );

        // 动态合成层覆盖：把蓝色图层直接移到画布外 (500, 500)，不重建 DisplayTree 即刻消失
        let layer_id = display_tree
            .commands()
            .iter()
            .find_map(|cmd| match cmd {
                DisplayCommand::TransformLayer { id, .. } => Some(*id),
                _ => None,
            })
            .expect("should have a TransformLayer");
        let overrides = HashMap::from([(layer_id, (500.0, 500.0))]);
        let mut overridden = SoftwareCanvas::new(300, 200);
        overridden.paint(&display_tree, &fonts, &overrides, 0.0, 1.0);
        let mut overridden_argb = vec![0u32; 300 * 200];
        overridden.write_to_argb(&mut overridden_argb);
        assert!(overridden_argb.contains(&0x00FF_0000));
        assert!(!overridden_argb.contains(&0x0000_00FF));

        // 向下滚动 500px 后内容全部滚出 200px 视口，画面恢复全白
        let mut scrolled = SoftwareCanvas::new(300, 200);
        scrolled.paint(&display_tree, &fonts, &empty, -500.0, 1.0);
        let mut scrolled_argb = vec![0u32; 300 * 200];
        scrolled.write_to_argb(&mut scrolled_argb);
        assert!(scrolled_argb.iter().all(|&px| px == 0x00FF_FFFF));
    }
}
