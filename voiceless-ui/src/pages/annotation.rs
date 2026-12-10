use std::cell::Cell;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use cosmic_text::{Attrs, Buffer, Color, Family, FontSystem, Metrics, Shaping, SwashCache, Weight};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AppContext as _, Bounds, ContentMask, Context, Div, Entity, FocusHandle, FontWeight, Image,
    ImageFormat, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    PathBuilder, Pixels, Point, Render, RenderImage, Stateful, StatefulInteractiveElement as _,
    Styled as _, Window, canvas, div, fill, point, px, rgb, size,
};

use crate::platform::{
    SCREENSHOT_PORTAL_SUPPORTED, copy_png, pick_files, request_screenshot, save_file,
};
use crate::theme::Palette;
use crate::ui::{Language, TextInput, button};

const INK: [u8; 4] = [240, 72, 72, 255];
type ImagePoint = Point<i32>;

#[derive(Clone)]
enum Mark {
    Stroke(Vec<ImagePoint>),
    Text {
        origin: ImagePoint,
        image: Arc<RenderImage>,
    },
}

#[derive(Clone, Copy)]
enum Input {
    Screenshot,
    File,
}

#[derive(Clone, Copy)]
enum Output {
    Save,
    Copy,
}

enum Status {
    Idle,
    Loading(Input),
    AddingText,
    Exporting,
    Saved(PathBuf),
    Copied,
    Error(String),
}

impl Status {
    fn busy(&self) -> bool {
        matches!(self, Self::Loading(_) | Self::AddingText | Self::Exporting)
    }
}

pub struct AnnotationPage {
    palette: Palette,
    language: Language,
    source: Option<Arc<RenderImage>>,
    marks: Arc<Vec<Mark>>,
    stroke: Vec<ImagePoint>,
    viewport: Rc<Cell<Option<Viewport>>>,
    canvas_focus: FocusHandle,
    text: Entity<TextInput>,
    placing_text: bool,
    status: Status,
}

impl AnnotationPage {
    pub fn new(palette: Palette, cx: &mut Context<Self>) -> Self {
        let language = Language::default();
        cx.on_release(|page, cx| {
            if let Some(source) = page.source.take() {
                cx.drop_image(source, None);
            }
            for mark in page.marks.iter() {
                if let Mark::Text { image, .. } = mark {
                    cx.drop_image(image.clone(), None);
                }
            }
        })
        .detach();
        Self {
            palette,
            language,
            source: None,
            marks: Arc::default(),
            stroke: Vec::new(),
            viewport: Rc::default(),
            canvas_focus: cx.focus_handle().tab_stop(true),
            text: cx.new(|cx| TextInput::new("", text_hint(language), palette, cx)),
            placing_text: false,
            status: Status::Idle,
        }
    }

    pub fn set_palette(&mut self, palette: Palette, cx: &mut Context<Self>) {
        self.palette = palette;
        self.text
            .update(cx, |text, cx| text.set_palette(palette, cx));
        cx.notify();
    }

    pub fn set_language(&mut self, language: Language, cx: &mut Context<Self>) {
        self.language = language;
        self.text
            .update(cx, |text, cx| text.set_hint(text_hint(language), cx));
        cx.notify();
    }

