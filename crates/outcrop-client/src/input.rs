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
    ReleaseMouse,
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
    /// Takes another block in the hand.
    NextBlock,
    PreviousBlock,
}

impl Action {
    pub const ALL: [Self; 19] = [
        Self::MoveForward,
        Self::MoveBack,
        Self::MoveLeft,
        Self::MoveRight,
        Self::Rise,
        Self::Sink,
        Self::Sprint,
        Self::CaptureMouse,
        Self::ReleaseMouse,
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
    ];
}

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
#[derive(Clone, Debug, Default)]
pub struct ActionState {
    /// How many buttons hold each action down.
    held: [u8; Action::ALL.len()],
    pressed: [bool; Action::ALL.len()],
    axes: [f32; AXES],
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
        self.pressed = Default::default();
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
            (K::KeyE, A::Rise),
            (K::Space, A::Jump),
            (K::ControlLeft, A::Sink),
            (K::KeyQ, A::Sink),
            (K::ControlLeft, A::Sneak),
            (K::KeyF, A::ToggleFlying),
            (K::ShiftLeft, A::Sprint),
            (K::ShiftRight, A::Sprint),
            (K::Escape, A::ReleaseMouse),
            // macOS keeps F3 for itself on many keyboards.
            (K::F3, A::ToggleOverlay),
            (K::KeyO, A::ToggleOverlay),
            (K::KeyV, A::CullingView),
            (K::KeyT, A::NextTimeOfDay),
            (K::KeyC, A::NextBlock),
            (K::KeyX, A::PreviousBlock),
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
    fn every_action_has_its_own_place_and_a_button() {
        let bindings = Bindings::default();
        for (i, action) in Action::ALL.into_iter().enumerate() {
            assert_eq!(action as usize, i);
            assert!(bindings.buttons.iter().any(|(_, a)| *a == action));
        }
    }
}
