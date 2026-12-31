use std::{
    collections::VecDeque,
    hash::{Hash, Hasher},
};

use bytemuck::Zeroable as _;
use rustc_hash::{FxHashSet, FxHasher};

use crate::{
    Anchor, Art, DrawList, Lang, PointerButton, Rect, Slot, Text, UiEvent, Width,
    art::{self, Slice},
    draw::{Colour, Quad, SLICE_QUADS, WHITE},
    focus::{Fired, Id, Kind, List, Memory, Widget, needs_reader},
    text::Source,
};

/// Between two things, across and down.
pub(crate) const GAP: i32 = 4;
/// How high buttons and everything like them are.
pub(crate) const CONTROL: i32 = 20;
/// The height of a line of text.
pub(crate) const LINE: i32 = art::CELL.1 as i32;
/// Between the edge of a panel and what is in it.
const PADDING: i32 = 8;
/// Kept free around the screen.
const EDGE: i32 = 4;
/// What a list keeps around its content: its border, and room for the mark of the focus.
const INSET: i32 = 5;
/// The width of the bar beside a list, and what is between them.
const BAR: i32 = 6;
const BAR_GAP: i32 = 3;

/// Virtual pixels that a screen can count on.
const SMALLEST: (u32, u32) = (400, 240);
/// The largest scale.
const MAX_SCALE: u32 = 6;
/// Events that wait. More than a person makes, even if the game stands still for a while.
const MAX_EVENTS: usize = 4096;
/// Bytes of text that an input method shows while it composes.
const MAX_PREEDIT: usize = 256;

/// How many pixels a virtual pixel takes in a picture of this size: the most that leave a screen
/// 400×240 of them, from 1 to 6. `chosen` is what the player prefers, if that is less.
pub fn scale_for(size: (u32, u32), chosen: Option<u32>) -> u32 {
    let fits = (size.0 / SMALLEST.0).min(size.1 / SMALLEST.1);
    let fits = fits.clamp(1, MAX_SCALE);
    chosen.map_or(fits, |chosen| chosen.clamp(1, fits))
}

/// A click next to all widgets: with which button, and where it went down and came up.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Missed {
    pub button: PointerButton,
    pub from: (i32, i32),
    pub to: (i32, i32),
}

/// Where the next thing goes.
#[derive(Clone, Copy, Debug)]
struct Layout {
    area: Rect,
    /// The top of the line that comes next, or that is being filled.
    y: i32,
    /// Whether something is above `y` that needs a gap.
    filled: bool,
    row: Option<Row>,
}

/// Cells next to each other. After the last one a new line begins.
#[derive(Clone, Copy, Debug)]
struct Row {
    /// In [`Ui::cells`].
    first: usize,
    count: usize,
    next: usize,
    /// Of the highest thing in this line.
    height: i32,
}

impl Layout {
    fn new(area: Rect) -> Self {
        Self {
            area,
            y: area.y,
            filled: false,
            row: None,
        }
    }

    /// The height of everything so far.
    fn used(&self) -> i32 {
        self.y + self.row.map_or(0, |row| row.height) - self.area.y
    }
}

/// How a widget is doing. Returned by those that can be used in several ways.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Response {
    /// It was clicked, or confirmed while it had the focus.
    pub clicked: bool,
    /// The same with the right mouse button or [`UiEvent::Alternate`].
    pub alternate: bool,
    /// It has the focus. The pointer takes that along, so this is also what it points at.
    pub focused: bool,
    /// A mouse button is down on it.
    pub held: bool,
}

/// What screens draw with and ask. Each widget is a call that draws it below the one before and
/// says what the player did with it.
///
/// There is one `Ui` for the whole game. Hand it the size of the picture ([`Self::resize`]) and what
/// the player does ([`Self::push`]), run a frame with [`ScreenStack::frame`](crate::ScreenStack::frame),
/// and give the renderer [`Self::draw_list`].
///
/// Sizes are in virtual pixels, of which a screen always has at least 400×240.
#[derive(Debug)]
pub struct Ui {
    pub(crate) lang: Lang,
    widths: [u8; 256],
    /// Of the screen, in virtual pixels.
    size: (i32, i32),
    pub(crate) list: DrawList,

    pub(crate) queue: VecDeque<UiEvent>,
    /// In pixels of the picture, as the scale may change while it rests.
    pub(crate) pointer: Option<(f32, f32)>,
    /// Of the wheel, less than a virtual pixel.
    pub(crate) scroll_rest: f32,
    pub(crate) has_keyboard: bool,
    pub(crate) preedit: String,
    /// Whether the key of [`UiEvent::Shift`] is held.
    pub(crate) shift: bool,
    /// Whether what the player did last was done with the pointer.
    pub(crate) by_pointer: bool,
    /// A click next to all widgets in this frame: the button, where it went down and came up.
    pub(crate) outside: Option<Missed>,
    /// A button of the pointer is down, as far as [`Self::push`] has heard.
    button_down: bool,
    /// What hangs on the pointer in this frame.
    carried: Option<Slot>,
    /// Seconds since the caret last moved.
    pub(crate) caret_age: f32,
    /// Where text is being typed.
    pub(crate) caret: Option<Rect>,

