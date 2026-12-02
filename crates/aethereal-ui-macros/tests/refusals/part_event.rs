// A part's element given an event other than `out`, the one it raises to its holder.
aethereal_ui::view! { Bar, ui,
    Column { self.paint: Paint { click => self.painted() } }
}

fn main() {}
