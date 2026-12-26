// A composite may place `children` at most once.
aethereal_ui::widget! {
    struct Bad { open: bool }

    Column {
        Column { children }
        Column { children }
    }
}

fn main() {}