    pub(crate) memory: Memory,
    /// Whether this screen is the one that the player uses.
    live: bool,
    /// The size has changed since the last frame of a live screen.
    resized: bool,
    /// What happened, and to which widget.
    pub(crate) fired: Option<(Id, Fired)>,
    pub(crate) cancelled: bool,

    /// Of this frame. They change places with those in `memory`.
    pub(crate) widgets: Vec<Widget>,
    lists: Vec<List>,
    ids: FxHashSet<Id>,

    at: Layout,
    cells: Vec<(i32, i32)>,
    pub(crate) clip: Rect,
    scope: u64,
    pub(crate) enabled: bool,
    pub(crate) layer: u8,
    in_list: Option<Id>,

    /// Not in use at the moment. A text that is drawn while another one is takes its own.
    buffers: Vec<String>,
    tip: String,
    has_tip: bool,
    last_focused: bool,
}

impl Ui {
    pub fn new(art: &Art, lang: Lang) -> Self {
        let mut ui = Self {
            lang,
            widths: *art.widths(),
            size: (0, 0),
            list: DrawList::default(),
            queue: VecDeque::new(),
            pointer: None,
            scroll_rest: 0.0,
            has_keyboard: true,
            preedit: String::new(),
            shift: false,
            by_pointer: true,
            outside: None,
            button_down: false,
            carried: None,
            caret_age: 0.0,
            caret: None,
            memory: Memory::default(),
            live: false,
            resized: false,
            fired: None,
            cancelled: false,
            widgets: Vec::new(),
            lists: Vec::new(),
            ids: FxHashSet::default(),
            at: Layout::new(Rect::default()),
            cells: Vec::new(),
            clip: Rect::default(),
            scope: 0,
            enabled: true,
            layer: 0,
            in_list: None,
            buffers: Vec::new(),
            tip: String::new(),
            has_tip: false,
            last_focused: false,
        };
        ui.resize(SMALLEST, None);
        ui
    }

    // What the game does with it.

    /// The size of the picture in pixels, and the scale that the player chose, if any. See
    /// [`scale_for`]. May be called every frame.
    pub fn resize(&mut self, size: (u32, u32), chosen: Option<u32>) {
        let scale = scale_for(size, chosen);
        let across = |pixels: u32| pixels.div_ceil(scale).min(1 << 14) as i32;
        let size = (across(size.0), across(size.1));
        self.resized |= (self.list.scale, self.size) != (scale, size);
        self.list.scale = scale;
        self.size = size;
    }

    /// Something that the player did. It is acted on in the next frame, or in a later one if
    /// something before it has to be acted on first. Nothing gets lost.
    pub fn push(&mut self, event: UiEvent) {
        match event {
            UiEvent::Press(_) => self.button_down = true,
            UiEvent::Release(_) | UiEvent::PointerGone => self.button_down = false,
            _ => {}
        }
        // Mice report hundreds of places a second, and only the last one matters, unless a button
        // is down: then every slot that is dragged over counts.
        if let (false, UiEvent::Pointer { .. }, Some(last @ UiEvent::Pointer { .. })) =
            (self.button_down, event, self.queue.back_mut())
        {
            *last = event;
        } else if self.queue.len() < MAX_EVENTS {
            self.queue.push_back(event);
        }
    }

    /// Text that was typed or pasted, or committed by an input method (`Ime::Commit`).
    pub fn push_text(&mut self, text: &str) {
        text.chars().for_each(|c| self.push(UiEvent::Text(c)));
    }

    /// What an input method shows before it is final (`Ime::Preedit`). Empty for nothing.
    pub fn set_preedit(&mut self, text: &str) {
        self.preedit.clear();
        let end = text.floor_char_boundary(MAX_PREEDIT);
        self.preedit.push_str(&text[..end]);
    }

    /// Without a keyboard, which is with a controller alone, text fields open a panel of letters.
    /// There is one unless this says otherwise.
    pub fn set_keyboard(&mut self, present: bool) {
        self.has_keyboard = present;
    }

    /// Replaces the texts, for another language.
    pub fn set_lang(&mut self, lang: Lang) {
        self.lang = lang;
    }

    /// The texts, for whoever has to look some up before the screens do.
    pub fn lang(&self) -> &Lang {
        &self.lang
    }

    /// Whether events wait for the next frame.
    pub fn is_busy(&self) -> bool {
        !self.queue.is_empty()
    }

