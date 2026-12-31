//! `TextInput`: where typed text and deletions land, how the caret moves by character, word, and line, how it wraps,
//! grows, and slides through its lines, how the pointer selects, and what Enter does.

use super::{Composing, Editing, Enter, TextInput};
use crate::edit::{Edit, Selecting};
use crate::fonts::{Fonts, Texts};
use crate::input::{Clip, Held, Input, Key, Pointing, Raised, Used};
use crate::style::Style;
use crate::widget::{Draws, Focused, Laid, Lit, Offer, Offered, Piece, Span, Widget};
use aethereal_data::Str;
use aethereal_math::{Rect2, Vec2};
use aethereal_render::draw_list::Pointer;
use aethereal_render::font::{Font as FontFile, Metrics};
use aethereal_render::text::{Face, Font};
use aethereal_window::{Button, Cursor};

/// The renderer's own monospace font, so each character is as wide as the next.
const MONO: &[u8] = include_bytes!("../../../../aethereal-render/fonts/IBMPlexMono-Regular.ttf");

/// The size the tests set their text at, in pixels to the em.
const SIZE: f32 = 20.0;

/// The events the tests' text inputs raise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ev {
    Changed,
    Submitted,
}

/// The monospace font's metrics, as the renderer hands them.
fn mono() -> Metrics {
    let Ok(font) = FontFile::read(MONO) else {
        panic!("the renderer's monospace font reads");
    };

    font.metrics().clone()
}

/// The fonts the tests measure with: the monospace one alone.
fn fonts() -> Fonts {
    let mut fonts = Fonts::default();
    fonts.read(Face::regular(Font::Mono), mono(), Vec::new());

    fonts
}

/// The style the tests' text inputs are set in: the monospace font at [`SIZE`].
fn style() -> Style {
    Style { font: Font::Mono, font_size: SIZE, ..Style::default() }
}

/// How wide one character of the monospace font is at [`SIZE`], and how tall a line.
fn cell() -> (f32, f32) {
    let metrics = mono();
    let Some(glyph) = metrics.glyph('m') else {
        panic!("the monospace font has an m");
    };
    let width = f32::from(metrics.advance(glyph).unwrap_or(0)) * metrics.pixels_per_unit(SIZE);
    // A line's height is some thousands of font units, which an f32 holds exactly.
    #[allow(clippy::cast_precision_loss)]
    let height = metrics.line_metrics().line_height() as f32 * metrics.pixels_per_unit(SIZE);

    (width, height)
}

/// A text input laid out `columns` characters wide and `rows` lines tall, at a UI scale of 1.
fn laid(columns: f32, rows: f32) -> Laid {
    let (width, height) = cell();
    let rect = Rect2::from_origin_size(Vec2::ZERO, Vec2::new(width.mul_add(columns, 0.5), height * rows));

    Laid { rect, content: rect, clip: rect, extent: Vec2::ZERO, bar: Span::WHOLE, scale: 1.0 }
}

/// A text input under test, and its state, which each input reaches as a screen would hand it.
struct Typing {
    input: TextInput<Ev>,
    editing: Editing,
    laid: Laid,
    raised: Vec<Raised<Ev>>,
    clips: Vec<Clip>,
}

impl Typing {
    /// `input`, laid out `columns` characters wide and `rows` lines tall, its state as first made.
    fn new(input: TextInput<Ev>, columns: f32, rows: f32) -> Self {
        Self { input, editing: Editing::default(), laid: laid(columns, rows), raised: Vec::new(), clips: Vec::new() }
    }

    /// Hands it what `take` does with it, and takes in each change it raised as its screen does, keeping the text.
    fn reach<T>(&mut self, take: impl FnOnce(&TextInput<Ev>, &mut Editing, &mut Input<'_, '_>) -> T) -> T {
        let fonts = fonts();
        let mut texts = Texts::default();
        let mut measuring = fonts.measuring(&mut texts, 1.0);
        let style = style();
        let mut raised = Vec::new();
        let (mut clips, mut selecting) = (Vec::new(), Vec::new());
        let mut input = Input::new(&style, self.laid, &mut measuring, (&mut raised, &mut clips, &mut selecting));
        let took = take(&self.input, &mut self.editing, &mut input);
        self.clips.extend(clips);
        for event in raised.into_iter().filter_map(|event| event.typed::<Ev>().ok()) {
            if let Raised::Text(Ev::Changed, text) = &event {
                self.input.text.clone_from(text);
            }
            self.raised.push(event);
        }

        took
    }

