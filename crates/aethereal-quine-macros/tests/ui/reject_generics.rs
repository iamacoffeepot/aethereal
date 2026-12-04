use aethereal_quine_macros::quine;

quine! {
    struct Wrap<T> {
        value: T,
    }
}

fn main() {}