    /// While text is being typed, where the caret is: x, y, width and height in pixels of the
    /// picture. The window should then allow an input method (`set_ime_allowed`), tell it this
    /// place (`set_ime_cursor_area`), and send letters as [`UiEvent::Text`] and nothing else.
    pub fn text_area(&self) -> Option<[u32; 4]> {
        let Rect { x, y, w, h } = self.caret?;
        let pixels = |length: i32| length.max(0) as u32 * self.list.scale;
        Some([pixels(x), pixels(y), pixels(w), pixels(h)])
    }

    /// Forgets what the player did, for when there is no screen that it was meant for.
    pub(crate) fn drop_input(&mut self) {
        self.queue.clear();
        self.preedit.clear();
        self.pointer = None;
        self.scroll_rest = 0.0;
        self.shift = false;
        self.button_down = false;
    }

    pub(crate) fn is_live(&self) -> bool {
        self.live
    }

    /// What the last frame drew.
    pub fn draw_list(&self) -> &DrawList {
        &self.list
    }

    // What a frame consists of.

    pub(crate) fn start_frame(&mut self, elapsed: f32) {
        self.list.quads.clear();
        self.caret = None;
        self.caret_age += elapsed;
    }

    /// Begins one screen, which has its own memory. Only a `live` one hears what the player does.
    pub(crate) fn begin(&mut self, memory: &mut Memory, live: bool) {
        std::mem::swap(&mut self.memory, memory);
        self.live = live;
        self.fired = None;
        self.cancelled = false;
        self.outside = None;
        self.carried = None;
        if live {
            self.memory.moved |= std::mem::take(&mut self.resized);
            self.take_input();
            self.memory.note_focus();
        } else {
            self.memory.held = None;
            self.memory.editing = None;
        }
        self.widgets.clear();
        self.lists.clear();
        self.ids.clear();
        self.cells.clear();
        self.at = Layout::new(self.screen().grown(-EDGE));
        self.clip = self.screen();
        self.scope = 0;
        self.enabled = true;
        self.layer = 0;
        self.in_list = None;
        self.has_tip = false;
        self.last_focused = false;
    }

    /// Runs a screen without input and forgets what it draws, to learn which widgets it has.
    pub(crate) fn learn(&mut self, memory: &mut Memory, screen: impl FnOnce(&mut Self)) {
        let drawn = self.list.quads.len();
        self.begin(memory, false);
        screen(self);
        self.end(memory);
        self.list.quads.truncate(drawn);
    }

    /// Ends it, and gives its memory back.
    pub(crate) fn end(&mut self, memory: &mut Memory) {
        if self.live {
            let ended = self.memory.ended.take();
            // A drag over a slot changes nothing about which widgets there are.
            let fired = self.fired.is_some_and(|(_, fired)| fired != Fired::Over);
            self.memory.used |=
                fired || self.cancelled || self.outside.is_some() || ended.is_some();
        }
        let editing = self.memory.editing.as_ref().map(|editing| editing.id);
        if let Some(id) = editing {
            if self.widgets.iter().any(|w| w.id == id) {
                self.letters();
            } else {
                self.memory.editing = None;
            }
        }
        std::mem::swap(&mut self.memory.widgets, &mut self.widgets);
        std::mem::swap(&mut self.memory.lists, &mut self.lists);
        self.memory.settle_focus();
        if self.live {
            self.memory.moved = false;
            if self.memory.editing.is_none() {
                self.preedit.clear();
            }
            self.mark_focus();
            self.draw_carried();
        }
        std::mem::swap(&mut self.memory, memory);
    }

    /// On top of everything: a frame around the widget with the focus, and what it has to say.
    fn mark_focus(&mut self) {
        let focus = self.memory.focus;
        let Some(&widget) = focus.and_then(|id| self.memory.find(id)) else {
            return;
        };
        let around = widget.rect.grown(art::FOCUS_REACH);
        self.list.slice(around, art::FOCUS, WHITE, widget.clip);
        if self.has_tip && self.carried.is_none() {
            self.draw_tip(widget);
        }
    }

    /// Over everything else: the stack on the pointer, at the pointer, or beside the focus for
    /// whoever does without one.
    fn draw_carried(&mut self) {
        let Some(carried) = self.carried else { return };
        let by_pointer = self.by_pointer.then(|| self.pointed()).flatten();
        let focus = self.memory.focus.and_then(|id| self.memory.find(id));
        let at = match (by_pointer, focus) {
            (Some((x, y)), _) => Some((x - 8, y - 8)),
            (None, Some(widget)) => Some((widget.rect.x + 8, widget.rect.y + 8)),
            (None, None) => None,
        };
        if let Some((x, y)) = at {
            self.clip = self.screen();
            self.draw_stack(Rect::new(x - 2, y - 2, 20, 20), &carried);
        }
    }

