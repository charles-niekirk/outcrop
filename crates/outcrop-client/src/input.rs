//! From keys and the mouse to actions. Game code only ever sees an [`ActionState`].

use winit::{event::MouseButton, keyboard::KeyCode};

/// Something the player can do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    MoveForward,
    MoveBack,
    MoveLeft,
    MoveRight,
    Rise,
    Sink,
    Sprint,
    /// Lets the mouse turn the view.
    CaptureMouse,
    /// Opens the game menu, which lets go of the mouse.
    Pause,
    ToggleOverlay,
    /// Goes through the ways of showing what cave culling leaves out, while the overlay is visible.
    CullingView,
    /// On foot. Shares its button with `Rise`, which is for flying.
    Jump,
    /// Walk slowly without falling off ledges, and dive.
    Sneak,
    /// Between flying and walking.
    ToggleFlying,
    /// Jumps to the next of sunrise, noon, sunset and midnight, while the overlay is visible.
    NextTimeOfDay,
    /// The block that the player looks at. Again and again while it is held, like `Place`.
    Break,
    /// The block in the hand, against the one that the player looks at.
    Place,
    /// Takes the next slot of the hotbar in the hand.
    NextBlock,
    PreviousBlock,
    /// Opens the inventory, and closes it.
    Inventory,
    /// Throws one of what is in the hand.
    Drop,
    /// Holds the first slot of the hotbar, and so on.
    Slot1,
    Slot2,
    Slot3,
    Slot4,
    Slot5,
    Slot6,
    Slot7,
    Slot8,
    Slot9,
}

impl Action {
    /// The actions that hold a slot of the hotbar, in the order of the slots.
    pub const SLOTS: [Self; 9] = [
        Self::Slot1,
        Self::Slot2,
        Self::Slot3,
        Self::Slot4,
        Self::Slot5,
        Self::Slot6,
        Self::Slot7,
        Self::Slot8,
        Self::Slot9,
    ];

    pub const ALL: [Self; 30] = [
        Self::MoveForward,
        Self::MoveBack,
        Self::MoveLeft,
        Self::MoveRight,
        Self::Rise,
        Self::Sink,
        Self::Sprint,
        Self::CaptureMouse,
        Self::Pause,
        Self::ToggleOverlay,
        Self::CullingView,
        Self::Jump,
        Self::Sneak,
        Self::ToggleFlying,
        Self::NextTimeOfDay,
        Self::Break,
        Self::Place,
        Self::NextBlock,
        Self::PreviousBlock,
        Self::Inventory,
        Self::Drop,
        Self::Slot1,
        Self::Slot2,
        Self::Slot3,
        Self::Slot4,
        Self::Slot5,
        Self::Slot6,
        Self::Slot7,
        Self::Slot8,
        Self::Slot9,
    ];

    /// Those that the player may give other buttons. The others are what the menus and the
    /// window go by, so that no choice can lock the player out, or are for developers.
    pub const REBINDABLE: [Self; 26] = [
        Self::MoveForward,
        Self::MoveBack,
        Self::MoveLeft,
        Self::MoveRight,
        Self::Jump,
        Self::Sneak,
        Self::Sprint,
        Self::ToggleFlying,
        Self::Rise,
        Self::Sink,
        Self::Break,
        Self::Place,
        Self::NextBlock,
        Self::PreviousBlock,
        Self::Inventory,
        Self::Drop,
        Self::Slot1,
        Self::Slot2,
        Self::Slot3,
        Self::Slot4,
        Self::Slot5,
        Self::Slot6,
        Self::Slot7,
        Self::Slot8,
        Self::Slot9,
        Self::ToggleOverlay,
    ];

