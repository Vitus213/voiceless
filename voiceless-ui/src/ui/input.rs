// The entity input handler and paint integration adapt GPUI 0.2.2's examples/input.rs.
// Copyright 2022–2025 Zed Industries, Inc. (MIT OR Apache-2.0).

use std::{borrow::Cow, cell::RefCell, ops::Range, rc::Rc};

use gpui::{
    App, AvailableSpace, Bounds, ClipboardItem, ContentMask, Context, CursorStyle, Element,
    ElementId, ElementInputHandler, Entity, EntityInputHandler, EventEmitter, FocusHandle,
    Focusable, GlobalElementId, InspectorElementId, IntoElement, KeyBinding, LayoutId, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Render, SharedString, Style,
    TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window, WrappedLine, actions, div, fill,
    point, prelude::*, px, relative, size,
};
use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

use crate::theme::Palette;

actions!(
    text_input,
    [
        Backspace,
        Delete,
        Left,
        Right,
        Up,
        Down,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        Home,
        End,
        SelectHome,
        SelectEnd,
        SelectAll,
        Paste,
        Copy,
        Cut,
        InsertLineBreak,
        FocusNext,
        FocusPrevious,
    ]
);

pub fn register_keybindings(cx: &mut App) {
    let field = Some("TextInput");
    let multiline = Some("TextInput && multiline");
    let (all, paste, copy, cut) = if cfg!(target_os = "macos") {
        ("cmd-a", "cmd-v", "cmd-c", "cmd-x")
    } else {
        ("ctrl-a", "ctrl-v", "ctrl-c", "ctrl-x")
    };
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, field),
        KeyBinding::new("delete", Delete, field),
        KeyBinding::new("left", Left, field),
        KeyBinding::new("right", Right, field),
        KeyBinding::new("shift-left", SelectLeft, field),
        KeyBinding::new("shift-right", SelectRight, field),
        KeyBinding::new("up", Up, multiline),
        KeyBinding::new("down", Down, multiline),
        KeyBinding::new("shift-up", SelectUp, multiline),
        KeyBinding::new("shift-down", SelectDown, multiline),
        KeyBinding::new("home", Home, field),
        KeyBinding::new("end", End, field),
        KeyBinding::new("shift-home", SelectHome, field),
        KeyBinding::new("shift-end", SelectEnd, field),
        KeyBinding::new(all, SelectAll, field),
        KeyBinding::new(paste, Paste, field),
        KeyBinding::new(copy, Copy, field),
        KeyBinding::new(cut, Cut, field),
        KeyBinding::new("enter", InsertLineBreak, multiline),
        KeyBinding::new("shift-enter", InsertLineBreak, multiline),
        KeyBinding::new("tab", FocusNext, field),
        KeyBinding::new("shift-tab", FocusPrevious, field),
    ]);
}

pub struct TextChanged;

#[derive(Clone, Copy, Default)]
struct Caret {
    offset: usize,
    before_wrap: bool,
}

impl From<usize> for Caret {
    fn from(offset: usize) -> Self {
        Self {
            offset,
            before_wrap: false,
        }
    }
}

struct Composition {
    original: SharedString,
    range: Range<usize>,
}

pub struct TextInput {
    focus_handle: FocusHandle,
    content: SharedString,
    hint: SharedString,
    palette: Palette,
    masked: bool,
    multiline: bool,
    anchor: usize,
    caret: Caret,
    preferred_x: Option<Pixels>,
    composition: Option<Composition>,
    last_layout: Option<InputLayout>,
    dragging: bool,
    blur_subscription: Option<gpui::Subscription>,
}

