// An event's closure that reads a local of the view, which does not stand when the event is taken.
aethereal_ui::view! { Hud, ui,
    Column { items: self.items as item key item.id,
        Button { click => || self.chosen = item.id }
    }
}

fn main() {}