    /// What it is called in the settings file, and in the key of its text.
    pub fn name(self) -> &'static str {
        match self {
            Self::MoveForward => "move_forward",
            Self::MoveBack => "move_back",
            Self::MoveLeft => "move_left",
            Self::MoveRight => "move_right",
            Self::Rise => "rise",
            Self::Sink => "sink",
            Self::Sprint => "sprint",
            Self::CaptureMouse => "capture_mouse",
            Self::Pause => "pause",
            Self::ToggleOverlay => "toggle_overlay",
            Self::CullingView => "culling_view",
            Self::Jump => "jump",
            Self::Sneak => "sneak",
            Self::ToggleFlying => "toggle_flying",
            Self::NextTimeOfDay => "next_time_of_day",
            Self::Break => "break",
            Self::Place => "place",
            Self::NextBlock => "next_block",
            Self::PreviousBlock => "previous_block",
            Self::Inventory => "inventory",
            Self::Drop => "drop",
            Self::Slot1 => "slot_1",
            Self::Slot2 => "slot_2",
            Self::Slot3 => "slot_3",
            Self::Slot4 => "slot_4",
            Self::Slot5 => "slot_5",
            Self::Slot6 => "slot_6",
            Self::Slot7 => "slot_7",
            Self::Slot8 => "slot_8",
            Self::Slot9 => "slot_9",
        }
    }
}

/// Something that the player does in a menu. The keys for these cannot be changed, so that the
/// menus can always be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuAction {
    Up,
    Down,
    Left,
    Right,
    /// The next widget in reading order.
    Next,
    Previous,
    Confirm,
    /// Back.
    Cancel,
    /// What the other button of the mouse does.
    Alternate,
    /// Marks an item slot to deal out to.
    Mark,
    Backspace,
    Delete,
    Home,
    End,
}

impl MenuAction {
    /// What a key does in a menu. While text is being typed, Space is a letter.
    pub fn of(key: KeyCode, shift: bool, typing: bool) -> Option<Self> {
        use KeyCode as K;
        Some(match key {
            K::ArrowUp => Self::Up,
            K::ArrowDown => Self::Down,
            K::ArrowLeft => Self::Left,
            K::ArrowRight => Self::Right,
            K::Tab if shift => Self::Previous,
            K::Tab => Self::Next,
            K::Enter | K::NumpadEnter => Self::Confirm,
            K::Space if !typing => Self::Confirm,
            K::Escape => Self::Cancel,
            K::KeyR if !typing => Self::Alternate,
            K::KeyF if !typing => Self::Mark,
            K::Backspace => Self::Backspace,
            K::Delete => Self::Delete,
            K::Home => Self::Home,
            K::End => Self::End,
            _ => return None,
        })
    }

    /// Whether holding the key does it again and again. Holding Confirm or Cancel must not,
    /// nor any other key that uses something.
    pub fn repeats(self) -> bool {
        !matches!(
            self,
            Self::Confirm | Self::Cancel | Self::Alternate | Self::Mark
        )
    }
}

