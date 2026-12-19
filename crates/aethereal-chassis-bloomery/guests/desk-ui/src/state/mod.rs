//! [`DeskState`]: what the desk shows and holds, apart from its screen. Where its open bar rests is a [`Placement`],
//! whether it is open or folded away a [`Visibility`], what it is doing for the person at it an [`Activity`], each an
//! enum of named cases, and the line being typed is a string, empty when nothing is typed.

use aethereal_data::{Plain, Str};

#[cfg(test)]
mod tests;

/// Where the open request bar rests in the window.
#[derive(Plain, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[kind(name = "bloomery.placement")]
pub enum Placement {
    /// Inert opening state: centered in the calm ground beneath the cherry blossom emblem, with nothing on the board
    /// yet to uncover.
    #[default]
    Centered,
    /// Active workspace state: settled quietly near the foot of the window with a separate fold control outside the
    /// card so what bloomed owns the screen.
    Docked,
}

/// Whether the desk's bar is open, or folded away to its pill in the corner.
#[derive(Plain, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[kind(name = "bloomery.visibility")]
pub enum Visibility {
    /// The request bar is shown (centered while inert, docked near the foot once active).
    #[default]
    Open,
    /// A quiet pill in the window's bottom-right corner, which brings the bar back when pressed.
    Minimized,
}

/// What the desk is doing for the person at it.
#[derive(Plain, Debug, Clone, PartialEq, Eq, Default)]
#[kind(name = "bloomery.activity")]
pub enum Activity {
    /// Nothing asked: the bar waits for a request.
    #[default]
    Idle,
    /// A request was handed over, trimmed, and the workspace is taking form for it; a calm pulse shows on the bar and
    /// its pill until it is answered.
    Waiting { request: Str },
}

/// What submitting the line did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Submission {
    /// The line held nothing but space: nothing changed, and the line is left as it was.
    Blank,
    /// The line, trimmed, was asked: the desk docks to the foot, waits on it, and clears the line for the next.
    Asked,
}

/// What the desk shows and holds: where it rests, whether it is open, what it is waiting on, and the line being typed.
#[derive(Plain, Debug, Clone, PartialEq, Eq, Default)]
#[kind(name = "bloomery.desk_state")]
pub struct DeskState {
    placement: Placement,
    visibility: Visibility,
    activity: Activity,
    draft: String,
}

impl DeskState {
    /// Where the open bar rests: centered while inert, docked along the foot once a request has been submitted.
    #[must_use]
    pub const fn placement(&self) -> Placement {
        self.placement
    }

    /// Whether its bar is open or folded to its pill.
    #[must_use]
    pub const fn visibility(&self) -> Visibility {
        self.visibility
    }

    /// What it is doing for the person at it.
    #[must_use]
    pub const fn activity(&self) -> &Activity {
        &self.activity
    }

    /// The line being typed, empty when nothing is.
    #[must_use]
    pub fn draft(&self) -> &str {
        &self.draft
    }

    /// Whether the draft currently holds non-whitespace words ready to submit.
    #[must_use]
    pub fn has_draft(&self) -> bool {
        !self.draft.trim().is_empty()
    }

    /// Whether a request is being worked on, so its pulse shows.
    #[must_use]
    pub const fn waits(&self) -> bool {
        matches!(self.activity, Activity::Waiting { .. })
    }

    /// Keeps `text` as the line being typed, as the bar's input edits it.
    pub fn type_line(&mut self, text: String) {
        self.draft = text;
    }

    /// Submits the line: a line with words, trimmed, docks the bar to the foot, becomes the request the desk waits on
    /// (replacing any earlier wait), and clears the line for the next; a blank line changes nothing.
    pub fn submit(&mut self) -> Submission {
        let request = self.draft.trim();
        if request.is_empty() {
            return Submission::Blank;
        }
        self.placement = Placement::Docked;
        self.activity = Activity::Waiting { request: Str::copy_str(request) };
        self.draft.clear();

        Submission::Asked
    }

    /// Folds the bar away to its pill in the corner, keeping the line and what it waits on.
    pub const fn minimize(&mut self) {
        self.placement = Placement::Docked;
        self.visibility = Visibility::Minimized;
    }

    /// Opens the bar again from its pill.
    pub const fn restore(&mut self) {
        self.visibility = Visibility::Open;
    }

    /// Enters the waiting state for an already-queued request without disturbing the composer's live draft.
    pub fn begin_waiting(&mut self, request: Str) {
        self.placement = Placement::Docked;
        self.activity = Activity::Waiting { request };
    }

    /// Marks the active wait as finished so the desk returns to idle while staying docked.
    pub fn settle(&mut self) {
        self.activity = Activity::Idle;
    }

    /// Returns an idle docked desk back to its centered opening hero placement.
    pub const fn recenter(&mut self) {
        if matches!(self.activity, Activity::Idle) {
            self.placement = Placement::Centered;
        }
    }

    /// Docks the desk in the idle state (used when rehydrating an existing conversation on startup).
    pub fn dock_idle(&mut self) {
        self.placement = Placement::Docked;
        self.activity = Activity::Idle;
    }
}