impl TextInput {
    pub fn new(
        initial: impl Into<SharedString>,
        hint: impl Into<SharedString>,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Self {
        let content = initial.into();
        let end = content.len();
        Self {
            focus_handle: cx.focus_handle().tab_stop(true),
            content,
            hint: hint.into(),
            palette,
            masked: false,
            multiline: false,
            anchor: end,
            caret: end.into(),
            preferred_x: None,
            composition: None,
            last_layout: None,
            dragging: false,
            blur_subscription: None,
        }
    }

    pub fn text(&self) -> &str {
        &self.content
    }

    pub(crate) fn shared_text(&self) -> SharedString {
        self.content.clone()
    }

    /// Synchronize from a caller's model without emitting an edit event.
    pub fn set_text(&mut self, value: impl Into<SharedString>, cx: &mut Context<Self>) {
        let value = value.into();
        if self.content != value || self.composition.is_some() {
            self.content = value;
            self.caret = self.content.len().into();
            self.anchor = self.caret.offset;
            self.preferred_x = None;
            self.composition = None;
            cx.notify();
        }
    }

    pub fn set_hint(&mut self, hint: impl Into<SharedString>, cx: &mut Context<Self>) {
        let hint = hint.into();
        if self.hint != hint {
            self.hint = hint;
            cx.notify();
        }
    }

    pub fn set_palette(&mut self, palette: Palette, cx: &mut Context<Self>) {
        let previous = self.palette;
        self.palette = palette;
        if previous.card_2 != palette.card_2
            || previous.edge != palette.edge
            || previous.text != palette.text
            || previous.muted != palette.muted
            || previous.accent != palette.accent
        {
            cx.notify();
        }
    }

    pub fn focus(&self, window: &mut Window) {
        self.focus_handle.focus(window);
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus_handle.is_focused(window)
    }

    pub fn masked(mut self, masked: bool) -> Self {
        self.masked = masked;
        self
    }

    pub fn multiline(mut self, multiline: bool) -> Self {
        self.multiline = multiline;
        self
    }

    fn selection(&self) -> Range<usize> {
        self.anchor.min(self.caret.offset)..self.anchor.max(self.caret.offset)
    }

    fn layout(&self) -> Option<&InputLayout> {
        self.last_layout
            .as_ref()
            .filter(|layout| std::ptr::eq(layout.source.as_str(), self.content.as_str()))
    }

    fn set_caret(&mut self, caret: Caret, extend: bool, cx: &mut Context<Self>) {
        self.finish_composition(cx);
        self.caret = caret;
        if !extend {
            self.anchor = caret.offset;
        }
        self.preferred_x = None;
        cx.notify();
    }

    fn grapheme_boundary(&self, right: bool) -> usize {
        let text = self.content.as_str();
        let mut cursor = GraphemeCursor::new(self.caret.offset, text.len(), true);
        if right {
            cursor
                .next_boundary(text, 0)
                .ok()
                .flatten()
                .unwrap_or(text.len())
        } else {
            cursor.prev_boundary(text, 0).ok().flatten().unwrap_or(0)
        }
    }

    fn move_horizontal(&mut self, right: bool, extend: bool, cx: &mut Context<Self>) {
        let selection = self.selection();
        let offset = if extend || selection.is_empty() {
            self.grapheme_boundary(right)
        } else if right {
            selection.end
        } else {
            selection.start
        };
        self.set_caret(offset.into(), extend, cx);
    }

    fn move_vertical(&mut self, down: bool, extend: bool, cx: &mut Context<Self>) {
        let Some(layout) = self.layout() else { return };
        let row = layout.row_for_caret(self.caret);
        let target = if down { row + 1 } else { row.saturating_sub(1) };
        if target == row || target >= layout.rows.len() {
            return;
        }
        let x = self
            .preferred_x
            .unwrap_or_else(|| layout.caret_position(self.caret).x);
        let caret = layout.hit_in_row(target, x);
        self.set_caret(caret, extend, cx);
        self.preferred_x = Some(x);
    }

    fn move_line_edge(&mut self, end: bool, extend: bool, cx: &mut Context<Self>) {
        let caret = if self.multiline
            && let Some(layout) = self.layout()
        {
            let row = &layout.rows[layout.row_for_caret(self.caret)];
            if end {
                layout.row_end(row)
            } else {
                layout.offsets.source_at(row.range.start).into()
            }
        } else {
            let offset = if end { self.content.len() } else { 0 };
            offset.into()
        };
        self.set_caret(caret, extend, cx);
    }

    fn select_all(&mut self, cx: &mut Context<Self>) {
        self.set_caret(self.content.len().into(), false, cx);
        self.anchor = 0;
    }

    fn delete(&mut self, forward: bool, cx: &mut Context<Self>) {
        let selection = self.selection();
        let range = if let Some(composition) = &self.composition {
            composition.range.clone()
        } else if selection.is_empty() {
            let boundary = self.grapheme_boundary(forward);
            boundary.min(self.caret.offset)..boundary.max(self.caret.offset)
        } else {
            selection
        };
        self.commit_replacement(range, "", cx);
    }

    fn copy(&self, cx: &mut Context<Self>) {
        let selection = self.selection();
        if !self.masked && !selection.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[selection].to_owned(),
            ));
        }
    }

    fn cut(&mut self, cx: &mut Context<Self>) {
        let selection = self.selection();
        if !self.masked && !selection.is_empty() {
            self.copy(cx);
            self.commit_replacement(selection, "", cx);
        }
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.commit_replacement(self.replacement_range(None), &text, cx);
        }
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus(window);
        self.dragging = true;
        let caret = self
            .layout()
            .map_or(self.caret, |layout| layout.hit(event.position));
        self.set_caret(caret, event.modifiers.shift, cx);
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.dragging
            && event.pressed_button == Some(MouseButton::Left)
            && let Some(layout) = self.layout()
        {
            self.set_caret(layout.hit(event.position), true, cx);
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.dragging = false;
    }

    fn replacement_range(&self, range: Option<Range<usize>>) -> Range<usize> {
        if let Some(range) = range {
            from_utf16_range(&self.content, range)
        } else if let Some(composition) = &self.composition {
            composition.range.clone()
        } else {
            self.selection()
        }
    }

    fn replace(&mut self, range: &Range<usize>, text: &str) -> bool {
        let changed = &self.content[range.clone()] != text;
        if changed {
            let mut content = String::with_capacity(self.content.len() - range.len() + text.len());
            content.push_str(&self.content[..range.start]);
            content.push_str(text);
            content.push_str(&self.content[range.end..]);
            self.content = content.into();
        }
        self.anchor = range.start + text.len();
        self.caret = self.anchor.into();
        self.preferred_x = None;
        changed
    }

    fn commit_replacement(&mut self, range: Range<usize>, text: &str, cx: &mut Context<Self>) {
        let composition = self.composition.take();
        let text = if self.multiline {
            Cow::Borrowed(text)
        } else {
            flatten_lines(text)
        };
        let changed = self.replace(&range, &text);
        if composition.map_or(changed, |composition| self.content != composition.original) {
            cx.emit(TextChanged);
        }
        cx.notify();
    }

    fn finish_composition(&mut self, cx: &mut Context<Self>) {
        if let Some(composition) = self.composition.take() {
            if self.content != composition.original {
                cx.emit(TextChanged);
            }
            cx.notify();
        }
    }
}