/// The keys that can be bound, by the name in the settings file and by what a player calls them.
/// Winit's own numbering may change, so neither goes by it. Escape is not among them, as it
/// opens the menu and leaves it.
const KEYS: &[(KeyCode, &str, &str)] = &{
    use KeyCode as K;
    [
        (K::KeyA, "KeyA", "A"),
        (K::KeyB, "KeyB", "B"),
        (K::KeyC, "KeyC", "C"),
        (K::KeyD, "KeyD", "D"),
        (K::KeyE, "KeyE", "E"),
        (K::KeyF, "KeyF", "F"),
        (K::KeyG, "KeyG", "G"),
        (K::KeyH, "KeyH", "H"),
        (K::KeyI, "KeyI", "I"),
        (K::KeyJ, "KeyJ", "J"),
        (K::KeyK, "KeyK", "K"),
        (K::KeyL, "KeyL", "L"),
        (K::KeyM, "KeyM", "M"),
        (K::KeyN, "KeyN", "N"),
        (K::KeyO, "KeyO", "O"),
        (K::KeyP, "KeyP", "P"),
        (K::KeyQ, "KeyQ", "Q"),
        (K::KeyR, "KeyR", "R"),
        (K::KeyS, "KeyS", "S"),
        (K::KeyT, "KeyT", "T"),
        (K::KeyU, "KeyU", "U"),
        (K::KeyV, "KeyV", "V"),
        (K::KeyW, "KeyW", "W"),
        (K::KeyX, "KeyX", "X"),
        (K::KeyY, "KeyY", "Y"),
        (K::KeyZ, "KeyZ", "Z"),
        (K::Digit0, "Digit0", "0"),
        (K::Digit1, "Digit1", "1"),
        (K::Digit2, "Digit2", "2"),
        (K::Digit3, "Digit3", "3"),
        (K::Digit4, "Digit4", "4"),
        (K::Digit5, "Digit5", "5"),
        (K::Digit6, "Digit6", "6"),
        (K::Digit7, "Digit7", "7"),
        (K::Digit8, "Digit8", "8"),
        (K::Digit9, "Digit9", "9"),
        (K::F1, "F1", "F1"),
        (K::F2, "F2", "F2"),
        (K::F3, "F3", "F3"),
        (K::F4, "F4", "F4"),
        (K::F5, "F5", "F5"),
        (K::F6, "F6", "F6"),
        (K::F7, "F7", "F7"),
        (K::F8, "F8", "F8"),
        (K::F9, "F9", "F9"),
        (K::F10, "F10", "F10"),
        (K::F11, "F11", "F11"),
        (K::F12, "F12", "F12"),
        (K::ArrowUp, "ArrowUp", "Up"),
        (K::ArrowDown, "ArrowDown", "Down"),
        (K::ArrowLeft, "ArrowLeft", "Left"),
        (K::ArrowRight, "ArrowRight", "Right"),
        (K::Space, "Space", "Space"),
        (K::Enter, "Enter", "Enter"),
        (K::Tab, "Tab", "Tab"),
        (K::Backspace, "Backspace", "Backspace"),
        (K::ShiftLeft, "ShiftLeft", "Left Shift"),
        (K::ShiftRight, "ShiftRight", "Right Shift"),
        (K::ControlLeft, "ControlLeft", "Left Ctrl"),
        (K::ControlRight, "ControlRight", "Right Ctrl"),
        (K::AltLeft, "AltLeft", "Left Alt"),
        (K::AltRight, "AltRight", "Right Alt"),
        (K::CapsLock, "CapsLock", "Caps Lock"),
        (K::Minus, "Minus", "-"),
        (K::Equal, "Equal", "="),
        (K::BracketLeft, "BracketLeft", "["),
        (K::BracketRight, "BracketRight", "]"),
        (K::Backslash, "Backslash", "\\"),
        (K::IntlBackslash, "IntlBackslash", "< >"),
        (K::Semicolon, "Semicolon", ";"),
        (K::Quote, "Quote", "'"),
        (K::Backquote, "Backquote", "`"),
        (K::Comma, "Comma", ","),
        (K::Period, "Period", "."),
        (K::Slash, "Slash", "/"),
        (K::Insert, "Insert", "Insert"),
        (K::Delete, "Delete", "Delete"),
        (K::Home, "Home", "Home"),
        (K::End, "End", "End"),
        (K::PageUp, "PageUp", "Page Up"),
        (K::PageDown, "PageDown", "Page Down"),
        (K::Numpad0, "Numpad0", "Num 0"),
        (K::Numpad1, "Numpad1", "Num 1"),
        (K::Numpad2, "Numpad2", "Num 2"),
        (K::Numpad3, "Numpad3", "Num 3"),
        (K::Numpad4, "Numpad4", "Num 4"),
        (K::Numpad5, "Numpad5", "Num 5"),
        (K::Numpad6, "Numpad6", "Num 6"),
        (K::Numpad7, "Numpad7", "Num 7"),
        (K::Numpad8, "Numpad8", "Num 8"),
        (K::Numpad9, "Numpad9", "Num 9"),
        (K::NumpadAdd, "NumpadAdd", "Num +"),
        (K::NumpadSubtract, "NumpadSubtract", "Num -"),
        (K::NumpadMultiply, "NumpadMultiply", "Num *"),
        (K::NumpadDivide, "NumpadDivide", "Num /"),
        (K::NumpadDecimal, "NumpadDecimal", "Num ."),
        (K::NumpadEnter, "NumpadEnter", "Num Enter"),
    ]
};

