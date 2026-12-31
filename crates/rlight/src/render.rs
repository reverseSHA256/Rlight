//! Bridge to rl-layout: rects for the engine, PNG and PDF for the commands.
use anyhow::Result;
use rl_engine::{Browser, Page, PageView};
use rl_layout::paint::{PaintArea, paint};
pub fn install() {
    rl_engine::set_layout_provider(Box::new(rl_layout::Provider));
    rl_agent::set_screenshot_provider(on_worker);
}
/// `strip`: parts to leave out, as in dumps of text
pub async fn png(page: &Page, b: &Browser, strip: &[String]) -> Result<Vec<u8>> {
    rl_layout::screenshot(page, b, rl_layout::ScreenshotOptions { full_page: true, strip: strip.to_vec(), ..Default::default() }).await
}
/// Picture of the first element that matches a CSS selector
pub async fn element_png(page: &Page, b: &Browser, css: &str, strip: &[String]) -> Result<Vec<u8>> {
    let c = css.to_string();
    let n = page.with_view(move |v| v.doc.query(rl_dom::DOC, &c).map_err(|e| anyhow::anyhow!("{e}"))).await??.ok_or_else(|| anyhow::anyhow!("no element matches {css}"))?;
    rl_layout::screenshot(page, b, rl_layout::ScreenshotOptions { node: Some(n), strip: strip.to_vec(), ..Default::default() }).await
}
/// `reader`: only the readable text
pub async fn pdf(page: &Page, b: &Browser, reader: bool, strip: &[String]) -> Result<Vec<u8>> {
    rl_layout::pdf(page, b, rl_layout::PdfOptions { print_background: true, reader_mode: reader, strip: strip.to_vec(), ..Default::default() }).await
}
/// Screenshot for scripts and the agent. It runs on the page's worker, which must not wait for the network,
/// so images from other files show their alt text.
fn on_worker(v: &mut PageView, full: bool) -> Result<Vec<u8>> {
    let (vw, vh, scale) = (v.viewport.width as f32, v.viewport.height as f32, v.viewport.device_scale_factor);
    let tree = rl_layout::build(v);
    let (x, y, w, h) = if full { (0.0, 0.0, tree.width.max(vw), tree.height.max(vh)) } else { (v.scroll.0 as f32, v.scroll.1 as f32, vw, vh) };
    let scene = rl_layout::png::build_scene(v, tree);
    let area = PaintArea { x, y, w: w.ceil(), h: h.ceil(), scale, base: Some(rl_layout::Color::WHITE), backgrounds: true };
    rl_layout::png::encode(paint(&scene, &Default::default(), area)?, rl_layout::ImageFormat::Png)
}