    /// Draws this stack as what hangs on the pointer, at the end of the frame.
    pub(crate) fn carry(&mut self, stack: Slot) {
        self.carried = Some(stack);
    }

    /// Whether the key is held that sends stacks across, see [`UiEvent::Shift`].
    pub(crate) fn shift(&self) -> bool {
        self.shift
    }

    /// Whether what the player did last was done with the pointer, and not with directions and
    /// buttons.
    pub(crate) fn by_pointer(&self) -> bool {
        self.by_pointer
    }

    /// Whether a button of the pointer is down on a widget of this screen.
    pub(crate) fn is_held(&self) -> bool {
        self.live && self.memory.held.is_some()
    }

    /// The button with which the player has just clicked next to all widgets and outside of
    /// `rect`, as far as they went down and came up there.
    pub(crate) fn clicked_outside(&self, rect: Rect) -> Option<PointerButton> {
        let Missed { button, from, to } = self.outside?;
        let is_out = |(x, y): (i32, i32)| !rect.contains(x, y);
        (is_out(from) && is_out(to)).then_some(button)
    }

    fn draw_tip(&mut self, of: Widget) {
        const PAD: i32 = 5;
        let beside = of.rect;
        let tip = std::mem::take(&mut self.tip);
        let screen = self.screen();
        let room = (screen.w / 2).max(100);
        let (mut width, mut lines) = (0, 0);
        let mut rest = tip.as_str();
        while let Some(line) = self.next_line(&mut rest, room) {
            width = width.max(self.text_width(line));
            lines += 1;
        }
        let (w, h) = (width + 2 * PAD, lines * LINE + 2 * PAD - 2);
        let x = beside.x.min(screen.w - w).max(0);
        let y = beside.y.min(screen.h - h).max(0);
        let below = Rect::new(x, beside.bottom() + GAP, w, h);
        let places = [
            below,
            Rect::new(x, beside.y - GAP - h, w, h),
            Rect::new(beside.right() + GAP, y, w, h),
            Rect::new(beside.x - GAP - w, y, w, h),
        ];
        // Where it hides the least of what the player may want to go to next.
        let hidden = |place: &Rect| -> i64 {
            let others = self.memory.widgets.iter().filter(|w| w.id != of.id);
            let parts = others.map(|w| w.rect.intersect(w.clip).intersect(*place));
            parts
                .map(|part| i64::from(part.w) * i64::from(part.h))
                .sum()
        };
        let fits = |place: &Rect| place.intersect(screen) == *place;
        let best = places.into_iter().filter(fits).min_by_key(hidden);
        let rect = best.unwrap_or(Rect {
            y: below.y.min(screen.h - h).max(0),
            ..below
        });
        let (x, y) = (rect.x, rect.y);
        self.clip = screen;
        self.list.slice(rect, art::TOOLTIP, WHITE, screen);
        let mut rest = tip.as_str();
        let mut y = y + PAD - 1;
        while let Some(line) = self.next_line(&mut rest, room) {
            self.draw_text(line, x + PAD, y, 1, Tone::Normal.colour(true), false);
            y += LINE;
        }
        self.tip = tip;
    }

    pub(crate) fn screen(&self) -> Rect {
        Rect::new(0, 0, self.size.0, self.size.1)
    }

    // Layout.

    /// The space that the widgets of this place have. For the screen that is all of it but a
    /// small edge, so its height says how much a long list may take.
    pub fn area(&self) -> Rect {
        self.at.area
    }

    /// Covers everything so far with a colour: sRGB and opacity. Before a menu that lies over the
    /// world, for example.
    pub fn backdrop(&mut self, colour: [u8; 4]) {
        self.list.fill(self.screen(), colour, self.clip);
    }

    /// Something of this width at a place on the screen, or in whatever this is called in. It is
    /// as high as what is in it, one below the other, and takes no space from what comes after.
    pub fn place<R>(
        &mut self,
        anchor: Anchor,
        width: i32,
        contents: impl FnOnce(&mut Self) -> R,
    ) -> R {
        self.placed(anchor, width, 0, contents)
    }

    /// Like [`Self::place`], on a background with a border. `width` includes the border.
    pub fn panel<R>(
        &mut self,
        anchor: Anchor,
        width: i32,
        contents: impl FnOnce(&mut Self) -> R,
    ) -> R {
        self.placed(anchor, width, PADDING, contents)
    }

