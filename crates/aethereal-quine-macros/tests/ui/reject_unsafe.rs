use aethereal_quine_macros::quine;

quine! {
    fn bad() {
        unsafe {}
    }
}

fn main() {}
