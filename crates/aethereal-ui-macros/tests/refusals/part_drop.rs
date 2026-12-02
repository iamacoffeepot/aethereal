// A drop within a part: a drop is a screen actor's, which other actors mail.
aethereal_ui::part! { Shelf,
    Column { Text { drop => self.place(), "Shelf" } }
}

fn main() {}