    /// The height is only known at the end, so everything is drawn at the top and moved then.
    fn placed<R>(
        &mut self,
        anchor: Anchor,
        width: i32,
        padding: i32,
        contents: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let around = self.at.area;
        let width = width.clamp(0, around.w.max(0));
        let (quads, widgets, lists) = (self.list.quads.len(), self.widgets.len(), self.lists.len());
        let clip = std::mem::replace(&mut self.clip, Rect::EVERYTHING);
        let caret = self.caret.take();

        let (x, _) = anchor.place(around, width, 0);
        let mut rect = Rect::new(x, around.y, width, around.h);
        // Below what comes, so its place in the list is kept for it.
        let background = quads..quads + if padding > 0 { SLICE_QUADS } else { 0 };
        self.list.quads.resize(background.end, Quad::zeroed());
        let inside = rect.grown(-padding);
        let (result, used) = self.nested(Layout::new(inside), contents);
        rect.h = used + 2 * padding;
        if padding > 0 {
            let end = self.list.quads.len();
            self.list.slice(rect, art::PANEL, WHITE, self.clip);
            // There are fewer in one that is very small. The rest stay empty.
            let made = self.list.quads.len() - end;
            self.list.quads.copy_within(end.., background.start);
            debug_assert!(made <= background.len());
            self.list.quads.truncate(end);
        }

        let (_, y) = anchor.place(around, width, rect.h);
        let down = y - around.y;
        self.clip = clip;
        self.list.settle(quads, down, clip);
        for widget in &mut self.widgets[widgets..] {
            widget.rect = widget.rect.moved(down);
            widget.clip = widget.clip.moved(down).intersect(clip);
        }
        for list in &mut self.lists[lists..] {
            list.view = list.view.moved(down);
            list.window = list.window.moved(down);
            list.clip = list.clip.moved(down).intersect(clip);
        }
        self.caret = self.caret.map(|caret| caret.moved(down)).or(caret);
        result
    }

    /// Runs `contents` with another place to put things, and says how high they became.
    fn nested<R>(&mut self, layout: Layout, contents: impl FnOnce(&mut Self) -> R) -> (R, i32) {
        let outer = std::mem::replace(&mut self.at, layout);
        let result = contents(self);
        let used = self.at.used();
        self.at = outer;
        (result, used)
    }

    /// Puts what comes next to each other: one widget per width, and then on a new line with the
    /// same widths. So this makes a grid, too. Whatever holds other widgets takes one cell.
    pub fn row<R>(&mut self, widths: &[Width], contents: impl FnOnce(&mut Self) -> R) -> R {
        let area = self.open();
        let first = self.cells.len();
        let widths = if widths.is_empty() {
            &[Width::Share(1)]
        } else {
            widths
        };
        let gaps = GAP * (widths.len() as i32 - 1);
        let (mut fixed, mut shares) = (gaps, 0);
        for width in widths {
            match *width {
                Width::Px(px) => fixed += px.max(0),
                Width::Share(share) => shares += share.max(0),
            }
        }
        let rest = (area.w - fixed).max(0);
        let (mut x, mut given, mut share_so_far) = (area.x, 0, 0);
        for width in widths {
            let w = match *width {
                Width::Px(px) => px.max(0),
                Width::Share(share) => {
                    // From the sum, so that no pixel is left over at the end.
                    share_so_far += share.max(0);
                    let until = rest * share_so_far / shares.max(1);
                    until - std::mem::replace(&mut given, until)
                }
            };
            self.cells.push((x, w));
            x += w + GAP;
        }
        let layout = Layout {
            row: Some(Row {
                first,
                count: widths.len(),
                next: 0,
                height: 0,
            }),
            ..Layout::new(area)
        };
        let (result, used) = self.nested(layout, contents);
        self.cells.truncate(first);
        self.close(used);
        result
    }

    /// Puts what comes below each other. Needed in a row, where all of it takes one cell.
    pub fn column<R>(&mut self, contents: impl FnOnce(&mut Self) -> R) -> R {
        let area = self.open();
        let (result, used) = self.nested(Layout::new(area), contents);
        self.close(used);
        result
    }

    /// Leaves this much free, on top of the usual gap. In a row it leaves a cell empty.
    pub fn space(&mut self, height: i32) {
        if self.at.row.is_some() {
            self.open();
            self.close(height);
        } else {
            self.at.y += height.max(0);
        }
    }

    /// Widgets in here can be seen but not used, unless `enabled`.
    pub fn enabled<R>(&mut self, enabled: bool, contents: impl FnOnce(&mut Self) -> R) -> R {
        let outer = self.enabled;
        self.enabled &= enabled;
        let result = contents(self);
        self.enabled = outer;
        result
    }

    /// Widgets are told apart by their texts. Where two parts of a screen have the same ones, or
    /// a text that changes, put each in a scope with a name or number of its own. In a list every
    /// line has one already.
    pub fn scope<R>(&mut self, name: impl Hash, contents: impl FnOnce(&mut Self) -> R) -> R {
        let scope = hash(self.scope, &name);
        let outer = std::mem::replace(&mut self.scope, scope);
        let result = contents(self);
        self.scope = outer;
        result
    }

