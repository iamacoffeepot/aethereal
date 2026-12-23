// One subview mounted twice: its events and node variants would collide.
aethereal_ui::view! { Bar, ui,
    Column {
        subview titlebar::Titlebar {}
        subview titlebar::Titlebar {}
    }
}

fn main() {}