    fn load(&mut self, input: Input, cx: &mut Context<Self>) {
        self.finish_stroke(cx);
        let files = match input {
            Input::File => Some(pick_files(cx, false)),
            Input::Screenshot => None,
        };
        let renderer = cx.svg_renderer();
        self.status = Status::Loading(input);
        self.placing_text = false;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = async {
                let path = match files {
                    Some(files) => files.await?.and_then(|paths| paths.into_iter().next()),
                    None => request_screenshot().await?,
                };
                let Some(path) = path else { return Ok(None) };
                cx.background_executor()
                    .spawn(async move {
                        load_image(&path)?
                            .to_image_data(renderer)
                            .map_err(io::Error::other)
                    })
                    .await
                    .map(Some)
            }
            .await;
            let _ = this.update(cx, |page, cx| {
                page.status = match result {
                    Ok(Some(image)) => {
                        if let Some(previous) = page.source.replace(image) {
                            cx.drop_image(previous, None);
                        }
                        for mark in page.marks.iter() {
                            if let Mark::Text { image, .. } = mark {
                                cx.drop_image(image.clone(), None);
                            }
                        }
                        Arc::make_mut(&mut page.marks).clear();
                        page.stroke.clear();
                        page.text.update(cx, |text, cx| text.set_text("", cx));
                        Status::Idle
                    }
                    Ok(None) => Status::Idle,
                    Err(error) => Status::Error(error.to_string()),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn begin_text_placement(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.placing_text {
            self.placing_text = false;
        } else if self.text.read(cx).text().trim().is_empty() {
            self.text.read(cx).focus(window);
            return;
        } else {
            self.status = Status::Idle;
            self.placing_text = true;
            self.canvas_focus.focus(window);
        }
        cx.notify();
    }

    fn add_text(&mut self, origin: ImagePoint, cx: &mut Context<Self>) {
        let Some(source) = &self.source else { return };
        let text = self.text.read(cx).text().trim();
        if text.is_empty() {
            self.placing_text = false;
            cx.notify();
            return;
        }
        let text = text.to_owned();
        let (width, height) = dimensions(source);
        let renderer = cx.svg_renderer();
        self.placing_text = false;
        self.status = Status::AddingText;
        cx.notify();
        let build = cx.background_executor().spawn(async move {
            let result = text_image(&text, width, height)
                .and_then(|image| image.to_image_data(renderer).map_err(io::Error::other));
            (text, result)
        });
        cx.spawn(async move |this, cx| {
            let (submitted, result) = build.await;
            let _ = this.update(cx, |page, cx| {
                page.status = match result {
                    Ok(image) => {
                        let (text_width, text_height) = dimensions(&image);
                        Arc::make_mut(&mut page.marks).push(Mark::Text {
                            origin: point(
                                origin.x.min(width - text_width),
                                origin.y.min(height - text_height),
                            ),
                            image,
                        });
                        page.text.update(cx, |text, cx| {
                            if text.text().trim() == submitted {
                                text.set_text("", cx);
                            }
                        });
                        Status::Idle
                    }
                    Err(error) => Status::Error(error.to_string()),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn finish_stroke(&mut self, cx: &mut Context<Self>) {
        if !self.stroke.is_empty() {
            Arc::make_mut(&mut self.marks).push(Mark::Stroke(std::mem::take(&mut self.stroke)));
            cx.notify();
        }
    }

    fn extend_stroke(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if let (Some(last), Some(viewport)) = (self.stroke.last(), self.viewport.get()) {
            let at = viewport.image_point(position);
            if *last != at {
                self.stroke.push(at);
                cx.notify();
            }
        }
    }

    fn undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Mark::Text { image, .. }) = Arc::make_mut(&mut self.marks).pop() {
            cx.drop_image(image, Some(window));
        }
        self.status = Status::Idle;
        cx.notify();
    }

    fn export(&mut self, output: Output, cx: &mut Context<Self>) {
        self.finish_stroke(cx);
        let Some(source) = self.source.clone() else {
            return;
        };
        let marks = self.marks.clone();
        self.placing_text = false;
        self.status = Status::Exporting;
        cx.notify();
        let encode = cx
            .background_executor()
            .spawn(async move { compose_png(&source, &marks) });
        cx.spawn(async move |this, cx| {
            let status = match encode.await {
                Ok(bytes) => match output {
                    Output::Save => {
                        let Ok(save) = this
                            .update(cx, |_, cx| save_file(cx, "voiceless-annotation.png", bytes))
                        else {
                            return;
                        };
                        match save.await {
                            Ok(Some(path)) => Status::Saved(path),
                            Ok(None) => Status::Idle,
                            Err(error) => Status::Error(error.to_string()),
                        }
                    }
                    Output::Copy => {
                        let Ok(copy) = this.update(cx, |_, cx| copy_png(cx, bytes)) else {
                            return;
                        };
                        match copy.await {
                            Ok(()) => Status::Copied,
                            Err(error) => Status::Error(error.to_string()),
                        }
                    }
                },
                Err(error) => Status::Error(error.to_string()),
            };
            let _ = this.update(cx, |page, cx| {
                page.status = status;
                cx.notify();
            });
        })
        .detach();
    }

    fn surface(&self, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let view = cx.entity();
        let height = (f32::from(window.viewport_size().height) * 0.56).clamp(180., 540.);
        let mut surface = div()
            .id("annotation-canvas")
            .debug_selector(|| "annotation-canvas".into())
            .h(px(height))
            .w_full()
            .overflow_hidden()
            .track_focus(&self.canvas_focus)
            .border_1()
            .border_color(self.palette.edge)
            .focus(|style| style.border_color(self.palette.accent))
            .bg(self.palette.card)
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, cx| {
                        view.read(cx).paint(bounds, window);
                    },
                )
                .size_full(),
            );

        if !self.status.busy() {
            surface = surface
                .cursor_crosshair()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|page, event: &gpui::MouseDownEvent, _, cx| {
                        if let Some(viewport) = page
                            .viewport
                            .get()
                            .filter(|value| value.bounds.contains(&event.position))
                        {
                            let at = viewport.image_point(event.position);
                            if page.placing_text {
                                page.add_text(at, cx);
                            } else {
                                page.finish_stroke(cx);
                                page.status = Status::Idle;
                                page.stroke.push(at);
                                cx.notify();
                            }
                        }
                    }),
                )
                .on_mouse_move(cx.listener(|page, event: &gpui::MouseMoveEvent, _, cx| {
                    if event.pressed_button == Some(MouseButton::Left) {
                        page.extend_stroke(event.position, cx);
                    } else {
                        page.finish_stroke(cx);
                    }
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|page, event: &gpui::MouseUpEvent, _, cx| {
                        page.extend_stroke(event.position, cx);
                        page.finish_stroke(cx);
                    }),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|page, _: &gpui::MouseUpEvent, _, cx| {
                        page.finish_stroke(cx);
                    }),
                )
                .on_key_down(cx.listener(|page, event: &gpui::KeyDownEvent, _, cx| {
                    if page.placing_text {
                        match event.keystroke.key.as_str() {
                            "enter" => page.add_text(point(12, 12), cx),
                            "escape" => {
                                page.placing_text = false;
                                cx.notify();
                            }
                            _ => return,
                        }
                        cx.stop_propagation();
                    }
                }));
        }
        surface
    }

    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        let Some(source) = &self.source else { return };
        if bounds.is_empty() {
            self.viewport.set(None);
            return;
        }
        let viewport = Viewport::fit(bounds, dimensions(source));
        self.viewport.set(Some(viewport));
        window.with_content_mask(
            Some(ContentMask {
                bounds: viewport.bounds,
            }),
            |window| {
                let _ = window.paint_image(viewport.bounds, 0.0.into(), source.clone(), 0, false);
                for mark in self.marks.iter() {
                    match mark {
                        Mark::Stroke(points) => viewport.paint_stroke(points, window),
                        Mark::Text { origin, image } => {
                            let (width, height) = dimensions(image);
                            let bounds = Bounds::new(
                                viewport.window_point(*origin),
                                size(
                                    px(width as f32 * viewport.scale),
                                    px(height as f32 * viewport.scale),
                                ),
                            );
                            let _ = window.paint_image(bounds, 0.0.into(), image.clone(), 0, false);
                        }
                    }
                }
                viewport.paint_stroke(&self.stroke, window);
            },
        );
    }

    fn action(
        &self,
        cx: &Context<Self>,
        id: &'static str,
        label: &'static str,
        enabled: bool,
        handler: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let palette = self.palette;
        let button = button(id, label, palette).debug_selector(move || id.into());
        if enabled {
            button
                .tab_index(0)
                .focus(|style| style.bg(palette.card_hover))
                .on_click(cx.listener(move |page, _, window, cx| handler(page, window, cx)))
        } else {
            button.opacity(0.5).cursor_default()
        }
    }
}

impl Render for AnnotationPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let text = |zh, en| self.language.text(zh, en);
        let idle = !self.status.busy();
        let status = match &self.status {
            Status::Idle if self.placing_text => text(
                "单击图片放置文字，或按回车键放在左上角。",
                "Click the image to place text, or press Enter to place it in the upper-left corner.",
            )
            .to_owned(),
            Status::Idle => String::new(),
            Status::Loading(Input::Screenshot) => text("等待截图…", "Waiting for screenshot…").to_owned(),
            Status::Loading(Input::File) => text("正在打开图片…", "Opening image…").to_owned(),
            Status::AddingText => text("正在添加文字…", "Adding text…").to_owned(),
            Status::Exporting => text("正在生成 PNG…", "Preparing PNG…").to_owned(),
            Status::Saved(path) => format!("{} {}", text("已保存到", "Saved to"), path.display()),
            Status::Copied => text("已复制 PNG 图片", "PNG copied to clipboard").to_owned(),
            Status::Error(error) => error.clone(),
        };
        let status_color = if matches!(self.status, Status::Error(_)) {
            palette.err
        } else {
            palette.muted
        };

        div()
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .gap_3()
            .text_color(palette.text)
            .child(
                div()
                    .text_size(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(text("屏幕标注", "Screen annotation")),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .when(SCREENSHOT_PORTAL_SUPPORTED, |row| {
                        row.child(self.action(
                            cx,
                            "annotation-screenshot",
                            text("截屏", "Take screenshot"),
                            idle,
                            |page, _, cx| page.load(Input::Screenshot, cx),
                        ))
                    })
                    .child(self.action(
                        cx,
                        "annotation-open",
                        text("打开图片", "Open image"),
                        idle,
                        |page, _, cx| {
                            page.load(Input::File, cx);
                        },
                    )),
            )
            .when(!SCREENSHOT_PORTAL_SUPPORTED, |page| {
                page.child(div().text_sm().text_color(palette.muted).child(text(
                    "此平台无法通过桌面门户截屏。",
                    "The desktop screenshot portal is unavailable on this platform.",
                )))
            })
            .when(self.source.is_some(), |page| {
                let place_label = if self.placing_text {
                    text("取消放置", "Cancel placement")
                } else {
                    text("放置文字", "Place text")
                };
                page.child(self.surface(window, cx))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().min_w(px(140.)).child(self.text.clone()))
                            .child(self.action(
                                cx,
                                "annotation-place",
                                place_label,
                                idle,
                                Self::begin_text_placement,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .child(self.action(
                                cx,
                                "annotation-undo",
                                text("撤销", "Undo"),
                                idle && !self.marks.is_empty(),
                                Self::undo,
                            ))
                            .child(self.action(
                                cx,
                                "annotation-save",
                                text("保存 PNG", "Save PNG"),
                                idle,
                                |page, _, cx| {
                                    page.export(Output::Save, cx);
                                },
                            ))
                            .child(self.action(
                                cx,
                                "annotation-copy",
                                text("复制图片", "Copy image"),
                                idle,
                                |page, _, cx| {
                                    page.export(Output::Copy, cx);
                                },
                            )),
                    )
            })
            .when(!status.is_empty(), |page| {
                page.child(div().text_sm().text_color(status_color).child(status))
            })
    }
}

fn text_hint(language: Language) -> &'static str {
    language.text("输入标注文字", "Enter annotation text")
}

#[derive(Clone, Copy)]
struct Viewport {
    bounds: Bounds<Pixels>,
    scale: f32,
    width: i32,
    height: i32,
}

impl Viewport {
    fn fit(container: Bounds<Pixels>, (width, height): (i32, i32)) -> Self {
        let scale = (f32::from(container.size.width) / width as f32)
            .min(f32::from(container.size.height) / height as f32);
        let fitted = size(px(width as f32 * scale), px(height as f32 * scale));
        let origin = container.center() - point(fitted.width / 2., fitted.height / 2.);
        Self {
            bounds: Bounds::new(origin, fitted),
            scale,
            width,
            height,
        }
    }