    /// A part of this height whose content may be higher, and then moves. It follows the focus
    /// and the wheel. All of the content is worked out in every frame: use [`Self::list`] for
    /// more than a hundred lines or so.
    pub fn scroll<R>(
        &mut self,
        name: &str,
        height: i32,
        contents: impl FnOnce(&mut Self) -> R,
    ) -> R {
        self.viewport(name, height, true, |ui, view, offset| {
            let area = Rect::new(view.x, view.y - offset, view.w, view.h);
            ui.nested(Layout::new(area), contents)
        })
    }

    /// Lines of one height, of which only those that show are drawn: `line` is called with their
    /// numbers. There may be any number of them.
    pub fn list(
        &mut self,
        name: &str,
        height: i32,
        count: usize,
        line_height: i32,
        mut line: impl FnMut(&mut Self, usize),
    ) {
        let pitch = i64::from(line_height.max(1) + GAP);
        self.viewport(name, height, false, |ui, view, offset| {
            // A billion pixels are enough for anybody.
            let content = (count as i64).saturating_mul(pitch) - i64::from(GAP);
            let content = content.clamp(0, 1 << 30);
            let offset = i64::from(offset);
            // One more to either side, for the focus to go to.
            let first = (offset / pitch - 1).max(0);
            let last = (offset + i64::from(view.h)) / pitch + 1;
            for i in first..=last.min(count as i64 - 1) {
                let y = view.y + (i * pitch - offset) as i32;
                let area = Rect::new(view.x, y, view.w, line_height);
                ui.scope(i, |ui| {
                    ui.nested(Layout::new(area), |ui| line(ui, i as usize));
                });
            }
            ((), content as i32)
        });
    }

    /// What lists have in common. `contents` gets the place where they show and how far they have
    /// moved, and returns their height.
    fn viewport<R>(
        &mut self,
        name: &str,
        height: i32,
        complete: bool,
        contents: impl FnOnce(&mut Self, Rect, i32) -> (R, i32),
    ) -> R {
        let place = self.open();
        let rect = Rect { h: height, ..place };
        let id = self.id(&name);
        let mut view = rect.grown(-INSET);
        view.w -= BAR + BAR_GAP;
        let known = self.memory.lists.iter().find(|list| list.id == id);
        let offset = known.map_or(0, |list| {
            // The view may have become higher since.
            list.offset.min((list.content - view.h).max(0))
        });

        self.list.slice(rect, art::INSET, WHITE, self.clip);
        let first = self.widgets.len();
        let outer_clip = self.clip;
        let window = view.grown(INSET - 2);
        self.clip = window.intersect(outer_clip);
        let outer_list = self.in_list.replace(id);
        let outer_scope = std::mem::replace(&mut self.scope, id.0);
        let (result, content) = contents(self, view, offset);
        self.scope = outer_scope;
        self.in_list = outer_list;
        self.clip = outer_clip;

        let mut list = List {
            id,
            parent: outer_list,
            layer: self.layer,
            view,
            window,
            clip: self.clip,
            offset,
            content,
            complete,
        };
        // It may have become shorter.
        list.offset = offset.min(list.furthest());
        if list.furthest() > 0 {
            let bar = Rect::new(view.right() + BAR_GAP, view.y - 2, BAR, view.h + 4);
            self.list.slice(bar, art::TRACK, WHITE, self.clip);
            let part = |length: i32| {
                (i64::from(bar.h) * i64::from(length) / i64::from(content.max(1))) as i32
            };
            let h = part(view.h).clamp(8.min(bar.h), bar.h);
            let share = i64::from(bar.h - h) * i64::from(list.offset);
            let y = bar.y + (share / i64::from(list.furthest())) as i32;
            let thumb = Rect { y, h, ..bar };
            self.list.slice(thumb, art::THUMB, WHITE, self.clip);
        }
        self.lists.push(list);
        if self.enabled && needs_reader(&self.lists, &self.widgets[first..], &list) {
            self.register(id, rect, Kind::Reader);
        }
        self.close(height);
        result
    }

    /// The place of what comes next: as high as there is room. Its height goes to `close`.
    fn open(&mut self) -> Rect {
        let at = &mut self.at;
        let (x, w) = if let Some(row) = &mut at.row {
            if row.next == row.count {
                at.y += row.height + GAP;
                (row.next, row.height) = (0, 0);
            }
            row.next += 1;
            self.cells[row.first + row.next - 1]
        } else {
            if at.filled {
                at.y += GAP;
            }
            (at.area.x, at.area.w)
        };
        Rect::new(x, at.y, w, (at.area.bottom() - at.y).max(0))
    }

    fn close(&mut self, height: i32) {
        let height = height.max(0);
        if let Some(row) = &mut self.at.row {
            row.height = row.height.max(height);
        } else {
            self.at.y += height;
            self.at.filled = true;
        }
    }

    pub(crate) fn take(&mut self, height: i32) -> Rect {
        let rect = self.open();
        self.close(height);
        Rect { h: height, ..rect }
    }

