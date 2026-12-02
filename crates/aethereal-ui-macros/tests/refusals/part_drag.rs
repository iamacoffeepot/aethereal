// A drag within a part: a drag ends in a drop, which is a screen actor's.
aethereal_ui::part! { Shelf,
    Column { Text { drag: self.item, "Item" } }
}

fn main() {}
