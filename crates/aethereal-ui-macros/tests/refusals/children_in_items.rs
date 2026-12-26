// `children` cannot stand inside an `items` loop.
aethereal_ui::widget! {
    struct Looped { rows: Vec<u32> }

    Column { items: rows as row key row,
        Row { children }
    }
}

fn main() {}
