use std::fmt;

use crate::{Ui, focus::Memory};

/// A menu, or anything else that takes over what the player does. Each is a module in `screens/`.
pub trait Screen {
    /// Draws the screen and acts on what the player did. Called once per frame; and once more
    /// before the first, with nothing done and nothing shown, so that every widget is known. So it
    /// must not act on being called, only on what the widgets say.
    fn ui(&mut self, ui: &mut Ui, ctx: &mut ScreenCtx) -> ScreenAction;

    /// Whether the screens below it are hidden, and so need not be drawn. If not, they are drawn
    /// as they are but do not hear what the player does.
    fn covers(&self) -> bool {
        true
    }
}

/// What a screen can use besides its widgets.
///
/// Screens reach the game only through here, so what they need of it becomes a field: data to show,
/// and a list of requests for the game to carry out.
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct ScreenCtx {
    /// Seconds since the last frame.
    pub elapsed: f32,
    /// What the menus show and ask for.
    pub menu: crate::screens::menu::Menu,
    /// What the screens with item slots show and ask for.
    pub items: crate::screens::inventory::Items,
}

/// What becomes of the screen after this frame.
#[derive(Default)]
pub enum ScreenAction {
    #[default]
    Stay,
    /// Another screen goes on top. This one keeps everything, the focus too, until that is gone.
    Push(Box<dyn Screen>),
    /// Back to the one below. After the last one there is none.
    Pop,
    Replace(Box<dyn Screen>),
}

impl ScreenAction {
    pub fn push(screen: impl Screen + 'static) -> Self {
        Self::Push(Box::new(screen))
    }

    pub fn replace(screen: impl Screen + 'static) -> Self {
        Self::Replace(Box::new(screen))
    }
}

impl fmt::Debug for ScreenAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Stay => "Stay",
            Self::Push(_) => "Push",
            Self::Pop => "Pop",
            Self::Replace(_) => "Replace",
        })
    }
}

struct Entry {
    screen: Box<dyn Screen>,
    memory: Memory,
    /// Whether its widgets are known.
    is_open: bool,
}

/// The screens that are open, the one that the player uses on top.
#[derive(Default)]
pub struct ScreenStack {
    entries: Vec<Entry>,
}

impl fmt::Debug for ScreenStack {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScreenStack")
            .field("len", &self.entries.len())
            .finish()
    }
}

impl ScreenStack {
    /// Without any screen.
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, screen: impl Screen + 'static) {
        self.apply(ScreenAction::push(screen));
    }

    /// Closes the one on top, as [`ScreenAction::Pop`] does. Whether there was one.
    pub fn pop(&mut self, ui: &mut Ui) -> bool {
        let was_open = !self.is_empty();
        self.apply(ScreenAction::Pop);
        self.forget_if_empty(ui);
        was_open
    }

    /// Closes all of them, and forgets what the player did that none has acted on yet.
    pub fn clear(&mut self, ui: &mut Ui) {
        self.entries.clear();
        self.forget_if_empty(ui);
    }

    /// What was meant for the last screen is not for the one that opens next.
    fn forget_if_empty(&self, ui: &mut Ui) {
        if self.is_empty() {
            ui.drop_input();
        }
    }

    /// Whether there is none, so that the player is in the world.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Runs one frame. After it, [`Ui::draw_list`] has what is to be seen. What the player did
    /// before is acted on now, and forgotten if there is no screen. That goes for the place of the
    /// pointer, too, so say where it is when the first screen opens.
    pub fn frame(&mut self, ui: &mut Ui, ctx: &mut ScreenCtx) {
        ui.start_frame(ctx.elapsed);
        let covering = self.entries.iter().rposition(|entry| entry.screen.covers());
        let lowest = covering.unwrap_or(0);
        let top = self.entries.len().saturating_sub(1);
        let mut action = ScreenAction::Stay;
        for (i, entry) in self.entries.iter_mut().enumerate().skip(lowest) {
            let live = i == top;
            if !entry.is_open {
                entry.is_open = true;
                let elapsed = std::mem::take(&mut ctx.elapsed);
                ui.learn(&mut entry.memory, |ui| {
                    entry.screen.ui(ui, ctx);
                });
                ctx.elapsed = elapsed;
            }
            ui.begin(&mut entry.memory, live);
            let wanted = entry.screen.ui(ui, ctx);
            ui.end(&mut entry.memory);
            if live {
                action = wanted;
            }
        }
        self.apply(action);
        self.forget_if_empty(ui);
    }

    fn apply(&mut self, action: ScreenAction) {
        let screen = match action {
            ScreenAction::Stay => return,
            ScreenAction::Pop => {
                self.entries.pop();
                return;
            }
            ScreenAction::Push(screen) => screen,
            ScreenAction::Replace(screen) => {
                self.entries.pop();
                screen
            }
        };
        if let Some(below) = self.entries.last_mut() {
            below.memory.cover();
        }
        self.entries.push(Entry {
            screen,
            memory: Memory::default(),
            is_open: false,
        });
    }
}