fn flatten_lines(text: &str) -> Cow<'_, str> {
    if text.contains(['\r', '\n']) {
        Cow::Owned(text.replace(['\r', '\n'], " "))
    } else {
        Cow::Borrowed(text)
    }
}

fn from_utf16(text: &str, offset: usize) -> usize {
    let mut units = 0;
    for (index, ch) in text.char_indices() {
        if units >= offset {
            return index;
        }
        units += ch.len_utf16();
    }
    text.len()
}

fn from_utf16_range(text: &str, range: Range<usize>) -> Range<usize> {
    let start = from_utf16(text, range.start);
    start..from_utf16(text, range.end).max(start)
}

fn to_utf16(text: &str, offset: usize) -> usize {
    text[..offset].encode_utf16().count()
}

fn to_utf16_range(text: &str, range: Range<usize>) -> Range<usize> {
    to_utf16(text, range.start)..to_utf16(text, range.end)
}

impl EventEmitter<TextChanged> for TextInput {}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = from_utf16_range(&self.content, range);
        *actual = Some(to_utf16_range(&self.content, range.clone()));
        Some(self.content[range].to_owned())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: to_utf16_range(&self.content, self.selection()),
            reversed: self.caret.offset < self.anchor,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.composition
            .as_ref()
            .map(|composition| to_utf16_range(&self.content, composition.range.clone()))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.finish_composition(cx);
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if range.is_none() && !self.multiline && matches!(text, "\n" | "\r" | "\r\n") {
            return;
        }
        self.commit_replacement(self.replacement_range(range), text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected_in_mark: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = self.replacement_range(range);
        let original = self
            .composition
            .take()
            .map_or_else(|| self.content.clone(), |composition| composition.original);
        let text = if self.multiline {
            Cow::Borrowed(text)
        } else {
            flatten_lines(text)
        };
        self.replace(&range, &text);
        self.composition = Some(Composition {
            original,
            range: range.start..self.caret.offset,
        });
        if let Some(selection) = selected_in_mark {
            let selection = from_utf16_range(&text, selection);
            self.anchor = range.start + selection.start;
            self.caret = (range.start + selection.end).into();
        }
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let layout = self.layout()?;
        let range = from_utf16_range(&self.content, range);
        if range.is_empty() && range.start == self.caret.offset {
            return Some(Bounds::new(
                layout.caret_position(self.caret),
                size(px(1.), layout.line_height),
            ));
        }
        let start = layout.position(range.start);
        let end = layout.position(range.end);
        // Give the IME a rectangle on the first row containing the queried range.
        let right = if start.y == end.y {
            end.x
        } else {
            let row = &layout.rows[layout.row_for_caret(range.start.into())];
            layout.x_in_row(row, row.range.end)
        };
        Some(Bounds::from_corners(
            point(start.x.min(right), start.y),
            point(
                start.x.max(right).max(start.x + px(1.)),
                start.y + layout.line_height,
            ),
        ))
    }

    fn character_index_for_point(
        &mut self,
        position: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let layout = self.layout()?;
        layout
            .bounds
            .contains(&position)
            .then(|| to_utf16(&self.content, layout.hit(position).offset))
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.blur_subscription.is_none() {
            self.blur_subscription =
                Some(cx.on_blur(&self.focus_handle, window, |input, _, cx| {
                    input.dragging = false;
                    input.finish_composition(cx);
                    cx.notify();
                }));
        }
        let palette = self.palette;
        div()
            .debug_selector(|| "text-input-control".into())
            .key_context(if self.multiline {
                "TextInput multiline"
            } else {
                "TextInput"
            })
            .track_focus(&self.focus_handle)
            .cursor(CursorStyle::IBeam)
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .bg(palette.card_2)
            .border_1()
            .border_color(if self.is_focused(window) {
                palette.accent
            } else {
                palette.edge
            })
            .rounded(px(7.))
            .px(px(10.))
            .py(px(6.))
            .text_size(px(13.))
            .line_height(px(20.))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_action(cx.listener(|input, _: &Backspace, _, cx| input.delete(false, cx)))
            .on_action(cx.listener(|input, _: &Delete, _, cx| input.delete(true, cx)))
            .on_action(
                cx.listener(|input, _: &Left, _, cx| input.move_horizontal(false, false, cx)),
            )
            .on_action(
                cx.listener(|input, _: &Right, _, cx| input.move_horizontal(true, false, cx)),
            )
            .on_action(
                cx.listener(|input, _: &SelectLeft, _, cx| input.move_horizontal(false, true, cx)),
            )
            .on_action(
                cx.listener(|input, _: &SelectRight, _, cx| input.move_horizontal(true, true, cx)),
            )
            .on_action(cx.listener(|input, _: &Up, _, cx| input.move_vertical(false, false, cx)))
            .on_action(cx.listener(|input, _: &Down, _, cx| input.move_vertical(true, false, cx)))
            .on_action(
                cx.listener(|input, _: &SelectUp, _, cx| input.move_vertical(false, true, cx)),
            )
            .on_action(
                cx.listener(|input, _: &SelectDown, _, cx| input.move_vertical(true, true, cx)),
            )
            .on_action(cx.listener(|input, _: &Home, _, cx| input.move_line_edge(false, false, cx)))
            .on_action(cx.listener(|input, _: &End, _, cx| input.move_line_edge(true, false, cx)))
            .on_action(
                cx.listener(|input, _: &SelectHome, _, cx| input.move_line_edge(false, true, cx)),
            )
            .on_action(
                cx.listener(|input, _: &SelectEnd, _, cx| input.move_line_edge(true, true, cx)),
            )
            .on_action(cx.listener(|input, _: &SelectAll, _, cx| input.select_all(cx)))
            .on_action(cx.listener(|input, _: &Paste, _, cx| input.paste(cx)))
            .on_action(cx.listener(|input, _: &Copy, _, cx| input.copy(cx)))
            .on_action(cx.listener(|input, _: &Cut, _, cx| input.cut(cx)))
            .on_action(cx.listener(|input, _: &InsertLineBreak, _, cx| {
                input.commit_replacement(input.replacement_range(None), "\n", cx);
            }))
            .on_action(|_: &FocusNext, window, _| window.focus_next())
            .on_action(|_: &FocusPrevious, window, _| window.focus_prev())
            .child(TextElement { input: cx.entity() })
    }
}

