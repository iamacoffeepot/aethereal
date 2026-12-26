// `tooltip_side` requires `tooltip` on the same element.
aethereal_ui::view! { Hud, ui,
    Button { tooltip_side: Side::Above, click => self.go() }
}

fn main() {}
