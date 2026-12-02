// A child actor's slot within a part, which a screen actor alone holds children for.
aethereal_ui::part! { Minimap,
    Column { child { actor: self.map, area: CallArea::Inherit } }
}

fn main() {}