#[derive(Default)]
enum OffsetMap {
    #[default]
    Identity,
    Placeholder,
    Transformed(Vec<(usize, usize)>),
}

impl OffsetMap {
    fn display_at(&self, source: usize) -> usize {
        match self {
            Self::Identity => source,
            Self::Placeholder => 0,
            Self::Transformed(offsets) => {
                offsets[offsets.partition_point(|&(s, _)| s <= source) - 1].1
            }
        }
    }

    fn source_at(&self, display: usize) -> usize {
        match self {
            Self::Identity => display,
            Self::Placeholder => 0,
            Self::Transformed(offsets) => {
                offsets[offsets.partition_point(|&(_, d)| d <= display) - 1].0
            }
        }
    }
}

fn display_string(text: &SharedString, multiline: bool, masked: bool) -> (SharedString, OffsetMap) {
    if !masked && !text.contains('\r') {
        let display = if !multiline && text.contains('\n') {
            text.replace('\n', " ").into()
        } else {
            text.clone()
        };
        return (display, OffsetMap::Identity);
    }

    let mut display = String::with_capacity(text.len());
    let mut offsets = vec![(0, 0)];
    for (start, grapheme) in text.grapheme_indices(true) {
        if matches!(grapheme, "\r\n" | "\r" | "\n") {
            display.push(if multiline { '\n' } else { ' ' });
        } else if masked {
            display.push('•');
        } else {
            offsets.extend(
                grapheme
                    .char_indices()
                    .skip(1)
                    .map(|(i, _)| (start + i, display.len() + i)),
            );
            display.push_str(grapheme);
        }
        offsets.push((start + grapheme.len(), display.len()));
    }
    (display.into(), OffsetMap::Transformed(offsets))
}