    /// Presses the key at `code`, `held` held.
    fn key(&mut self, code: &str, held: Held) -> Used {
        let key = Key { code: Str::copy_str(code), key: Str::copy_str(code), repeat: false, held };
        self.reach(|input, editing, reached| input.key(editing, &key, reached))
    }

    /// Types `text`.
    fn typed(&mut self, text: &str) {
        self.reach(|input, editing, reached| input.typed(editing, text, reached));
    }

    /// Does `pointing` at it.
    fn point(&mut self, pointing: Pointing) {
        self.reach(|input, editing, reached| input.pointed(editing, pointing, reached));
    }

    /// Presses the main button at the `column`th character of the `row`th line shown, `presses` in a row, and lets go.
    fn click(&mut self, (column, row): (f32, f32), presses: u32) {
        let (width, height) = cell();
        let at = Vec2::new(width * column, height * (row + 0.5));
        self.point(Pointing::Down { at, button: Button::Main, presses });
        self.point(Pointing::Up { at, button: Button::Main, over: true });
    }

    /// Where its selection runs.
    fn selected(&self) -> (u32, u32) {
        (self.editing.anchor.min(self.editing.caret), self.editing.anchor.max(self.editing.caret))
    }

    /// The submits it raised, each with its text.
    fn submitted(&self) -> Vec<String> {
        let submits = self.raised.iter().filter_map(|raised| match raised {
            Raised::Text(Ev::Submitted, text) => Some(text.clone()),
            _ => None,
        });

        submits.collect()
    }
}

/// No modifier held.
const PLAIN: Held = Held { shift: false, control: false, alt: false, meta: false };

/// Shift held.
const SHIFT: Held = Held { shift: true, ..PLAIN };

#[test]
fn typed_text_goes_in_at_the_caret_and_replaces_the_selection() {
    // Catches text appended at the end whatever the caret, and typing over a selection that inserts beside it rather
    // than in its place, leaving the selected text behind.
    let mut at_caret = Edit::new("gold", 2, 2);
    at_caret.typed("XY");

    let mut over_selection = Edit::new("gold", 1, 3);
    over_selection.typed("e");

    assert_eq!(at_caret, Edit { text: String::from("goXYld"), caret: 4, anchor: 4 });
    assert_eq!(over_selection, Edit { text: String::from("ged"), caret: 2, anchor: 2 });
}

#[test]
fn the_caret_steps_over_whole_characters_and_backspace_deletes_one() {
    // Catches a caret moved a byte at a time, which lands inside a character of more than one byte and panics the next
    // edit there; and a Backspace that deletes a byte of one.
    let mut edit = Edit::new("añb", 4, 4);
    edit.move_to(edit.back(edit.caret), Selecting::Collapse);
    let stepped = edit.caret;
    edit.delete(edit.back(edit.caret));

    assert_eq!(stepped, 3, "back over the one-byte b");
    assert_eq!(edit, Edit { text: String::from("ab"), caret: 1, anchor: 1 });
}

#[test]
fn a_caret_inside_a_character_is_pulled_back_to_its_start() {
    // Catches a caret kept from a longer text, now inside a character of the text the screen shows, used as it is:
    // slicing there panics.
    let edit = Edit::new("ñ", 1, 9);

    assert_eq!((edit.caret, edit.anchor), (0, 2));
}

#[test]
fn a_move_by_word_stops_at_each_run_of_letters_or_marks_and_passes_spaces_and_breaks() {
    // Catches a word move that stops at every space, or at a line break, so it takes two presses to leave a line's end;
    // and one that treats punctuation as part of a word, so `foo.bar` is one jump where editors make it three.
    let edit = Edit::new("foo.bar  baz\nqux", 0, 0);
    let mut forward = vec![0];
    let mut at = 0;
    while at < edit.text.len() {
        at = edit.word_forward(at);
        forward.push(at);
    }
    let mut back = vec![edit.text.len()];
    while at > 0 {
        at = edit.word_back(at);
        back.push(at);
    }

    assert_eq!(forward, vec![0, 3, 4, 7, 12, 16]);
    assert_eq!(back, vec![16, 13, 9, 4, 3, 0]);
}

