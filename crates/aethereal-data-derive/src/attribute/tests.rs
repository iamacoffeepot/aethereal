use super::erase::{Erasures, erase};
use super::expand;
use quote::{ToTokens, quote};
use syn::Type;

/// `written` erased, and how many wrappers erasing it rewrote.
fn erased(written: &str) -> (String, usize) {
    let mut ty: Type = syn::parse_str(written).expect("a type");
    let mut erasures = Erasures::default();
    erase(&mut ty, &mut erasures).expect("erased");

    (ty.to_token_stream().to_string(), erasures.count)
}

/// `expected` as the tokens of a type print.
fn printed(expected: &str) -> String {
    syn::parse_str::<Type>(expected).expect("a type").to_token_stream().to_string()
}

#[test]
fn each_wrapper_is_erased_through_every_container_that_holds_it() {
    // Catches a container erasing stops at (an `Option`, a `Vec`, a map's value, a tuple, an array), which would leave
    // a type the build without the feature lacks, and a wrapper erased to the wrong stand-in.
    let cases = [
        ("Handle<Gpu>", "Handle<::aethereal_actor::Erased>", 1),
        ("aethereal_actor::Given<Front>", "aethereal_actor::Given<::aethereal_actor::Erased>", 1),
        ("Held<TextMade>", "Held<()>", 1),
        ("ActorRef<AcpSession>", "ActorRef<()>", 1),
        ("Option<Handle<Gpu>>", "Option<Handle<::aethereal_actor::Erased>>", 1),
        ("Vec<ActorRef<Worker>>", "Vec<ActorRef<()>>", 1),
        ("BTreeMap<u64, Vec<Handle<Controller<Present>>>>", "BTreeMap<u64, Vec<Handle<::aethereal_actor::Erased>>>", 1),
        ("(u64, Held<Pixels>, [ActorRef<A>; 2])", "(u64, Held<()>, [ActorRef<()>; 2])", 2),
    ];

    for (written, expected, count) in cases {
        assert_eq!(erased(written), (printed(expected), count), "{written}");
    }
}

#[test]
fn a_protocol_reference_and_its_subscribers_are_kept_as_written() {
    // Catches erasing what a `ProtocolRef<P>` or `Subscribers<P>` names: their layout holds `P`'s protocol, so a
    // rewritten `P` would change the kind's id between builds.
    for written in ["ProtocolRef<(DispatchRan,)>", "Subscribers<(FrameStats,)>", "Vec<(u64, ProtocolRef<Tiles>)>"] {
        assert_eq!(erased(written), (printed(written), 0), "{written}");
    }
}

#[test]
fn a_type_erasing_cannot_see_into_is_refused() {
    // Catches a field whose type hides its parts (a macro's) passed through unerased, a guess the erased build would
    // only find wrong at the type it names, if at all.
    let mut ty: Type = syn::parse_str("held!(Gpu)").expect("a type");

    assert!(erase(&mut ty, &mut Erasures::default()).is_err());
}

#[test]
fn erase_names_its_feature() {
    // Catches an `erase` that defaults its feature: which builds hold the type as written is the crate's to say.
    let item = quote! { struct Renderer { gpu: Handle<Gpu> } };

    for attribute in [quote!(name = "aether.render", erase), quote!(erase()), quote!(erase(with = "host"))] {
        assert!(expand(attribute.clone(), item.clone()).is_err(), "{attribute}");
    }
    assert!(expand(quote!(name = "aether.render", erase(without = "host")), item).is_ok());
}

#[test]
fn erase_refuses_a_type_with_nothing_to_erase() {
    // Catches an `erase` that writes two copies of one layout, which reads as though the type held what it does not.
    let item = quote! { struct Plainly { count: u64, listener: ProtocolRef<(Told,)> } };

    assert!(expand(quote!(erase(without = "host")), item).is_err());
}

#[test]
fn shorthand_kind_attribute_expands_with_and_without_erase() {
    // Catches `#[aethereal_data::kind("…")]` failing to expand or allowing duplicate names alongside `name = "…"`.
    let plain = quote! { struct Plainly { count: u64 } };
    let erased = quote! { struct Renderer { gpu: Handle<Gpu> } };

    assert!(expand(quote!("aether.plainly"), plain.clone()).is_ok());
    assert!(expand(quote!("aether.render", erase(without = "host")), erased).is_ok());
    assert!(expand(quote!("aether.a", name = "aether.b"), plain.clone()).is_err());
    assert!(expand(quote!("aether.a", "aether.b"), plain).is_err());
}
