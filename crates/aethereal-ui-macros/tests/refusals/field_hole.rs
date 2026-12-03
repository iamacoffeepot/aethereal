// An operator in a hole of a field's string: held to the reference subset, as a text's holes are.
aethereal_ui::view! { Hud, ui,
    Tabs { selected: self.tab,
        Tab { title: "Gold: {self.gold + 1}", Text { "gold" } }
    }
}

fn main() {}