    fn image_point(self, position: Point<Pixels>) -> ImagePoint {
        let offset = position - self.bounds.origin;
        point(
            ((f32::from(offset.x) / self.scale).floor() as i32).clamp(0, self.width - 1),
            ((f32::from(offset.y) / self.scale).floor() as i32).clamp(0, self.height - 1),
        )
    }

    fn window_point(self, at: ImagePoint) -> Point<Pixels> {
        self.bounds.origin + point(px(at.x as f32 * self.scale), px(at.y as f32 * self.scale))
    }

    fn paint_stroke(self, points: &[ImagePoint], window: &mut Window) {
        let Some(first) = points.first() else { return };
        let radius = px(brush_radius(self.width, self.height) as f32 * self.scale);
        let color = rgb(u32::from_be_bytes([0, INK[0], INK[1], INK[2]]));
        let center = |at| self.window_point(at) + point(px(self.scale / 2.), px(self.scale / 2.));
        if points.len() > 1 {
            let mut path = PathBuilder::stroke(radius * 2.);
            path.move_to(center(*first));
            for &at in &points[1..] {
                path.line_to(center(at));
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        }
        for &at in points {
            let bounds = Bounds::new(
                center(at) - point(radius, radius),
                size(radius * 2., radius * 2.),
            );
            window.paint_quad(fill(bounds, color).corner_radii(radius));
        }
    }
}

fn dimensions(image: &RenderImage) -> (i32, i32) {
    let size = image.size(0);
    (size.width.0, size.height.0)
}

fn load_image(path: &Path) -> io::Result<Image> {
    let bytes = std::fs::read(path)?;
    let format = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        ImageFormat::Png
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        ImageFormat::Jpeg
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        ImageFormat::Webp
    } else if bytes.starts_with(b"BM") {
        ImageFormat::Bmp
    } else if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
        ImageFormat::Tiff
    } else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Choose a PNG, JPEG, WebP, BMP or TIFF image",
        ));
    };
    Ok(Image::from_bytes(format, bytes))
}

