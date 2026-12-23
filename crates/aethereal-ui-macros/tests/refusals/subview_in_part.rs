// A part cannot mount a screen subview: subviews read their screen directly.
aethereal_ui::part! { Panel,
    Column {
        subview titlebar::Titlebar {}
    }
}

fn main() {}