const MOUSE: [(MouseButton, &str, &str); 5] = [
    (MouseButton::Left, "MouseLeft", "Left mouse"),
    (MouseButton::Right, "MouseRight", "Right mouse"),
    (MouseButton::Middle, "MouseMiddle", "Middle mouse"),
    (MouseButton::Back, "MouseBack", "Mouse back"),
    (MouseButton::Forward, "MouseForward", "Mouse forward"),
];

const WHEEL: [(Notch, &str, &str); 2] = [
    (Notch::Up, "WheelUp", "Wheel up"),
    (Notch::Down, "WheelDown", "Wheel down"),
];

/// Something the player can do more or less of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Axis {
    /// -1 back to 1 forward. Also moved by the actions of that name, like the next two.
    Advance,
    /// -1 left to 1 right.
    Strafe,
    /// -1 down to 1 up.
    Climb,
    /// Radians to turn right in this frame.
    Turn,
    /// Radians to look further up in this frame.
    Tilt,
}

const AXES: usize = 5;

/// What the player does in this frame.
#[derive(Clone, Debug)]
pub struct ActionState {
    /// How many buttons hold each action down.
    held: [u8; Action::ALL.len()],
    pressed: [bool; Action::ALL.len()],
    axes: [f32; AXES],
}

impl Default for ActionState {
    fn default() -> Self {
        Self {
            held: [0; Action::ALL.len()],
            pressed: [false; Action::ALL.len()],
            axes: [0.0; AXES],
        }
    }
}

impl ActionState {
    /// Whether the action began in this frame.
    pub fn pressed(&self, action: Action) -> bool {
        self.pressed[action as usize]
    }

    pub fn held(&self, action: Action) -> bool {
        self.held[action as usize] > 0
    }

    pub fn axis(&self, axis: Axis) -> f32 {
        let value = self.axes[axis as usize];
        let (less, more) = match axis {
            Axis::Advance => (Action::MoveBack, Action::MoveForward),
            Axis::Strafe => (Action::MoveLeft, Action::MoveRight),
            Axis::Climb => (Action::Sink, Action::Rise),
            Axis::Turn | Axis::Tilt => return value,
        };
        let buttons = f32::from(self.held(more)) - f32::from(self.held(less));
        (value + buttons).clamp(-1.0, 1.0)
    }

    /// One more button holds the action. End it with [`Self::release`].
    pub fn press(&mut self, action: Action) {
        let held = &mut self.held[action as usize];
        self.pressed[action as usize] |= *held == 0;
        *held = held.saturating_add(1);
    }

    pub fn release(&mut self, action: Action) {
        let held = &mut self.held[action as usize];
        *held = held.saturating_sub(1);
    }

    /// Like [`Self::press`], but nothing begins: what the button does goes on.
    pub fn hold(&mut self, action: Action) {
        let held = &mut self.held[action as usize];
        *held = held.saturating_add(1);
    }

    /// Ends the action, whatever still holds it: it takes a new press to begin again.
    pub fn cancel(&mut self, action: Action) {
        self.held[action as usize] = 0;
        self.pressed[action as usize] = false;
    }

    /// The position of a stick. Stays until it is set again.
    pub fn set_axis(&mut self, axis: Axis, value: f32) {
        self.axes[axis as usize] = value;
    }

