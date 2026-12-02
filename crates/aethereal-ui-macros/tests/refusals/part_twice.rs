// One part placed twice: its events would go to one variant from two places.
aethereal_ui::view! { Bar, ui,
    Column {
        self.paint: Paint {}
        self.paint: Paint {}
    }
}

fn main() {}
