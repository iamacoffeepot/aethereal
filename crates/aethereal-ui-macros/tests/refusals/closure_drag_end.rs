// A closure at a drag's end that takes a parameter, where the end hands a payload a method takes.
aethereal_ui::view! { Hud, ui,
    Column { drag: self.id, drop_outside => |ware| self.gone = ware }
}

fn main() {}
