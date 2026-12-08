//! A type's form in a build that holds none of the resources or actors it names: each of the four wrappers whose
//! layout is the same whatever they wrap rewritten to wrap a stand-in, through every type that holds one (ADR-0006,
//! ADR-0010).
//!
//! `Handle<R>` and `Given<R>` are their ticket, `Held<A>` its owed request, and `ActorRef<T>` the actor and seat it
//! names, whatever `R`, `A`, or `T` is, so rewriting what they wrap keeps the type's layout, and its kind's id, as it
//! is. Nothing else is rewritten: `ProtocolRef<P>` and `Subscribers<P>` are laid out with `P`'s protocol, and any
//! other path is kept as written, so a type the erased build lacks that a wrapper this does not know, or an alias,
//! hides is an error where it is named, never a guess.

use core::iter;
use quote::ToTokens;
use syn::{GenericArgument, PathArguments, ReturnType, Type, TypeParamBound, parse_quote};

/// A wrapper whose layout is the same whatever it wraps, by the last segment of its path, and what it wraps once
/// erased.
const ERASED: [(&str, Stand); 4] =
    [("Handle", Stand::Resource), ("Given", Stand::Resource), ("Held", Stand::Unit), ("ActorRef", Stand::Unit)];

/// What an erased wrapper wraps.
#[derive(Clone, Copy)]
enum Stand {
    /// `::aethereal_actor::Erased`, a resource none is ever made of.
    Resource,
    /// `()`.
    Unit,
}

/// How many wrappers a type held, each rewritten.
#[derive(Default)]
pub struct Erasures {
    pub count: usize,
}

/// Rewrites `ty` to its erased form, counting each wrapper rewritten in `erasures`, and refusing a type whose parts
/// it cannot see: a macro's, a function's, or one left to inference.
pub fn erase(ty: &mut Type, erasures: &mut Erasures) -> syn::Result<()> {
    // An explicit work stack, as a field's type nests as deep as its author writes it.
    let mut stack: Vec<&mut Type> = vec![ty];
    while let Some(ty) = stack.pop() {
        match ty {
            Type::Path(path) => {
                if let Some(qself) = &mut path.qself {
                    stack.push(&mut qself.ty);
                }
                let Some(last) = path.path.segments.last_mut() else {
                    continue;
                };
                let name = last.ident.to_string();
                if let Some((_, stand)) = ERASED.iter().find(|(wrapper, _)| *wrapper == name) {
                    let PathArguments::AngleBracketed(arguments) = &mut last.arguments else {
                        let message = format!("`{name}` is erased by what it wraps: write it `{name}<…>`");
                        return Err(syn::Error::new_spanned(&last.ident, message));
                    };
                    let stand: GenericArgument = match stand {
                        Stand::Resource => parse_quote!(::aethereal_actor::Erased),
                        Stand::Unit => parse_quote!(()),
                    };
                    arguments.args = iter::once(stand).collect();
                    erasures.count += 1;
                    continue;
                }
                for segment in &mut path.path.segments {
                    if let PathArguments::AngleBracketed(arguments) = &mut segment.arguments {
                        for argument in &mut arguments.args {
                            if let GenericArgument::Type(inner) = argument {
                                stack.push(inner);
                            }
                        }
                    }
                }
            }
            Type::Tuple(tuple) => stack.extend(tuple.elems.iter_mut()),
            Type::Array(array) => stack.push(&mut array.elem),
            Type::Slice(slice) => stack.push(&mut slice.elem),
            Type::Group(group) => stack.push(&mut group.elem),
            Type::Paren(paren) => stack.push(&mut paren.elem),
            Type::Reference(reference) => stack.push(&mut reference.elem),
            Type::Ptr(pointer) => stack.push(&mut pointer.elem),
            Type::TraitObject(object) => {
                for bound in &mut object.bounds {
                    if let TypeParamBound::Trait(bound) = bound {
                        for segment in &mut bound.path.segments {
                            push_arguments(&mut segment.arguments, &mut stack);
                        }
                    }
                }
            }
            Type::Never(_) => {}
            other => return Err(unseen(other)),
        }
    }

    Ok(())
}

/// Pushes the types of `arguments`, angle-bracketed or a function's, onto `stack`.
fn push_arguments<'a>(arguments: &'a mut PathArguments, stack: &mut Vec<&'a mut Type>) {
    match arguments {
        PathArguments::AngleBracketed(arguments) => {
            for argument in &mut arguments.args {
                if let GenericArgument::Type(inner) = argument {
                    stack.push(inner);
                }
            }
        }
        PathArguments::Parenthesized(arguments) => {
            stack.extend(arguments.inputs.iter_mut());
            if let ReturnType::Type(_, output) = &mut arguments.output {
                stack.push(output);
            }
        }
        PathArguments::None => {}
    }
}

/// The refusal of a type whose parts erasing cannot see.
fn unseen(ty: &Type) -> syn::Error {
    let message = format!(
        "`erase` cannot see into `{}`: write the field's type out, as erasing never guesses what it holds",
        ty.to_token_stream()
    );

    syn::Error::new_spanned(ty, message)
}