struct VisualRow {
    line: usize,
    line_start: usize,
    range: Range<usize>,
    origin_x: Pixels,
    before_wrap: bool,
}

struct InputLayout {
    source: SharedString,
    offsets: OffsetMap,
    lines: Vec<WrappedLine>,
    rows: Vec<VisualRow>,
    bounds: Bounds<Pixels>,
    line_height: Pixels,
    scroll_x: Pixels,
}

impl InputLayout {
    fn row_for_caret(&self, caret: Caret) -> usize {
        let display = self.offsets.display_at(caret.offset);
        let row = self
            .rows
            .partition_point(|row| row.range.start <= display)
            .saturating_sub(1);
        if caret.before_wrap && row > 0 && self.rows[row - 1].range.end == display {
            row - 1
        } else {
            row
        }
    }

    fn x_in_row(&self, row: &VisualRow, index: usize) -> Pixels {
        self.bounds.left() - self.scroll_x
            + self.lines[row.line]
                .unwrapped_layout
                .x_for_index(index - row.line_start)
            - row.origin_x
    }

    fn row_y(&self, row: usize) -> Pixels {
        self.bounds.top() + self.line_height * row
    }

    fn caret_position(&self, caret: Caret) -> Point<Pixels> {
        let row = self.row_for_caret(caret);
        point(
            self.x_in_row(&self.rows[row], self.offsets.display_at(caret.offset)),
            self.row_y(row),
        )
    }

    fn position(&self, offset: usize) -> Point<Pixels> {
        self.caret_position(offset.into())
    }

    fn row_end(&self, row: &VisualRow) -> Caret {
        Caret {
            offset: self.offsets.source_at(row.range.end),
            before_wrap: row.before_wrap,
        }
    }

    fn hit_in_row(&self, row: usize, x: Pixels) -> Caret {
        let row = &self.rows[row];
        let line = &self.lines[row.line];
        let line_x = x - self.bounds.left() + self.scroll_x + row.origin_x;
        let index = row.line_start + line.unwrapped_layout.closest_index_for_x(line_x);
        if index >= row.range.end {
            self.row_end(row)
        } else {
            self.offsets.source_at(index.max(row.range.start)).into()
        }
    }

    fn hit(&self, position: Point<Pixels>) -> Caret {
        if self.rows.len() > 1 && position.y < self.bounds.top() {
            return 0.into();
        }
        let row = ((position.y - self.bounds.top()) / self.line_height) as usize;
        if self.rows.len() > 1 && row >= self.rows.len() {
            return self.source.len().into();
        }
        self.hit_in_row(row.min(self.rows.len() - 1), position.x)
    }

    fn paint_selection(&self, selection: Range<usize>, color: gpui::Hsla, window: &mut Window) {
        let start = self.offsets.display_at(selection.start);
        let end = self.offsets.display_at(selection.end);
        for (index, row) in self.rows.iter().enumerate() {
            if row.range.start >= end || row.range.end < start {
                continue;
            }
            let left = self.x_in_row(row, start.max(row.range.start));
            let mut right = self.x_in_row(row, end.min(row.range.end));
            if end > row.range.end && !row.before_wrap {
                // Show a selected hard line break even on an empty line.
                right += px(5.);
            }
            if left != right {
                let y = self.row_y(index);
                window.paint_quad(fill(
                    Bounds::from_corners(
                        point(left.min(right), y),
                        point(left.max(right), y + self.line_height),
                    ),
                    color,
                ));
            }
        }
    }
}

