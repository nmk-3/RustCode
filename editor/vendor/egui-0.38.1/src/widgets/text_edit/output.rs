use alloc::sync::Arc;

use crate::text::CCursorRange;

/// The output from a [`TextEdit`](crate::TextEdit).
pub struct TextEditOutput {
    /// The interaction response.
    pub response: crate::WidgetAtomResponse,

    /// How the text was displayed.
    pub galley: Arc<crate::Galley>,

    /// Where the text in [`Self::galley`] ended up on the screen.
    pub galley_pos: crate::Pos2,

    /// The text was clipped to this rectangle when painted.
    pub text_clip_rect: crate::Rect,

    /// The state we stored after the run.
    pub state: super::TextEditState,

    /// Where the text cursor is.
    pub cursor_range: Option<CCursorRange>,

    /// Opt-in clipped selection painted this frame: layout endpoints and its foreground/background.
    /// None for an inactive widget or non-legacy IME preedit. Only clipped painting populates it.
    pub painted_selection: Option<([epaint::text::cursor::LayoutCursor; 2], crate::Color32, crate::Color32)>,
}

// TODO(emilk): add `output.paint` and `output.store` and split out that code from `TextEdit::show`.