#[test]
fn it_wraps_and_grows_to_its_most_lines_then_slides_to_show_its_caret() {
    // Catches an input that stays one line tall however much it holds, one that grows past its most lines rather than
    // sliding, and one whose first line shown does not follow the caret down as it types, or up as it moves, so the
    // caret goes out of sight.
    let input = TextInput::new("", Ev::Changed).most_lines(3);
    let (width, line) = cell();
    let fonts = fonts();
    let mut texts = Texts::default();
    let mut measuring = fonts.measuring(&mut texts, 1.0);
    let offer = Offer { width: Offered::Exactly(width * 10.5), height: Offered::MaxContent };
    let tall = |text: &str, measuring: &mut _| {
        let input = TextInput { text: String::from(text), ..input.clone() };
        (Widget::measure(&input, &style(), measuring, offer).y / line).round()
    };
    let heights = ["one", "one two three", "one two three four five", "one two three four five six seven eight"]
        .map(|text| tall(text, &mut measuring));
    let mut typing = Typing::new(input, 10.0, 3.0);
    typing.typed("1\n2\n3\n4\n5");
    let typed_top = typing.editing.top;
    for _ in 0..4 {
        typing.key("ArrowUp", PLAIN);
    }

    assert_eq!(heights, [1.0, 2.0, 3.0, 3.0]);
    assert_eq!(typed_top, 2, "the caret on the fifth line shows the third to the fifth");
    assert_eq!((typing.editing.caret, typing.editing.top), (1, 0), "up to the first line, shown again");
}

#[test]
fn up_and_down_keep_the_place_along_the_line_they_started_from() {
    // Catches a move down that takes the place the caret was pulled to on a short line, so passing through one leaves
    // the caret at its end on every line after; and a move up from the first line that does not pass the key on.
    let text = "abcdefgh\nab\nabcdefgh";
    let mut typing = Typing::new(TextInput::new(text, Ev::Changed).most_lines(3), 20.0, 3.0);
    typing.click((6.0, 0.0), 1);
    typing.key("ArrowDown", PLAIN);
    let short = typing.editing.caret;
    typing.key("ArrowDown", PLAIN);
    let long = typing.editing.caret;
    typing.key("ArrowUp", PLAIN);
    typing.key("ArrowUp", PLAIN);
    let back = typing.editing.caret;

    assert_eq!((short, long, back), (11, 18, 6));
    assert_eq!(typing.key("ArrowUp", PLAIN), Used::Passed, "the first line passes Up on");
}

#[test]
fn shift_with_a_move_selects_and_the_pointer_selects_by_drag_word_and_line() {
    // Catches a Shift move that drags the anchor with the caret, so nothing is selected; a double click that only puts
    // the caret, or selects past the word into its punctuation; a triple click that selects the wrapped line rather than
    // the line between breaks; and a drag that moves the anchor too.
    let text = "pick one.word here\nnext";
    let mut typing = Typing::new(TextInput::new(text, Ev::Changed).most_lines(4), 40.0, 4.0);
    typing.click((0.0, 0.0), 1);
    typing.key("ArrowRight", SHIFT);
    typing.key("ArrowRight", Held { control: true, ..SHIFT });
    let by_keys = typing.selected();
    typing.click((6.0, 0.0), 1);
    typing.click((6.0, 0.0), 2);
    let word = typing.selected();
    typing.click((6.0, 0.0), 3);
    let line = typing.selected();
    let (width, height) = cell();
    typing.point(Pointing::Down { at: Vec2::new(width * 5.0, height * 0.5), button: Button::Main, presses: 1 });
    typing.point(Pointing::Moved { at: Vec2::new(width * 2.0, height * 1.5) });
    let dragged = typing.selected();

    assert_eq!(by_keys, (0, 4));
    assert_eq!(word, (5, 8), "one");
    assert_eq!(line, (0, 18));
    assert_eq!(dragged, (5, 21));
}