    /// Turns the view by this many radians, on top of what this frame has already.
    pub fn look(&mut self, turn: f32, tilt: f32) {
        self.axes[Axis::Turn as usize] += turn;
        self.axes[Axis::Tilt as usize] += tilt;
    }

    /// Call after each frame: forgets what happens only once.
    pub fn end_frame(&mut self) {
        self.pressed = [false; Action::ALL.len()];
        self.axes[Axis::Turn as usize] = 0.0;
        self.axes[Axis::Tilt as usize] = 0.0;
    }
}

/// Something on a device that is either down or up.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Button {
    /// By place on the keyboard, not by letter.
    Key(KeyCode),
    Mouse(MouseButton),
    /// One notch of the wheel. Never stays down.
    Wheel(Notch),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Notch {
    /// Away from the player.
    Up,
    /// Towards the player.
    Down,
}

impl Button {
    /// What the settings file calls it. `None` for what cannot be bound.
    pub fn name(self) -> Option<String> {
        let name = match self {
            Self::Key(key) => KEYS.iter().find(|k| k.0 == key)?.1,
            Self::Mouse(MouseButton::Other(number)) => return Some(format!("Mouse{number}")),
            Self::Mouse(button) => MOUSE.iter().find(|m| m.0 == button)?.1,
            Self::Wheel(notch) => WHEEL.iter().find(|w| w.0 == notch)?.1,
        };
        Some(name.to_owned())
    }

    /// The button of this [`name`](Self::name).
    pub fn from_name(name: &str) -> Option<Self> {
        let key = KEYS.iter().find(|k| k.1 == name).map(|k| Self::Key(k.0));
        let mouse = || (MOUSE.iter().find(|m| m.1 == name)).map(|m| Self::Mouse(m.0));
        let wheel = || (WHEEL.iter().find(|w| w.1 == name)).map(|w| Self::Wheel(w.0));
        let other = || {
            let number = name.strip_prefix("Mouse")?.parse().ok()?;
            Some(Self::Mouse(MouseButton::Other(number)))
        };
        key.or_else(mouse).or_else(wheel).or_else(other)
    }

    /// What a player calls it. Keys are named by where they are on a US keyboard, as they are
    /// bound by place.
    pub fn label(self) -> String {
        let label = match self {
            Self::Key(key) => KEYS.iter().find(|k| k.0 == key).map(|k| k.2),
            Self::Mouse(MouseButton::Other(number)) => return format!("Mouse {number}"),
            Self::Mouse(button) => MOUSE.iter().find(|m| m.0 == button).map(|m| m.2),
            Self::Wheel(notch) => WHEEL.iter().find(|w| w.0 == notch).map(|w| w.2),
        };
        label.unwrap_or("?").to_owned()
    }
}

/// Which buttons do what. A button may have several actions, and an action several buttons.
#[derive(Clone, Debug)]
pub struct Bindings {
    pub buttons: Vec<(Button, Action)>,
    /// Radians per unit of mouse motion.
    pub sensitivity: f32,
}