    /// Gives what was taken last at least this height after all.
    pub(crate) fn grow(&mut self, height: i32) {
        if let Some(row) = &mut self.at.row {
            row.height = row.height.max(height);
        } else {
            self.at.y += height;
        }
    }

    /// Puts things into a place that has been taken already.
    pub(crate) fn inside<R>(&mut self, rect: Rect, contents: impl FnOnce(&mut Self) -> R) -> R {
        let clip = self.clip;
        self.clip = clip.intersect(rect);
        let (result, _) = self.nested(Layout::new(rect), contents);
        self.clip = clip;
        result
    }

    /// Like [`Self::inside`], with this much kept free along each edge, where the marks of the
    /// focus may still be drawn.
    pub(crate) fn within<R>(
        &mut self,
        rect: Rect,
        padding: i32,
        contents: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let clip = self.clip;
        self.clip = clip.intersect(rect);
        let (result, _) = self.nested(Layout::new(rect.grown(-padding)), contents);
        self.clip = clip;
        result
    }

    pub(crate) fn is_in_row(&self) -> bool {
        self.at.row.is_some()
    }

    // Widgets.

    /// A number for something with this name. Two with the same name get different ones, by
    /// their order.
    pub(crate) fn id(&mut self, name: &impl Hash) -> Id {
        let mut id = Id(hash(self.scope, name));
        let mut twins = 0_u32;
        while !self.ids.insert(id) {
            twins += 1;
            id = Id(hash(id.0, &twins));
        }
        id
    }

    pub(crate) fn id_of(&mut self, text: Text<'_>) -> Id {
        let source: Source<'_> = text.source;
        self.id(&source)
    }

    /// Makes something that the focus can go to, and says what the player did with it.
    pub(crate) fn register(&mut self, id: Id, rect: Rect, kind: Kind) -> Response {
        self.last_focused = false;
        if !self.enabled {
            return Response::default();
        }
        self.widgets.push(Widget {
            id,
            rect,
            clip: self.clip,
            list: self.in_list.filter(|list| *list != id),
            layer: self.layer,
            kind,
        });
        let focused = self.live && self.memory.focus == Some(id);
        self.last_focused = focused;
        let fired = self.fired_on(id);
        Response {
            clicked: fired == Some(Fired::Confirm),
            alternate: fired == Some(Fired::Alternate),
            focused,
            held: self.live && self.memory.held == Some((id, PointerButton::Primary)),
        }
    }

    /// What happened to this widget in this frame.
    pub(crate) fn fired_on(&self, id: Id) -> Option<Fired> {
        let (widget, fired) = self.fired.filter(|_| self.enabled)?;
        (widget == id).then_some(fired)
    }

