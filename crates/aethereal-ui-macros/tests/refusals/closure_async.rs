// An `async` closure for an event, which runs in a turn that awaits nothing.
aethereal_ui::view! { Hud, ui,
    Column { Button { click => async || self.wide = true } }
}

fn main() {}
