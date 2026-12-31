//! What the player does, as the toolkit wants to hear it.

/// One thing that the player did. Hand them to [`Ui::push`](crate::Ui::push) in the order in which
/// they happened.
///
/// Which key or button means what is up to the caller. While [`Ui::text_area`] says that text is
/// being typed, letters have to arrive as [`Self::Text`] and not as whatever they mean otherwise.
///
/// [`Ui::text_area`]: crate::Ui::text_area
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum UiEvent {
    /// Go to the next widget on that side, or change a slider.
    Move(Way),
    /// The same, again, because the key or the stick is still held. It goes on changing a slider,
    /// but does not leave it at the end of its range, nor change one that it has only come to.
    Repeat(Way),
    /// The next widget in reading order, and after the last one the first.
    Next,
    Previous,
    /// Use the widget with the focus. Ends typing.
    Confirm,
    /// Use it in its other way: what the right mouse button does.
    Alternate,
    /// Go back. While typing it puts back what was there before.
    Cancel,
    /// Where the pointer is now, in pixels of the picture from its top left corner.
    Pointer {
        x: f32,
        y: f32,
    },
    /// The pointer has left the window, or has been captured.
    PointerGone,
    Press(PointerButton),
    Release(PointerButton),
    /// Whether the key is held that makes a click or a Confirm on an item slot send its stack
    /// across. Say so when it changes, and when a screen opens while it is down.
    Shift(bool),
    /// On the item slot with the focus: put it down, or take it up again, as one that the stack on
    /// the pointer is to be dealt out to. What the pointer does by dragging.
    Mark,
    /// On the item slot with the focus: throw an item to the ground.
    Throw,
    /// Notches of the wheel, positive for what lies further up. For a touchpad that counts pixels,
    /// divide them by the height of a line, about 20 pixels times the window's scale factor.
    Scroll(f32),
    /// A character was typed. Better use [`Ui::push_text`](crate::Ui::push_text).
    Text(char),
    /// Something else that a text field understands.
    Edit(EditKey),
}

/// A side to move to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    Up,
    Down,
    Left,
    Right,
}

impl Way {
    pub const ALL: [Self; 4] = [Self::Up, Self::Down, Self::Left, Self::Right];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerButton {
    Primary,
    Secondary,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKey {
    /// Removes what is before the caret.
    Backspace,
    /// Removes what is behind it.
    Delete,
    Home,
    End,
}
