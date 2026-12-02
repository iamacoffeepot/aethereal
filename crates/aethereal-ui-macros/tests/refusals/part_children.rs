// A part's element given children: the part builds its own tree.
aethereal_ui::view! { Bar, ui,
    Column { self.paint: Paint { Text { "Inside" } } }
}

fn main() {}
