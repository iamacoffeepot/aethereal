// A borrowed `&str` set as a text's string: a `Str` is made where the text is made, so copying it is written there,
// never done by the markup behind the borrow (ADR-0062).
use aethereal_ui::prelude::*;

aethereal_ui::widget! {
    struct Label { name: &'static str }

    Text { text: name }
}

fn main() {}
