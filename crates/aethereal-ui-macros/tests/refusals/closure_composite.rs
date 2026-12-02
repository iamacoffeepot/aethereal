// A closure in a composite, which has no `self` to run it in.
aethereal_ui::widget! {
    struct Gauge {}

    Button { click => || self.open = true }
}

fn main() {}