#[test]
fn enter_submits_and_shift_enter_breaks_the_line_or_the_other_way_round() {
    // Catches Shift-Enter submitting as Enter does, so a chat cannot write two lines; Enter typing a line break into
    // the text it submits; and an input set to break on Enter that still submits on it.
    let mut chat = Typing::new(TextInput::new("hi", Ev::Changed).submit(Ev::Submitted), 20.0, 3.0);
    chat.key("End", PLAIN);
    chat.key("Enter", SHIFT);
    chat.typed("there");
    chat.key("Enter", PLAIN);

    let mut editor =
        Typing::new(TextInput::new("hi", Ev::Changed).submit(Ev::Submitted).enter(Enter::Breaks), 20.0, 3.0);
    editor.key("Enter", PLAIN);
    editor.key("Enter", SHIFT);

    assert_eq!(chat.submitted(), vec![String::from("hi\nthere")]);
    assert_eq!(editor.submitted(), vec![String::from("hi\n")]);
}

#[test]
fn what_the_input_method_composes_is_drawn_at_the_caret_until_it_closes() {
    // Catches a composition drawn at the text's end whatever the caret, or kept once the input method closed it, so the
    // committed text then shows beside it twice.
    let mut typing = Typing::new(TextInput::new("abcd", Ev::Changed), 20.0, 1.0);
    typing.click((2.0, 0.0), 1);
    typing.reach(|input, editing, reached| input.composing(editing, "にほ", 3, reached));
    let open = drawn(&typing);
    typing.reach(|input, editing, reached| input.composing(editing, "", 0, reached));
    typing.typed("日本");

    assert_eq!(open, "abにほcd");
    assert_eq!(drawn(&typing), "ab日本cd");
}

/// The text `typing` draws.
fn drawn(typing: &Typing) -> String {
    let fonts = fonts();
    let mut texts = Texts::default();
    let mut measuring = fonts.measuring(&mut texts, 1.0);
    let mut pieces = Vec::new();
    let mut draws = Draws::new(&mut pieces, &mut measuring, Focused::Visible, Lit::No);
    Widget::draw(&typing.input, &typing.editing, &style(), &typing.laid, &mut draws);
    let texts = pieces.iter().filter_map(|piece| match piece {
        Piece::Text(text) => Some(text.runs.iter().map(|run| run.text.as_str()).collect::<String>()),
        Piece::Quad(_) | Piece::Capsule(_) | Piece::Shadow(_) | Piece::Mark(_) => None,
    });

    texts.collect()
}

#[test]
fn the_caret_read_of_a_text_its_screen_set_stands_at_the_text_s_end() {
    // Catches a screen reading its input's caret where it stood in its own last edit after the screen set another
    // text, as a console completing a recalled line at an offset into the line it replaced.
    let editing = Editing { caret: 2, anchor: 2, edited: String::from("memory"), ..Editing::default() };

    assert_eq!(editing.caret_in("memory"), 2);
    assert_eq!(editing.caret_in("set_theme"), "set_theme".len());
}

#[test]
fn undo_and_redo_coalesce_words_and_restore_caret() {
    let mut typing = Typing::new(TextInput::new("", Ev::Changed), 40.0, 2.0);
    for ch in "hello world".chars() {
        let mut buf = [0u8; 4];
        typing.typed(ch.encode_utf8(&mut buf));
    }
    assert_eq!(typing.input.text, "hello world");

    let ctrl = Held { control: true, ..PLAIN };
    let ctrl_shift = Held { control: true, shift: true, ..PLAIN };

    // First undo steps back over "world" to "hello ".
    typing.key("KeyZ", ctrl);
    assert_eq!(typing.input.text, "hello ");
    assert_eq!(typing.editing.caret, 6);

    // Second undo steps back over "hello " to "".
    typing.key("KeyZ", ctrl);
    assert_eq!(typing.input.text, "");
    assert_eq!(typing.editing.caret, 0);

    // Undo at empty stack is a safe no-op.
    typing.key("KeyZ", ctrl);
    assert_eq!(typing.input.text, "");

    // Redo via Ctrl+Shift+Z and Ctrl+Y walks forward cleanly.
    typing.key("KeyZ", ctrl_shift);
    assert_eq!(typing.input.text, "hello ");
    assert_eq!(typing.editing.caret, 6);

    typing.key("KeyY", ctrl);
    assert_eq!(typing.input.text, "hello world");
    assert_eq!(typing.editing.caret, 11);
}

