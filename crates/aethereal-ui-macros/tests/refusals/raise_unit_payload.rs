// A unit `raises` event cannot be passed a payload argument.
aethereal_ui::widget! {
    struct Bad { id: u32 }
    raises toggle;

    Button { click => toggle(id) }
}

fn main() {}