impl Default for Bindings {
    fn default() -> Self {
        use Action as A;
        use KeyCode as K;
        let keys = [
            (K::KeyW, A::MoveForward),
            (K::ArrowUp, A::MoveForward),
            (K::KeyS, A::MoveBack),
            (K::ArrowDown, A::MoveBack),
            (K::KeyA, A::MoveLeft),
            (K::ArrowLeft, A::MoveLeft),
            (K::KeyD, A::MoveRight),
            (K::ArrowRight, A::MoveRight),
            (K::Space, A::Rise),
            (K::Space, A::Jump),
            (K::ControlLeft, A::Sink),
            (K::ControlLeft, A::Sneak),
            (K::KeyF, A::ToggleFlying),
            (K::ShiftLeft, A::Sprint),
            (K::ShiftRight, A::Sprint),
            (K::Escape, A::Pause),
            // macOS keeps F3 for itself on many keyboards.
            (K::F3, A::ToggleOverlay),
            (K::KeyO, A::ToggleOverlay),
            (K::KeyV, A::CullingView),
            (K::KeyT, A::NextTimeOfDay),
            (K::KeyC, A::NextBlock),
            (K::KeyX, A::PreviousBlock),
            (K::KeyE, A::Inventory),
            // For whoever has given E to something else.
            (K::KeyI, A::Inventory),
            (K::KeyQ, A::Drop),
            (K::Digit1, A::Slot1),
            (K::Digit2, A::Slot2),
            (K::Digit3, A::Slot3),
            (K::Digit4, A::Slot4),
            (K::Digit5, A::Slot5),
            (K::Digit6, A::Slot6),
            (K::Digit7, A::Slot7),
            (K::Digit8, A::Slot8),
            (K::Digit9, A::Slot9),
        ];
        let mut buttons = vec![
            (Button::Mouse(MouseButton::Left), A::CaptureMouse),
            (Button::Mouse(MouseButton::Left), A::Break),
            (Button::Mouse(MouseButton::Right), A::Place),
            (Button::Wheel(Notch::Down), A::NextBlock),
            (Button::Wheel(Notch::Up), A::PreviousBlock),
        ];
        buttons.extend(keys.map(|(key, action)| (Button::Key(key), action)));
        Self {
            buttons,
            sensitivity: 0.0022,
        }
    }
}

/// Turns what devices report into an [`ActionState`].
#[derive(Debug, Default)]
pub struct Input {
    bindings: Bindings,
    /// Buttons that are down. Systems repeat presses, and may leave out releases.
    down: Vec<Button>,
    /// What the wheel has turned since its last notch. Touchpads report parts of one.
    wheel: f64,
    actions: ActionState,
}

impl Input {
    pub fn new(bindings: Bindings) -> Self {
        Self {
            bindings,
            ..Self::default()
        }
    }

    pub fn actions(&self) -> &ActionState {
        &self.actions
    }

    pub fn bindings(&self) -> &Bindings {
        &self.bindings
    }

    /// Goes by these from now on, and lets go of everything, as what holds an action down may
    /// not mean it any more.
    pub fn set_bindings(&mut self, bindings: Bindings) {
        self.bindings = bindings;
        self.release_all();
    }

    /// A button that is down already, as a key that repeats says of itself. If that is news here,
    /// because everything was released since it went down, it holds what it is bound to but does
    /// not press it: a key held a little long on a menu must not act again in the world.
    pub fn hold(&mut self, button: Button) {
        if self.down.contains(&button) {
            return;
        }
        self.down.push(button);
        for (_, action) in self.bindings.buttons.iter().filter(|(b, _)| *b == button) {
            self.actions.hold(*action);
        }
    }

    pub fn button(&mut self, button: Button, is_down: bool) {
        let at = self.down.iter().position(|b| *b == button);
        match (at, is_down) {
            (None, true) => self.down.push(button),
            (Some(at), false) => {
                self.down.swap_remove(at);
            }
            _ => return,
        }
        for (_, action) in self.bindings.buttons.iter().filter(|(b, _)| *b == button) {
            if is_down {
                self.actions.press(*action);
            } else {
                self.actions.release(*action);
            }
        }
    }

    /// The wheel has turned by this many notches: positive is up, away from the player.
    pub fn wheel(&mut self, notches: f64) {
        if !notches.is_finite() {
            return;
        }
        // Turning back starts anew.
        if self.wheel * notches < 0.0 {
            self.wheel = 0.0;
        }
        self.wheel += notches;
        if self.wheel.abs() < 1.0 {
            return;
        }
        // Actions happen once in a frame, so more than one notch counts as one.
        let notch = if self.wheel > 0.0 {
            Notch::Up
        } else {
            Notch::Down
        };
        self.wheel = 0.0;
        self.button(Button::Wheel(notch), true);
        self.button(Button::Wheel(notch), false);
    }

