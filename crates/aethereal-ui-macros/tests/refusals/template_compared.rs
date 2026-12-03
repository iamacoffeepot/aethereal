// A string with holes compared with: it is a field's value, and a comparison is with a literal or a reference.
aethereal_ui::view! { Hud, ui,
    Column {
        Text { show: self.mode == "mode {self.index}", "shown" }
    }
}

fn main() {}
