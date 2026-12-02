// A style called with a name the composite does not declare as a param, borrowed or not.
aethereal_ui::widget! {
    struct Card { tint: aethereal_ui::Style }

    Column { style: framed(&tnit, colour) { padding: 4 } }
}

fn framed(_: &aethereal_ui::Style, _: &aethereal_ui::Style) -> aethereal_ui::Style {
    aethereal_ui::Style::default()
}

fn main() {}