fn text_image(text: &str, width: i32, height: i32) -> io::Result<Image> {
    let font_size = (width.min(height) as f32 / 44.).clamp(8., 64.);
    let padding = ((font_size / 3.).ceil() as i32).min((width.min(height) - 1) / 2);
    let available_width = (width - 2 * padding) as f32;
    let available_height = (height - 2 * padding) as f32;
    let mut fonts = FontSystem::new();
    let mut cache = SwashCache::new();
    let mut buffer = Buffer::new(&mut fonts, Metrics::new(font_size, font_size * 1.25));
    buffer.set_size(&mut fonts, Some(available_width), Some(available_height));
    buffer.set_text(
        &mut fonts,
        text,
        &Attrs::new().family(Family::SansSerif).weight(Weight::BOLD),
        Shaping::Advanced,
    );

    // Track the actual glyph rectangle, including right-to-left alignment and overhangs.
    let mut pixels = Vec::new();
    let mut left = width;
    let mut top = height;
    let mut right = 0;
    let mut bottom = 0;
    buffer.draw(
        &mut fonts,
        &mut cache,
        Color::rgb(255, 255, 255),
        |x, y, _, _, color| {
            if x >= 0
                && y >= 0
                && x < available_width as i32
                && y < available_height as i32
                && color.a() > 0
            {
                left = left.min(x);
                top = top.min(y);
                right = right.max(x + 1);
                bottom = bottom.max(y + 1);
                pixels.push((point(x, y), color.as_rgba()));
            }
        },
    );
    if pixels.is_empty() {
        return Err(io::Error::other("Text could not be rendered in this image"));
    }
    let label_width = right - left + 2 * padding;
    let label_height = bottom - top + 2 * padding;
    let mut rgba = [25, 27, 32, 238].repeat((label_width * label_height) as usize);
    for (at, color) in pixels {
        let x = at.x - left + padding;
        let y = at.y - top + padding;
        let index = ((y * label_width + x) * 4) as usize;
        blend(&mut rgba[index..index + 4], color);
    }
    let bytes = encode_png(label_width, label_height, &rgba)?;
    Ok(Image::from_bytes(ImageFormat::Png, bytes))
}

