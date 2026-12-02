// A part placed in a composite, which has no `self` to hold one.
aethereal_ui::widget! {
    struct Panel { title: String }

    Column { self.paint: Paint { palette: title } }
}

fn main() {}