    /// Something to say about the widget before, beside which it shows while that has the focus.
    pub fn tooltip<'a>(&mut self, text: impl Into<Text<'a>>) {
        if self.last_focused {
            self.tip.clear();
            self.lang.write(text.into(), &mut self.tip);
            self.has_tip = !self.tip.is_empty();
        }
    }

    /// Whether the player wants to go back. Every screen but the first should ask, and answer with
    /// [`ScreenAction::Pop`](crate::ScreenAction::Pop).
    pub fn cancelled(&self) -> bool {
        self.cancelled
    }

    // Drawing.

    pub(crate) fn slice(&mut self, rect: Rect, slice: Slice) {
        self.list.slice(rect, slice, WHITE, self.clip);
    }

    /// Runs `contents` with the words of `text`.
    pub(crate) fn with_words<R>(
        &mut self,
        text: Text<'_>,
        contents: impl FnOnce(&mut Self, &str) -> R,
    ) -> R {
        let mut buffer = self.buffers.pop().unwrap_or_default();
        buffer.clear();
        self.lang.write(text, &mut buffer);
        let result = contents(self, &buffer);
        self.buffers.push(buffer);
        result
    }

    /// From one letter to the next.
    pub(crate) fn advance(&self, c: char) -> i32 {
        i32::from(self.widths[usize::from(art::glyph(c))]) + 1
    }

    /// In virtual pixels at size 1, without the gap behind the last letter.
    pub(crate) fn text_width(&self, text: &str) -> i32 {
        let sum: i32 = text.chars().map(|c| self.advance(c)).sum();
        (sum - 1).max(0)
    }

    /// The beginning of `text` that is at most this wide, and whether that is all of it.
    fn beginning<'a>(&self, text: &'a str, width: i32) -> (&'a str, bool) {
        let mut x = -1;
        for (i, c) in text.char_indices() {
            x += self.advance(c);
            if x > width {
                return (&text[..i], false);
            }
        }
        (text, true)
    }

    /// Takes the next line of text off `rest`, broken between words where possible.
    pub(crate) fn next_line<'a>(&self, rest: &mut &'a str, width: i32) -> Option<&'a str> {
        if rest.is_empty() {
            return None;
        }
        let (paragraph, after) = match rest.split_once('\n') {
            Some((paragraph, after)) => (paragraph, after),
            None => (*rest, ""),
        };
        let (fits, all) = self.beginning(paragraph, width);
        if all {
            *rest = after;
            return Some(paragraph);
        }
        // A word that is too long for a line is cut, but no line stays empty.
        let next = paragraph[fits.len()..].chars().next();
        let end = if next == Some(' ') {
            fits.len()
        } else if let Some(space) = fits.rfind(' ').filter(|&space| space > 0) {
            space
        } else {
            let one = paragraph.chars().next().map_or(0, char::len_utf8);
            fits.len().max(one)
        };
        *rest = rest[end..].trim_start_matches(' ');
        Some(&paragraph[..end])
    }

    /// Writes one line. `y` is the top of the line, above any accent.
    pub(crate) fn draw_text(
        &mut self,
        text: &str,
        x: i32,
        y: i32,
        size: i32,
        colour: Colour,
        shadow: bool,
    ) {
        let mut x = x;
        for c in text.chars() {
            let glyph = art::glyph(c);
            let width = self.widths[usize::from(glyph)];
            if !matches!(c, ' ' | '\u{A0}') {
                let (w, h) = art::CELL;
                let glyph = u16::from(glyph);
                let from = [glyph % 16 * w, glyph / 16 * h, width.into(), h];
                let rect = Rect::new(x, y, i32::from(width) * size, i32::from(h) * size);
                let sheet = crate::Sheet::Interface;
                if shadow {
                    let below = Rect {
                        x: rect.x + size,
                        ..rect.moved(size)
                    };
                    let [.., opacity] = colour;
                    let dark = [SHADOW[0], SHADOW[1], SHADOW[2], opacity];
                    self.list.push(below, sheet, from, dark, self.clip);
                }
                self.list.push(rect, sheet, from, colour, self.clip);
            }
            x += (i32::from(width) + 1) * size;
        }
    }

    /// Writes one line into the middle of the height of `rect`, and shortens it if need be.
    pub(crate) fn draw_line(&mut self, text: &str, rect: Rect, style: TextStyle) {
        let size = style.size.clamp(1, 4);
        let y = rect.y + (rect.h - LINE * size) / 2;
        let colour = style.tone.colour(self.enabled);
        let room = rect.w / size;
        let (text, all) = self.beginning(text, room);
        let (text, rest) = if all {
            (text, "")
        } else {
            let (text, _) = self.beginning(text, room - self.advance('…'));
            (text.trim_end(), "…")
        };
        let width = self.text_width(text) + if all { 0 } else { self.advance('…') };
        let x = match style.align {
            Align::Start => rect.x,
            Align::Center => rect.x + (rect.w - width * size) / 2,
            Align::End => rect.right() - width * size,
        };
        self.draw_text(text, x, y, size, colour, style.shadow);
        let x = x + (self.text_width(text) + 1) * size;
        self.draw_text(rest, x, y, size, colour, style.shadow);
    }
}

fn hash(scope: u64, name: &impl Hash) -> u64 {
    let mut hasher = FxHasher::default();
    // This hasher makes 0 of zeros, however many.
    1_u8.hash(&mut hasher);
    scope.hash(&mut hasher);
    name.hash(&mut hasher);
    hasher.finish()
}

const SHADOW: Colour = [0x17, 0x10, 0x1C, 0xFF];

/// What a text is for, which decides its colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tone {
    #[default]
    Normal,
    /// Less important than what is next to it.
    Dim,
    /// Something to notice.
    Accent,
    /// Something is wrong.
    Warning,
}

impl Tone {
    pub(crate) fn colour(self, enabled: bool) -> Colour {
        match self {
            _ if !enabled => [0x8F, 0x84, 0x92, 0xFF],
            Self::Normal => [0xF6, 0xEC, 0xD6, 0xFF],
            Self::Dim => [0xBD, 0xAE, 0xB4, 0xFF],
            Self::Accent => [0xFF, 0xC4, 0x62, 0xFF],
            Self::Warning => [0xFF, 0x91, 0x72, 0xFF],
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    #[default]
    Start,
    Center,
    End,
}

/// How a text looks. `TextStyle::default()` is what [`Ui::label`] uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextStyle {
    pub tone: Tone,
    pub align: Align,
    /// How many times as large as usual, 1 to 4.
    pub size: i32,
    /// For text that lies on the world and not on a panel.
    pub shadow: bool,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            tone: Tone::Normal,
            align: Align::Start,
            size: 1,
            shadow: false,
        }
    }
}

impl TextStyle {
    /// The name of a screen.
    pub const HEADING: Self = Self {
        tone: Tone::Accent,
        align: Align::Center,
        size: 2,
        shadow: true,
    };
}