fn compose_png(source: &RenderImage, marks: &[Mark]) -> io::Result<Vec<u8>> {
    let (width, height) = dimensions(source);
    // GPUI stores preview images in BGRA, while PNG expects RGBA.
    let mut rgba = source
        .as_bytes(0)
        .expect("the source image has a frame")
        .to_vec();
    for pixel in rgba.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    for mark in marks {
        match mark {
            Mark::Stroke(points) => draw_stroke(&mut rgba, width, height, points),
            Mark::Text { origin, image } => {
                let (text_width, text_height) = dimensions(image);
                let pixels = image.as_bytes(0).expect("the text image has a frame");
                for y in 0..text_height {
                    for x in 0..text_width {
                        let from = ((y * text_width + x) * 4) as usize;
                        let to = ((((origin.y + y) * width) + origin.x + x) * 4) as usize;
                        blend(
                            &mut rgba[to..to + 4],
                            [
                                pixels[from + 2],
                                pixels[from + 1],
                                pixels[from],
                                pixels[from + 3],
                            ],
                        );
                    }
                }
            }
        }
    }
    encode_png(width, height, &rgba)
}

fn brush_radius(width: i32, height: i32) -> i32 {
    (width.min(height) / 360).clamp(2, 8)
}

fn draw_stroke(rgba: &mut [u8], width: i32, height: i32, points: &[ImagePoint]) {
    let Some(&first) = points.first() else { return };
    let radius = brush_radius(width, height);
    let mut dot = |at: ImagePoint| {
        for y in (at.y - radius).max(0)..=(at.y + radius).min(height - 1) {
            for x in (at.x - radius).max(0)..=(at.x + radius).min(width - 1) {
                if (x - at.x).pow(2) + (y - at.y).pow(2) <= radius.pow(2) {
                    let index = ((y * width + x) * 4) as usize;
                    rgba[index..index + 4].copy_from_slice(&INK);
                }
            }
        }
    };
    dot(first);
    for segment in points.windows(2) {
        let start = segment[0];
        let delta = segment[1] - start;
        let steps = delta.x.abs().max(delta.y.abs());
        for step in 1..=steps {
            let fraction = step as f32 / steps as f32;
            dot(start
                + point(
                    (delta.x as f32 * fraction).round() as i32,
                    (delta.y as f32 * fraction).round() as i32,
                ));
        }
    }
}

