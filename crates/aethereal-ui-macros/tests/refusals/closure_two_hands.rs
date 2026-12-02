// An event's closure that takes two parameters, where a widget hands one value at most.
aethereal_ui::view! { Hud, ui,
    Column { Slider { change => |low, high| self.span = (low, high) } }
}

fn main() {}