#[test]
fn undo_restores_selection_replaced_by_typing_paste_and_delete() {
    let mut typing = Typing::new(TextInput::new("keep this prompt", Ev::Changed), 40.0, 2.0);
    let ctrl = Held { control: true, ..PLAIN };

    // Select all and overwrite with one character, then undo: restores full text and selection.
    typing.key("KeyA", ctrl);
    typing.typed("x");
    assert_eq!(typing.input.text, "x");

    typing.key("KeyZ", ctrl);
    assert_eq!(typing.input.text, "keep this prompt");
    assert_eq!(typing.selected(), (0, 16));

    // Word backspace is an atomic undo entry.
    typing.key("ArrowRight", PLAIN);
    typing.key("Backspace", ctrl);
    assert_eq!(typing.input.text, "keep this ");
    typing.key("KeyZ", ctrl);
    assert_eq!(typing.input.text, "keep this prompt");

    // Multi-character paste is an atomic undo entry.
    typing.typed(" pasted");
    assert_eq!(typing.input.text, "keep this prompt pasted");
    typing.key("KeyZ", ctrl);
    assert_eq!(typing.input.text, "keep this prompt");
}

#[test]
fn caret_move_splits_undo_groups_and_new_edit_clears_redo() {
    let mut typing = Typing::new(TextInput::new("ab", Ev::Changed), 40.0, 1.0);
    let ctrl = Held { control: true, ..PLAIN };
    let ctrl_shift = Held { control: true, shift: true, ..PLAIN };

    typing.typed("c");
    typing.key("ArrowLeft", PLAIN);
    typing.typed("X");
    assert_eq!(typing.input.text, "abXc");

    // Moving the caret split "X" from "c".
    typing.key("KeyZ", ctrl);
    assert_eq!(typing.input.text, "abc");

    // Typing a new character discards the old redo branch ("abXc").
    typing.typed("Y");
    assert_eq!(typing.input.text, "abYc");
    typing.key("KeyZ", ctrl_shift);
    assert_eq!(typing.input.text, "abYc");
}

#[test]
fn external_text_reset_clears_undo_history_and_stack_stays_bounded() {
    let mut typing = Typing::new(TextInput::new("", Ev::Changed), 40.0, 1.0);
    let ctrl = Held { control: true, ..PLAIN };

    for _ in 0..(super::history::MAX_HISTORY_ENTRIES + 24) {
        typing.typed("a ");
    }
    assert_eq!(typing.editing.history.undo.len(), super::history::MAX_HISTORY_ENTRIES);

    // Programmatic clear (e.g. after submitting a prompt) wipes stale undo history.
    typing.input.text.clear();
    typing.key("KeyZ", ctrl);
    assert_eq!(typing.input.text, "");
    assert!(typing.editing.history.undo.is_empty());
}

#[test]
fn large_prompt_undo_history_stays_within_widget_state_byte_budget() {
    // Catches long prompts overflowing `MOST_STATE_BYTES` (64 KiB) across undo/redo snapshots and silently resetting
    // `Editing` state back to `Default`.
    use crate::widget::MOST_STATE_BYTES;
    use aethereal_data::{Budget, from_bytes, to_bytes};

    let seed = "x".repeat(1024);
    let mut typing = Typing::new(TextInput::new(&seed, Ev::Changed), 80.0, 1.0);
    let ctrl = Held { control: true, ..PLAIN };
    let ctrl_shift = Held { control: true, shift: true, ..PLAIN };

    for idx in 0..150_u32 {
        typing.typed(&format!("edit-{idx} "));
    }
    assert!(
        typing.editing.history.retained_bytes() <= super::history::MAX_HISTORY_BYTES,
        "undo history exceeded byte budget: {} > {}",
        typing.editing.history.retained_bytes(),
        super::history::MAX_HISTORY_BYTES,
    );

    let encoded = to_bytes(&typing.editing).expect("Editing encodes cleanly");
    assert!(
        encoded.len() <= MOST_STATE_BYTES,
        "serialized Editing ({} bytes) must fit within MOST_STATE_BYTES ({MOST_STATE_BYTES})",
        encoded.len(),
    );
    let decoded: Editing =
        from_bytes(&encoded, &mut Budget::new(MOST_STATE_BYTES)).expect("Editing must decode within MOST_STATE_BYTES");
    assert_eq!(decoded, typing.editing);

    // Undo and redo must stay within the combined byte budget and restore recent edits accurately.
    let latest = typing.input.text.clone();
    typing.key("KeyZ", ctrl);
    assert_ne!(typing.input.text, latest);
    assert!(typing.editing.history.retained_bytes() <= super::history::MAX_HISTORY_BYTES);
    typing.key("KeyZ", ctrl_shift);
    assert_eq!(typing.input.text, latest);
    assert!(typing.editing.history.retained_bytes() <= super::history::MAX_HISTORY_BYTES);

    // A single snapshot exceeding MAX_HISTORY_BYTES must not breach the budget.
    let huge = "y".repeat(super::history::MAX_HISTORY_BYTES + 1024);
    typing.editing.history.record(
        super::history::Snapshot { text: huge, caret: 0, anchor: 0 },
        "small",
        super::history::EditKind::Atomic,
    );
    assert!(typing.editing.history.retained_bytes() <= super::history::MAX_HISTORY_BYTES);
}