fn blend(dst: &mut [u8], src: [u8; 4]) {
    let src_alpha = u32::from(src[3]);
    let dst_weight = u32::from(dst[3]) * (255 - src_alpha);
    let Some(alpha) = std::num::NonZeroU32::new(src_alpha * 255 + dst_weight) else {
        return;
    };
    let alpha = alpha.get();
    for channel in 0..3 {
        let numerator =
            u32::from(src[channel]) * src_alpha * 255 + u32::from(dst[channel]) * dst_weight;
        dst[channel] = ((numerator + alpha / 2) / alpha) as u8;
    }
    dst[3] = ((alpha + 127) / 255) as u8;
}

fn encode_png(width: i32, height: i32, rgba: &[u8]) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, width as u32, height as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(rgba)?;
    writer.finish()?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::ThemeMode;
    use gpui::{Modifiers, TestAppContext};

    #[gpui::test]
    fn drawing_changes_exported_pixels_and_undo_restores_the_image(cx: &mut TestAppContext) {
        let background = [216, 234, 250, 255];
        let source = background.repeat(40 * 20);
        let (page, cx) = cx.add_window_view(|_, cx| {
            let mut page = AnnotationPage::new(Palette::for_mode(ThemeMode::Dark), cx);
            let preview = Image::from_bytes(ImageFormat::Png, encode_png(40, 20, &source).unwrap());
            page.source = Some(preview.to_image_data(cx.svg_renderer()).unwrap());
            page
        });
        cx.simulate_resize(size(px(520.), px(480.)));
        cx.run_until_parked();

        let image = cx.debug_bounds("annotation-canvas").unwrap();
        let offset = point(image.size.width / 4., px(0.));
        let start = image.center() - offset;
        let end = image.center() + offset;
        let modifiers = Modifiers::none();
        cx.simulate_mouse_move(start, None, modifiers);
        cx.simulate_mouse_down(start, MouseButton::Left, modifiers);
        cx.simulate_mouse_move(end, MouseButton::Left, modifiers);
        cx.simulate_mouse_up(end, MouseButton::Left, modifiers);
        cx.run_until_parked();

        let exported = cx.update(|_, cx| {
            let page = page.read(cx);
            assert_eq!(page.marks.len(), 1);
            compose_png(page.source.as_ref().unwrap(), &page.marks).unwrap()
        });
        let mut decoded = png::Decoder::new(std::io::Cursor::new(exported))
            .read_info()
            .unwrap();
        let mut pixels = vec![0; decoded.output_buffer_size()];
        let shape = decoded.next_frame(&mut pixels).unwrap();
        assert_eq!((shape.width, shape.height), (40, 20));
        let center = (10 * 40 + 20) * 4;
        assert_eq!(&pixels[center..center + 4], &INK);
        assert_eq!(&pixels[..4], &background);

        let undo = cx.debug_bounds("annotation-undo").unwrap().center();
        cx.simulate_mouse_move(undo, None, modifiers);
        cx.simulate_click(undo, modifiers);
        cx.run_until_parked();
        cx.update(|_, cx| {
            let page = page.read(cx);
            assert!(page.marks.is_empty());
            let restored = compose_png(page.source.as_ref().unwrap(), &page.marks).unwrap();
            assert_eq!(restored, encode_png(40, 20, &source).unwrap());
        });
    }
}
