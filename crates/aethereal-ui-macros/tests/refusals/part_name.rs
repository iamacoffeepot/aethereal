// A name within a part, which stands wherever its holder places it, so its own nodes have no one path.
aethereal_ui::part! { Paint, (palette: u32),
    Column { Text { name: swatch, "Swatch" } }
}

fn main() {}