fn visual_rows(lines: &[WrappedLine]) -> Vec<VisualRow> {
    let mut rows = Vec::with_capacity(lines.len());
    let mut line_start = 0;
    for (index, line) in lines.iter().enumerate() {
        let mut start = 0;
        let mut origin_x = px(0.);
        for boundary in line.wrap_boundaries() {
            let glyph = &line.runs()[boundary.run_ix].glyphs[boundary.glyph_ix];
            rows.push(VisualRow {
                line: index,
                line_start,
                range: line_start + start..line_start + glyph.index,
                origin_x,
                before_wrap: true,
            });
            start = glyph.index;
            origin_x = glyph.position.x;
        }
        rows.push(VisualRow {
            line: index,
            line_start,
            range: line_start + start..line_start + line.len(),
            origin_x,
            before_wrap: false,
        });
        line_start += line.len() + 1;
    }
    rows
}

struct TextElement {
    input: Entity<TextInput>,
}

struct LayoutRequest {
    text: Rc<PreparedText>,
    offsets: OffsetMap,
}

type MeasuredText = (Option<Pixels>, Vec<WrappedLine>);

struct PreparedText {
    display: SharedString,
    runs: Vec<TextRun>,
    font_size: Pixels,
    line_height: Pixels,
    measured: RefCell<Option<MeasuredText>>,
}

impl PreparedText {
    fn shape(&self, width: Option<Pixels>, window: &Window) -> Vec<WrappedLine> {
        window
            .text_system()
            .shape_text(
                self.display.clone(),
                self.font_size,
                &self.runs,
                width,
                None,
            )
            .expect("GPUI shapes at least one line of input text")
            .into_vec()
    }
}

impl IntoElement for TextElement {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for TextElement {
    type RequestLayoutState = LayoutRequest;
    type PrepaintState = Option<InputLayout>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let input = self.input.read(cx);
        let placeholder = input.content.is_empty();
        let (display, offsets) = if placeholder {
            (
                display_string(&input.hint, input.multiline, false).0,
                OffsetMap::Placeholder,
            )
        } else {
            display_string(&input.content, input.multiline, input.masked)
        };
        let style = window.text_style();
        let mut run = style.to_run(display.len());
        run.color = if placeholder {
            input.palette.muted
        } else {
            input.palette.text
        };
        let runs = if let Some(marked) = input
            .composition
            .as_ref()
            .filter(|marked| !marked.range.is_empty())
        {
            let start = offsets.display_at(marked.range.start);
            let end = offsets.display_at(marked.range.end);
            vec![
                TextRun {
                    len: start,
                    ..run.clone()
                },
                TextRun {
                    len: end - start,
                    underline: Some(UnderlineStyle {
                        color: Some(run.color),
                        thickness: px(1.),
                        wavy: false,
                    }),
                    ..run.clone()
                },
                TextRun {
                    len: display.len() - end,
                    ..run
                },
            ]
        } else {
            vec![run]
        };
        let text = Rc::new(PreparedText {
            display,
            runs,
            font_size: style.font_size.to_pixels(window.rem_size()),
            line_height: window.line_height(),
            measured: RefCell::new(None),
        });
        let mut element_style = Style::default();
        element_style.size.width = relative(1.).into();
        let id = if input.multiline {
            let text = text.clone();
            window.request_measured_layout(element_style, move |known, available, window, _| {
                let width = known.width.or(match available.width {
                    AvailableSpace::Definite(width) => Some(width),
                    _ => None,
                });
                let wrap_width = width.map(wrap_width);
                let mut measured = text.measured.borrow_mut();
                if measured
                    .as_ref()
                    .is_none_or(|(previous, _)| *previous != wrap_width)
                {
                    *measured = Some((wrap_width, text.shape(wrap_width, window)));
                }
                let lines = &measured.as_ref().unwrap().1;
                let line_count: usize = lines
                    .iter()
                    .map(|line| line.wrap_boundaries().len() + 1)
                    .sum();
                let width = width.unwrap_or_else(|| {
                    lines
                        .iter()
                        .map(|line| line.width())
                        .fold(px(0.), Pixels::max)
                });
                size(width, text.line_height * line_count.max(3))
            })
        } else {
            element_style.size.height = text.line_height.into();
            window.request_layout(element_style, [], cx)
        };
        (id, LayoutRequest { text, offsets })
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        request: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let width = input.multiline.then(|| wrap_width(bounds.size.width));
        let lines = request
            .text
            .measured
            .take()
            .filter(|(measured, _)| *measured == width)
            .map_or_else(|| request.text.shape(width, window), |(_, lines)| lines);
        let rows = visual_rows(&lines);
        let mut layout = InputLayout {
            source: input.content.clone(),
            offsets: std::mem::take(&mut request.offsets),
            lines,
            rows,
            bounds,
            line_height: request.text.line_height,
            scroll_x: px(0.),
        };
        if !input.multiline && !input.content.is_empty() {
            let caret_x = layout.caret_position(input.caret).x - bounds.left();
            let viewport = wrap_width(bounds.size.width);
            let max_scroll = (layout.lines[0].width() - viewport).max(px(0.));
            let old_scroll = input
                .last_layout
                .as_ref()
                .map_or(px(0.), |layout| layout.scroll_x);
            layout.scroll_x = old_scroll
                .min(caret_x)
                .max(caret_x - viewport)
                .clamp(px(0.), max_scroll);
        }
        Some(layout)
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let layout = prepaint
            .take()
            .expect("input must be laid out before painting");
        let input = self.input.read(cx);
        let focused = input.is_focused(window);
        let handle = input.focus_handle.clone();
        let caret = input.caret;
        let selection = input.selection();
        let has_selection = !selection.is_empty();
        let accent = input.palette.accent;
        window.handle_input(
            &handle,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            if has_selection {
                layout.paint_selection(
                    selection,
                    accent.opacity(if focused { 0.32 } else { 0.16 }),
                    window,
                );
            }
            let origin_x = bounds.left() - layout.scroll_x;
            let mut y = bounds.top();
            for line in &layout.lines {
                let _ = line.paint(
                    point(origin_x, y),
                    layout.line_height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
                y += line.size(layout.line_height).height;
            }
            if focused && !has_selection {
                let position = layout.caret_position(caret) + point(px(0.), px(2.));
                window.paint_quad(fill(
                    Bounds::new(position, size(px(1.), layout.line_height - px(4.))),
                    accent,
                ));
            }
        });
        self.input
            .update(cx, |input, _| input.last_layout = Some(layout));
    }
}

