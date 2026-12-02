// A closure for a drop, whose method names the payload's kind it takes.
aethereal_ui::view! { Hud, ui,
    Column { drop => |ware| self.ware = ware }
}

fn main() {}
