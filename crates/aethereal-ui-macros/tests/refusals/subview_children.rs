// A subview builds its own tree: its mount takes only `show`, never children or styles.
aethereal_ui::view! { Bar, ui,
    Column {
        subview titlebar::Titlebar {
            Text { "nope" }
        }
    }
}

fn main() {}
