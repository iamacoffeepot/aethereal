use aethereal_quine_macros::quine;

quine! {
    fn bad(x: &i32) -> &i32 {
        x
    }
}

fn main() {}
