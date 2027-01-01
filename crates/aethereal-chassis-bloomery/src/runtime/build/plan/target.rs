//! Whether a manifest's `[target.<spec>]` table applies to a guest: a build for `wasm32-unknown-unknown`, as Cargo
//! decides it, so the planner takes a guest's dependencies and leaves its host's.

pub use aethereal_bloomery_tree::programs::guest_target_spec_holds as holds;

#[cfg(test)]
mod tests {
    use super::holds;

    #[test]
    fn a_guest_takes_wasm32_tables_and_leaves_its_host_s() {
        // Catches a guest planned with a native chassis's dependencies (`cfg(not(target_arch = "wasm32"))`, as
        // Bloomery's own manifest has), or without those a table keeps for wasm32 alone.
        let cases = [
            ("cfg(not(target_arch = \"wasm32\"))", false),
            ("cfg(target_arch = \"wasm32\")", true),
            ("cfg(all(target_family = \"wasm\", target_os = \"unknown\"))", true),
            ("cfg(any(unix, windows))", false),
            ("cfg(any(unix, target_pointer_width = \"32\",))", true),
            ("cfg(all())", true),
            ("wasm32-unknown-unknown", true),
            ("x86_64-unknown-linux-gnu", false),
        ];
        for (spec, expected) in cases {
            assert_eq!(holds(spec), Ok(expected), "{spec}");
        }
    }

    #[test]
    fn a_spec_that_does_not_read_is_refused_rather_than_guessed() {
        // Catches a malformed spec read as holding or not, which would take or leave dependencies silently.
        for spec in ["cfg(target_arch = wasm32)", "cfg(not(unix)", "cfg(all(unix) windows)", "cfg(\"x\")"] {
            assert!(holds(spec).is_err(), "{spec}");
        }
        let deep = format!("cfg({}unix{})", "not(".repeat(40), ")".repeat(40));
        assert!(holds(&deep).is_err_and(|why| why.contains("deeper")), "a nesting past the cap is refused");
    }
}