fn wrap_width(width: Pixels) -> Pixels {
    (width - px(2.)).max(px(1.))
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc};

    use gpui::{InputHandler, Modifiers, TestAppContext};

    use super::*;
    use crate::theme::ThemeMode;

    fn palette() -> Palette {
        Palette::for_mode(ThemeMode::Dark)
    }

    #[gpui::test]
    fn pointer_selection_and_keyboard_editing(cx: &mut TestAppContext) {
        cx.update(register_keybindings);
        let (input, cx) =
            cx.add_window_view(|_, cx| TextInput::new("a界b", "Search", palette(), cx));
        let (start, end) = input.read_with(cx, |input, _| {
            let layout = input.last_layout.as_ref().unwrap();
            let on_text = point(px(0.), layout.line_height / 2.);
            (layout.position(1) + on_text, layout.position(4) + on_text)
        });
        let changes = Rc::new(Cell::new(0));
        let _subscription = cx.update(|_, cx| {
            let changes = changes.clone();
            cx.subscribe(&input, move |_, _: &TextChanged, _| {
                changes.set(changes.get() + 1)
            })
        });

        cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
        cx.simulate_keystrokes("x home backspace end enter");
        assert_eq!(
            input.read_with(cx, |input, _| input.text().to_owned()),
            "axb"
        );
        assert_eq!(changes.get(), 1);

        cx.update(|_, cx| input.update(cx, |input, cx| input.set_text("a👩‍💻", cx)));
        assert_eq!(changes.get(), 1);
        cx.simulate_keystrokes("backspace");
        assert_eq!(input.read_with(cx, |input, _| input.text().to_owned()), "a");
        assert_eq!(changes.get(), 2);
    }

    #[gpui::test]
    fn multiline_paste_return_and_pointer_use_the_correct_row(cx: &mut TestAppContext) {
        cx.update(register_keybindings);
        let (input, cx) = cx.add_window_view(|window, cx| {
            let input = TextInput::new("first\n\n第三", "", palette(), cx).multiline(true);
            input.focus(window);
            input
        });
        cx.simulate_keystrokes("end enter");
        cx.write_to_clipboard(ClipboardItem::new_string("a\nb\n".into()));
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-v"
        } else {
            "ctrl-v"
        });
        assert_eq!(
            input.read_with(cx, |input, _| input.text().to_owned()),
            "first\n\n第三\na\nb\n"
        );
        let empty_row = input.read_with(cx, |input, _| {
            let layout = input.last_layout.as_ref().unwrap();
            assert_eq!(layout.rows.len(), 6);
            layout.position(6) + point(px(2.), layout.line_height / 2.)
        });
        cx.simulate_click(empty_row, Modifiers::none());
        cx.simulate_keystrokes("2");
        assert_eq!(
            input.read_with(cx, |input, _| input.text().to_owned()),
            "first\n2\n第三\na\nb\n"
        );
        cx.simulate_keystrokes("up end shift-left");
        assert_eq!(input.read_with(cx, |input, _| input.selection()), 4..5);
    }

    #[gpui::test]
    fn wrapped_text_preserves_crlf_and_wrap_caret_affinity(cx: &mut TestAppContext) {
        cx.update(register_keybindings);
        let source = "one two three four five six seven\r\nnext line";
        let (input, cx) = cx.add_window_view(|window, cx| {
            let input = TextInput::new(source, "", palette(), cx).multiline(true);
            input.focus(window);
            input
        });
        cx.simulate_resize(size(px(100.), px(400.)));
        cx.run_until_parked();
        let (pointer, end) = input.read_with(cx, |input, _| {
            let layout = input.last_layout.as_ref().unwrap();
            assert_eq!(layout.lines.len(), 2);
            let row = &layout.rows[0];
            assert!(row.before_wrap);
            let end = layout.row_end(row);
            let pointer = layout.caret_position(end) + point(px(0.5), layout.line_height / 2.);
            (pointer, end.offset)
        });
        cx.simulate_click(pointer, Modifiers::none());
        input.read_with(cx, |input, _| {
            assert_eq!(input.caret.offset, end);
            assert!(input.caret.before_wrap);
            assert_eq!(input.text(), source);
        });
    }

    #[gpui::test]
    fn gpui_ime_ranges_use_utf16_and_events_follow_commit(cx: &mut TestAppContext) {
        let (input, cx) = cx.add_window_view(|window, cx| {
            let input = TextInput::new("a😀z", "", palette(), cx);
            input.focus(window);
            input
        });
        let changes = Rc::new(Cell::new(0));
        let _subscription = cx.update(|_, cx| {
            let changes = changes.clone();
            cx.subscribe(&input, move |_, _: &TextChanged, _| {
                changes.set(changes.get() + 1)
            })
        });
        cx.update(|window, cx| {
            let bounds = input.read(cx).last_layout.as_ref().unwrap().bounds;
            let mut handler = ElementInputHandler::new(bounds, input.clone());
            handler.replace_and_mark_text_in_range(Some(1..3), "候🙂", Some(1..3), window, cx);
            assert_eq!(handler.marked_text_range(window, cx), Some(1..4));
            let selection = handler.selected_text_range(false, window, cx).unwrap();
            assert_eq!(selection.range, 2..4);
            assert!(!selection.reversed);
        });
        assert_eq!(changes.get(), 0);
        cx.run_until_parked();
        cx.update(|window, cx| {
            let layout = input.read(cx).last_layout.as_ref().unwrap();
            let position = layout.position("a候".len()) + point(px(0.), layout.line_height / 2.);
            let mut handler = ElementInputHandler::new(layout.bounds, input.clone());
            assert_eq!(
                handler.character_index_for_point(position, window, cx),
                Some(2)
            );
            assert!(
                handler
                    .bounds_for_range(2..4, window, cx)
                    .unwrap()
                    .size
                    .width
                    > px(0.)
            );
            handler.replace_text_in_range(None, "好", window, cx);
            assert_eq!(handler.marked_text_range(window, cx), None);
            let mut actual = None;
            assert_eq!(
                handler
                    .text_for_range(1..2, &mut actual, window, cx)
                    .as_deref(),
                Some("好")
            );
            assert_eq!(actual, Some(1..2));
        });
        assert_eq!(
            input.read_with(cx, |input, _| input.text().to_owned()),
            "a好z"
        );
        assert_eq!(changes.get(), 1);
    }

    #[gpui::test]
    fn masked_field_shapes_grapheme_bullets_and_suppresses_copy(cx: &mut TestAppContext) {
        cx.update(register_keybindings);
        let (input, cx) = cx.add_window_view(|window, cx| {
            let input = TextInput::new("e\u{301}🔑", "", palette(), cx).masked(true);
            input.focus(window);
            input
        });
        input.read_with(cx, |input, _| {
            let layout = input.last_layout.as_ref().unwrap();
            assert_eq!(layout.lines[0].text.as_ref(), "••");
        });
        cx.write_to_clipboard(ClipboardItem::new_string("keep".into()));
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-a cmd-c"
        } else {
            "ctrl-a ctrl-c"
        });
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some("keep")
        );
    }
}