#[test]
fn disabled_text_input_ignores_input_clears_transient_state_and_hides_caret() {
    // Catches a disabled TextInput mutating text on keys, typing/paste, or IME, keeping drag/composing state, or
    // drawing a blinking caret and selection highlight when focused.
    let mut typing =
        Typing::new(TextInput::new("locked", Ev::Changed).submit(Ev::Submitted).with_disabled(true), 20.0, 1.0);
    typing.editing.dragging = true;
    typing.editing.anchor = 0;
    typing.editing.caret = 6;
    typing.editing.edited = String::from("locked");
    typing.editing.composing = Composing::Open { text: String::from("pre"), caret: 3 };

    assert_eq!(typing.input.pointer(&typing.editing), Pointer::Blocks(Cursor::Default));
    assert!(!typing.input.focusable());
    assert!(!typing.input.draws_hover());
    assert!(typing.input.disabled());

    typing.click((2.0, 0.0), 1);
    assert!(!typing.editing.dragging, "pointing a disabled input clears active drag state");
    assert_eq!(typing.key("Backspace", PLAIN), Used::Passed);
    assert_eq!(typing.key("Enter", PLAIN), Used::Passed);
    typing.typed("pasted");
    typing.reach(|input, editing, reached| input.composing(editing, "ime", 3, reached));
    assert_eq!(typing.editing.composing, Composing::Closed);
    assert_eq!(typing.input.text, "locked");
    assert!(typing.raised.is_empty());

    let fonts = fonts();
    let mut texts = Texts::default();
    let mut measuring = fonts.measuring(&mut texts, 1.0);
    let mut pieces = Vec::new();
    let mut draws = Draws::new(&mut pieces, &mut measuring, Focused::Visible, Lit::No);
    typing.input.draw(&typing.editing, &style(), &typing.laid, &mut draws);
    assert!(
        pieces.iter().all(|piece| matches!(piece, Piece::Text(_))),
        "disabled input must draw text only with no caret, selection, or composing quads",
    );
}

#[test]
fn placeholder_draws_muted_when_empty_and_hides_when_text_or_composition_is_present() {
    // Catches placeholder text failing to appear in muted ink when empty, or remaining visible over typed or IME text.
    let draw_runs = |input: &TextInput<Ev>, editing: &Editing| {
        let fonts = fonts();
        let mut texts = Texts::default();
        let mut measuring = fonts.measuring(&mut texts, 1.0);
        let mut pieces = Vec::new();
        let mut draws = Draws::new(&mut pieces, &mut measuring, Focused::No, Lit::No);
        let rect = Rect2::from_origin_size(Vec2::ZERO, Vec2::new(200.0, 24.0));
        let laid = Laid { rect, content: rect, clip: rect, extent: Vec2::ZERO, bar: Span::WHOLE, scale: 1.0 };
        input.draw(editing, &style(), &laid, &mut draws);
        pieces
            .into_iter()
            .find_map(|piece| match piece {
                Piece::Text(draw) => Some(draw.runs),
                _ => None,
            })
            .expect("text draw emitted")
    };

    let empty = TextInput::new("", Ev::Changed).placeholder(Str::from_static("Ask anything..."));
    let empty_runs = draw_runs(&empty, &Editing::default());
    assert_eq!(empty_runs.len(), 1);
    assert_eq!(empty_runs[0].text.as_str(), "Ask anything...");
    assert!(
        empty_runs[0].colour.alpha < style().colour.alpha * 0.6,
        "placeholder should render in muted ink: {:?}",
        empty_runs[0].colour
    );

    let composing = Editing { composing: Composing::Open { text: String::from("ni"), caret: 2 }, ..Editing::default() };
    let composing_runs = draw_runs(&empty, &composing);
    assert_eq!(composing_runs[0].text.as_str(), "ni");

    let filled = TextInput::new("hello", Ev::Changed).placeholder(Str::from_static("Ask anything..."));
    let filled_runs = draw_runs(&filled, &Editing::default());
    assert_eq!(filled_runs[0].text.as_str(), "hello");
    assert_eq!(filled_runs[0].colour, style().colour);
}