    /// Ends an action. Buttons that hold it down have to be let go of before they count again.
    pub fn cancel(&mut self, action: Action) {
        self.actions.cancel(action);
    }

    /// Raw motion: positive is right and down.
    pub fn mouse_motion(&mut self, x: f64, y: f64) {
        let turn = |motion: f64| (motion * f64::from(self.bindings.sensitivity)) as f32;
        let (x, y) = (turn(x), turn(y));
        self.actions.look(x, -y);
    }

    /// Lets go of everything, for when the window loses the keyboard: it will not hear of
    /// releases any more.
    pub fn release_all(&mut self) {
        self.down.clear();
        self.wheel = 0.0;
        self.actions = ActionState::default();
    }

    /// Call after each frame.
    pub fn end_frame(&mut self) {
        self.actions.end_frame();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> Button {
        Button::Key(code)
    }

    #[test]
    fn a_press_lasts_a_frame_and_holding_until_release() {
        let mut input = Input::default();
        input.button(key(KeyCode::KeyO), true);
        assert!(input.actions().pressed(Action::ToggleOverlay));
        assert!(input.actions().held(Action::ToggleOverlay));
        input.end_frame();
        // The system repeats keys that stay down.
        input.button(key(KeyCode::KeyO), true);
        assert!(!input.actions().pressed(Action::ToggleOverlay));
        assert!(input.actions().held(Action::ToggleOverlay));
        input.button(key(KeyCode::KeyO), false);
        assert!(!input.actions().held(Action::ToggleOverlay));
    }

    #[test]
    fn a_short_press_between_two_frames_is_not_lost() {
        let mut input = Input::default();
        input.button(key(KeyCode::KeyO), true);
        input.button(key(KeyCode::KeyO), false);
        assert!(input.actions().pressed(Action::ToggleOverlay));
    }

    #[test]
    fn two_keys_for_one_action_both_count() {
        let mut input = Input::default();
        input.button(key(KeyCode::KeyW), true);
        input.button(key(KeyCode::ArrowUp), true);
        assert_eq!(input.actions().axis(Axis::Advance), 1.0);
        input.button(key(KeyCode::KeyW), false);
        assert_eq!(input.actions().axis(Axis::Advance), 1.0);
        input.button(key(KeyCode::KeyS), true);
        assert_eq!(input.actions().axis(Axis::Advance), 0.0);
        input.button(key(KeyCode::ArrowUp), false);
        assert_eq!(input.actions().axis(Axis::Advance), -1.0);
    }

    #[test]
    fn losing_focus_lets_go_of_everything() {
        let mut input = Input::default();
        input.button(key(KeyCode::KeyD), true);
        input.mouse_motion(10.0, 10.0);
        input.release_all();
        for axis in [Axis::Strafe, Axis::Turn, Axis::Tilt] {
            assert_eq!(input.actions().axis(axis), 0.0);
        }
        // The release that comes late does no harm, and the key works again.
        input.button(key(KeyCode::KeyD), false);
        input.button(key(KeyCode::KeyD), true);
        assert_eq!(input.actions().axis(Axis::Strafe), 1.0);
    }

    #[test]
    fn a_cancelled_action_takes_a_new_press() {
        let mut input = Input::default();
        let left = Button::Mouse(MouseButton::Left);
        input.button(left, true);
        input.cancel(Action::Break);
        assert!(input.actions().pressed(Action::CaptureMouse));
        assert!(!input.actions().pressed(Action::Break) && !input.actions().held(Action::Break));
        input.end_frame();
        assert!(!input.actions().held(Action::Break));
        input.button(left, false);
        input.button(left, true);
        assert!(input.actions().pressed(Action::Break) && input.actions().held(Action::Break));
        input.button(left, false);
        assert!(!input.actions().held(Action::Break));
    }

    #[test]
    fn the_wheel_acts_once_per_notch_also_in_small_steps() {
        let mut input = Input::default();
        let mut turn = |by| {
            input.wheel(by);
            let actions = input.actions();
            let seen = [Action::NextBlock, Action::PreviousBlock].map(|a| actions.pressed(a));
            assert!(!actions.held(Action::NextBlock) && !actions.held(Action::PreviousBlock));
            input.end_frame();
            seen
        };
        assert_eq!(turn(1.0), [false, true]);
        assert_eq!(turn(-3.0), [true, false]);
        assert_eq!(turn(-0.5), [false, false]);
        assert_eq!(turn(f64::NAN), [false, false]);
        assert_eq!(turn(-0.5), [true, false]);
        assert_eq!(turn(0.75), [false, false]);
        assert_eq!(turn(-0.75), [false, false]);
        assert_eq!(turn(-0.25), [true, false]);
    }

    #[test]
    fn mouse_motion_adds_up_within_a_frame() {
        let mut input = Input::new(Bindings {
            sensitivity: 0.5,
            ..Bindings::default()
        });
        input.mouse_motion(1.0, 0.0);
        input.mouse_motion(2.0, 4.0);
        assert_eq!(input.actions().axis(Axis::Turn), 1.5);
        // Moving the mouse down looks down.
        assert_eq!(input.actions().axis(Axis::Tilt), -2.0);
        input.end_frame();
        assert_eq!(input.actions().axis(Axis::Turn), 0.0);
    }

    #[test]
    fn every_button_that_can_be_bound_has_a_name_that_leads_back_to_it() {
        let mouse = [
            MouseButton::Other(7),
            MouseButton::Left,
            MouseButton::Forward,
        ];
        let buttons = (KEYS.iter().map(|k| key(k.0)))
            .chain(mouse.map(Button::Mouse))
            .chain([Notch::Up, Notch::Down].map(Button::Wheel));
        let mut names = std::collections::HashSet::new();
        for button in buttons {
            let name = button.name().unwrap();
            assert_eq!(Button::from_name(&name), Some(button), "{name}");
            assert!(
                !button.label().is_empty() && button.label() != "?",
                "{name}"
            );
            assert!(names.insert(name));
        }
        for unknown in ["", "Escape", "Mouse", "Mousex", "KeyÆ"] {
            assert_eq!(Button::from_name(unknown), None, "{unknown:?}");
        }
        assert_eq!(key(KeyCode::Escape).name(), None, "Escape stays the menu's");
        // Everything that the game begins with can be written down, but for the menu's key.
        for (button, action) in Bindings::default().buttons {
            assert_eq!(button.name().is_some(), action != Action::Pause);
        }
    }

    #[test]
    fn menus_have_keys_of_their_own() {
        use MenuAction as M;
        let of = |key, shift, typing| M::of(key, shift, typing);
        assert_eq!(of(KeyCode::Escape, false, true), Some(M::Cancel));
        assert_eq!(of(KeyCode::Tab, false, false), Some(M::Next));
        assert_eq!(of(KeyCode::Tab, true, false), Some(M::Previous));
        assert_eq!(of(KeyCode::Space, false, false), Some(M::Confirm));
        assert_eq!(of(KeyCode::Space, false, true), None, "a letter");
        assert_eq!(of(KeyCode::KeyW, false, false), None);
        assert!(M::Down.repeats() && !M::Confirm.repeats() && !M::Cancel.repeats());
    }

    #[test]
    fn every_action_has_its_own_place_and_a_button() {
        let bindings = Bindings::default();
        for (i, action) in Action::ALL.into_iter().enumerate() {
            assert_eq!(action as usize, i);
            assert!(bindings.buttons.iter().any(|(_, a)| *a == action));
        }
    }
}