#[test]
fn read_only_text_input_allows_selection_and_copy_while_blocking_edits() {
    // Catches read_only either breaking focus/selection/copy or leaking edits via typing, delete, cut, paste, or IME.
    let input = TextInput { read_only: true, ..TextInput::new("secret-token", Ev::Changed).submit(Ev::Submitted) };
    let mut typing = Typing::new(input, 200.0, 1.0);

    assert_eq!(typing.input.pointer(&typing.editing), Pointer::Blocks(Cursor::Text));
    assert!(typing.input.focusable());

    let command = Held { control: true, ..PLAIN };
    // Select all and copy must still work on a read-only field.
    assert_eq!(typing.key("KeyA", command), Used::Used);
    assert_eq!(typing.key("KeyC", command), Used::Used);
    assert_eq!(typing.clips, vec![Clip::Copy(String::from("secret-token"))]);

    // Cut, paste, backspace, delete, enter, typed text, and IME composition must not mutate or raise events.
    typing.clips.clear();
    assert_eq!(typing.key("KeyX", command), Used::Used);
    assert_eq!(typing.key("KeyV", command), Used::Used);
    assert_eq!(typing.key("Backspace", PLAIN), Used::Used);
    assert_eq!(typing.key("Delete", PLAIN), Used::Used);
    assert_eq!(typing.key("Enter", PLAIN), Used::Used);
    typing.typed("injected");
    typing.reach(|input, editing, reached| input.composing(editing, "ime", 3, reached));

    assert!(typing.clips.is_empty(), "read_only must not emit cut or paste clipboard asks: {:?}", typing.clips);
    assert!(typing.raised.is_empty(), "read_only must not raise change or submit events: {:?}", typing.raised);
    assert_eq!(typing.editing.composing, Composing::Closed);
    assert_eq!(typing.input.text, "secret-token");
}

#[test]
fn dark_ink_placeholder_preserves_contrast_on_light_ground() {
    let fonts = fonts();
    let mut texts = Texts::default();
    let mut measuring = fonts.measuring(&mut texts, 1.0);
    let mut pieces = Vec::new();
    let mut draws = Draws::new(&mut pieces, &mut measuring, Focused::No, Lit::No);
    let rect = Rect2::from_origin_size(Vec2::ZERO, Vec2::new(200.0, 24.0));
    let laid = Laid { rect, content: rect, clip: rect, extent: Vec2::ZERO, bar: Span::WHOLE, scale: 1.0 };
    let mut light_ground_style = style();
    light_ground_style.colour = aethereal_render::text::Colour::opaque(0.08, 0.07, 0.06);
    let empty = TextInput::new("", Ev::Changed).placeholder(Str::from_static("Ask anything..."));
    empty.draw(&Editing::default(), &light_ground_style, &laid, &mut draws);
    let runs = pieces
        .into_iter()
        .find_map(|piece| match piece {
            Piece::Text(draw) => Some(draw.runs),
            _ => None,
        })
        .expect("placeholder draw emitted");
    assert_eq!(runs.len(), 1);
    assert!(
        runs[0].colour.alpha >= 0.80,
        "dark ink on light ground must stay legible instead of washing out: {:?}",
        runs[0].colour
    );
}
