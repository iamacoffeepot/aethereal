//! ADR-0059 `#[actor(...)]` and ADR-0054 `impl Upgrades` checking and lowering (ADR-0066).

use crate::check::expr::PendingFunc;
use crate::check::{Checker, has_attr};
use crate::ir::{ActorHandlerIr, ActorHandlerKind, ActorIr, FuncId, StructId, Type};
use aethereal_actor::section::{Answers, Handled, Key, Made, Spawned};
use aethereal_data::KindId;
use std::collections::BTreeMap;
use syn::spanned::Spanned;
use syn::{Attribute, FnArg, GenericArgument, ImplItem, Item, ItemImpl, PathArguments, ReturnType};

/// Collected actor declaration waiting for function bodies to finish lowering before final assembly.
pub struct PendingActor {
    pub struct_id: StructId,
    pub declared: Made,
    pub config_ty: Type,
    pub begin_func: FuncId,
    pub begin_takes_ctx: bool,
    pub end_func: Option<FuncId>,
    pub end_takes_ctx: bool,
    pub upgrade_func: Option<FuncId>,
    pub take_over_func: Option<FuncId>,
    pub handlers: Vec<ActorHandlerIr>,
}

/// Scans `#[actor(...)]` and `impl Upgrades` blocks, registers all their methods/handlers into `pending_bodies`, and
/// returns the pending actor declarations.
pub fn collect_actors<'b>(
    checker: &mut Checker<'_>,
    file: &'b syn::File,
    pending_bodies: &mut Vec<PendingFunc<'b>>,
) -> Vec<PendingActor> {
    let mut actors: Vec<PendingActor> = Vec::new();
    let mut actor_index_by_struct: BTreeMap<StructId, usize> = BTreeMap::new();

    for item in &file.items {
        let Item::Impl(item_impl) = item else {
            continue;
        };
        if !has_attr(&item_impl.attrs, "actor") {
            continue;
        }
        if let Some(pending) = collect_one_actor(checker, item_impl, pending_bodies) {
            if actor_index_by_struct.contains_key(&pending.struct_id) {
                checker.error(item_impl.self_ty.span(), "duplicate `#[actor]` block for the same struct");
                continue;
            }
            actor_index_by_struct.insert(pending.struct_id, actors.len());
            actors.push(pending);
        }
    }

    for item in &file.items {
        let Item::Impl(item_impl) = item else {
            continue;
        };
        let Some((_, trait_path, _)) = &item_impl.trait_ else {
            continue;
        };
        if trait_path.segments.last().is_none_or(|seg| seg.ident != "Upgrades") {
            continue;
        }
        let Some(Type::Struct(struct_id)) = checker.resolve_syn_type(&item_impl.self_ty, None) else {
            checker.error(item_impl.self_ty.span(), "`impl Upgrades` target must be an actor struct");
            continue;
        };
        let Some(&actor_idx) = actor_index_by_struct.get(&struct_id) else {
            checker.error(item_impl.self_ty.span(), "`impl Upgrades` target has no `#[actor]` block");
            continue;
        };
        collect_upgrades_impl(checker, item_impl, &mut actors[actor_idx], pending_bodies);
    }

    actors
}

/// Finalizes checked [`PendingActor`]s into [`Checker::actors`].
pub fn finalize_actors(checker: &mut Checker<'_>, pending: Vec<PendingActor>) {
    for actor in pending {
        checker.actors.push(ActorIr {
            struct_id: actor.struct_id,
            declared: actor.declared,
            config_ty: actor.config_ty,
            begin_func: actor.begin_func,
            begin_takes_ctx: actor.begin_takes_ctx,
            end_func: actor.end_func,
            end_takes_ctx: actor.end_takes_ctx,
            upgrade_func: actor.upgrade_func,
            take_over_func: actor.take_over_func,
            handlers: actor.handlers,
        });
    }
}

#[allow(clippy::too_many_lines, reason = "collects begin, end, helper methods, and handlers for one #[actor] block")]
fn collect_one_actor<'b>(
    checker: &mut Checker<'_>,
    item_impl: &'b ItemImpl,
    pending_bodies: &mut Vec<PendingFunc<'b>>,
) -> Option<PendingActor> {
    let self_ty = checker.resolve_syn_type(&item_impl.self_ty, None)?;
    let Type::Struct(struct_id) = self_ty else {
        checker.error(item_impl.self_ty.span(), "`#[actor]` must target a struct type");
        return None;
    };
    let Some(kind_name) = checker.structs[struct_id.0].kind_name.clone() else {
        checker.error(item_impl.self_ty.span(), "actor struct must carry `#[kind(name = \"...\")]`");
        return None;
    };
    let Some(kind_id) = checker.structs[struct_id.0].kind_id else {
        checker.error(item_impl.self_ty.span(), "actor struct has no computed wire KindId");
        return None;
    };
    let Some(state_schema) = checker.structs[struct_id.0].schema.clone() else {
        checker.error(item_impl.self_ty.span(), "actor struct has no wire schema");
        return None;
    };
    let owner_name = checker.structs[struct_id.0].name.clone();
    let (keyed, spawner) = parse_actor_options(checker, &item_impl.attrs);

    let mut begin_info: Option<(FuncId, Type, bool)> = None;
    let mut end_info: Option<(FuncId, bool)> = None;
    let mut handlers: Vec<ActorHandlerIr> = Vec::new();
    let mut handled_section: Vec<Handled> = Vec::new();

    for impl_item in &item_impl.items {
        let ImplItem::Fn(method) = impl_item else {
            continue;
        };
        let short_name = method.sig.ident.to_string();
        let role = extract_role(&method.attrs);
        match (role, short_name.as_str()) {
            (None, "begin") => {
                if begin_info.is_some() {
                    checker.error(method.sig.ident.span(), "actor block has more than one `begin` method");
                    continue;
                }
                let Some((params, ret_ty)) = checker.resolve_fn_signature(&method.sig, Some(&self_ty)) else {
                    continue;
                };
                if params.is_empty() || params.len() > 2 {
                    checker.error(method.sig.span(), "`begin` takes `(cfg)` or `(cfg, &mut Beginning)`");
                    continue;
                }
                let config_ty = params[0].1.clone();
                let takes_ctx = params.len() == 2;
                if takes_ctx && params[1].1 != Type::BeginningCtx {
                    checker.error(method.sig.span(), "`begin` second parameter must be `&mut Beginning`");
                    continue;
                }
                let expected_ret = Type::Result { ok: Box::new(self_ty.clone()), err: Box::new(Type::Fault) };
                if ret_ty != expected_ret {
                    checker.error(method.sig.output.span(), "`begin` must return `Result<Self, Fault>`");
                    continue;
                }
                let func_id = checker.push_func_sig(
                    format!("{owner_name}::begin"),
                    Some(struct_id),
                    None,
                    &params,
                    ret_ty.clone(),
                );
                pending_bodies.push(PendingFunc {
                    func_id,
                    self_ty: Some(self_ty.clone()),
                    params,
                    ret_ty,
                    block: &method.block,
                    actor_ctx_struct: Some(struct_id),
                });
                begin_info = Some((func_id, config_ty, takes_ctx));
            }
            (None, "end") => {
                if end_info.is_some() {
                    checker.error(method.sig.ident.span(), "actor block has more than one `end` method");
                    continue;
                }
                let Some((params, ret_ty)) = checker.resolve_fn_signature(&method.sig, Some(&self_ty)) else {
                    continue;
                };
                if params.is_empty() || params.len() > 2 {
                    checker.error(method.sig.span(), "`end` takes `(self)` or `(self, &mut Ending)`");
                    continue;
                }
                let takes_ctx = params.len() == 2;
                if takes_ctx && params[1].1 != Type::EndingCtx {
                    checker.error(method.sig.span(), "`end` second parameter must be `&mut Ending`");
                    continue;
                }
                let expected_ret = Type::Result { ok: Box::new(Type::Unit), err: Box::new(Type::Fault) };
                if ret_ty != expected_ret {
                    checker.error(method.sig.output.span(), "`end` must return `Result<(), Fault>`");
                    continue;
                }
                let func_id =
                    checker.push_func_sig(format!("{owner_name}::end"), Some(struct_id), None, &params, ret_ty.clone());
                pending_bodies.push(PendingFunc {
                    func_id,
                    self_ty: Some(self_ty.clone()),
                    params,
                    ret_ty,
                    block: &method.block,
                    actor_ctx_struct: Some(struct_id),
                });
                end_info = Some((func_id, takes_ctx));
            }
            (None, _) => {
                let Some((params, ret_ty)) = checker.resolve_fn_signature(&method.sig, Some(&self_ty)) else {
                    continue;
                };
                let func_id = checker.push_func_sig(
                    format!("{owner_name}::{short_name}"),
                    Some(struct_id),
                    None,
                    &params,
                    ret_ty.clone(),
                );
                checker.struct_methods.insert((struct_id, short_name), func_id);
                pending_bodies.push(PendingFunc {
                    func_id,
                    self_ty: Some(self_ty.clone()),
                    params,
                    ret_ty,
                    block: &method.block,
                    actor_ctx_struct: Some(struct_id),
                });
            }
            (Some(role), _) => {
                if let Some((handler_ir, section_entry)) =
                    collect_handler(checker, struct_id, &owner_name, &self_ty, role, method, pending_bodies)
                {
                    handlers.push(handler_ir);
                    handled_section.push(section_entry);
                }
            }
        }
    }

    let Some((begin_func, config_ty, begin_takes_ctx)) = begin_info else {
        checker.error(item_impl.self_ty.span(), "`#[actor]` block must define a `begin` method");
        return None;
    };
    let Some(config_kind_id) = checker.kind_id_of_type(&config_ty) else {
        checker.error(
            item_impl.self_ty.span(),
            "`begin` config type must be a kind carrying `#[kind(name = \"...\")]` or imported from `KindCatalog`",
        );
        return None;
    };

    let (end_func, end_takes_ctx) = end_info.map_or((None, false), |(f, c)| (Some(f), c));
    let declared = Made {
        name: kind_name,
        id: kind_id,
        config: config_kind_id,
        keyed,
        spawner,
        depends: Vec::new(),
        spawns: Vec::new(),
        handlers: handled_section,
        state: state_schema,
    };

    Some(PendingActor {
        struct_id,
        declared,
        config_ty,
        begin_func,
        begin_takes_ctx,
        end_func,
        end_takes_ctx,
        upgrade_func: None,
        take_over_func: None,
        handlers,
    })
}

#[allow(clippy::too_many_lines, reason = "exhaustive ADR-0059 actor handler role dispatch")]
fn collect_handler<'b>(
    checker: &mut Checker<'_>,
    struct_id: StructId,
    owner_name: &str,
    self_ty: &Type,
    role: Role,
    method: &'b syn::ImplItemFn,
    pending_bodies: &mut Vec<PendingFunc<'b>>,
) -> Option<(ActorHandlerIr, Handled)> {
    let short_name = method.sig.ident.to_string();
    let (params, ret_ty) = checker.resolve_fn_signature(&method.sig, Some(self_ty))?;
    if params.len() < 2 || params.len() > 3 {
        checker.error(method.sig.span(), "actor handler takes `(&mut self, item)` or `(&mut self, item, &mut Turn)`");
        return None;
    }
    let expected_self = Type::Ref { mutable: true, inner: Box::new(self_ty.clone()) };
    if params[0].1 != expected_self {
        checker.error(method.sig.ident.span(), "actor handler must take `&mut self` first");
        return None;
    }
    let takes_turn = params.len() == 3;
    if takes_turn && params[2].1 != Type::TurnCtx {
        checker.error(method.sig.span(), "actor handler third parameter must be `&mut Turn`");
        return None;
    }

    let Type::Result { ok: ok_ty, err: err_ty } = &ret_ty else {
        checker.error(method.sig.output.span(), "actor handler must return `Result<..., Fault>`");
        return None;
    };
    if **err_ty != Type::Fault {
        checker.error(method.sig.output.span(), "actor handler error type must be `Fault`");
        return None;
    }

    let item_ty = params[1].1.clone();
    let returns_later = return_wraps_later(&method.sig.output);

    let (kind, section_entry) = match role {
        Role::Request => {
            if **ok_ty == Type::Unit {
                checker.error(method.sig.output.span(), "`#[request]` handler must return a non-unit reply kind");
                return None;
            }
            let Some(mail_id) = checker.kind_id_of_type(&item_ty) else {
                checker.error(method.sig.span(), "`#[request]` parameter must be a registered or `#[kind]` type");
                return None;
            };
            let Some(ans_id) = checker.kind_id_of_type(ok_ty) else {
                checker
                    .error(method.sig.output.span(), "`#[request]` answer type must be a registered or `#[kind]` type");
                return None;
            };
            (
                ActorHandlerKind::Request {
                    mail_kind_id: u64::from_le_bytes(mail_id.plain_bytes()),
                    mail_ty: item_ty,
                    answer_kind_id: u64::from_le_bytes(ans_id.plain_bytes()),
                    answer_ty: (**ok_ty).clone(),
                    returns_later,
                },
                Handled::Kind { kind: mail_id, answers: Answers::Kind { id: ans_id } },
            )
        }
        Role::Tell => {
            if **ok_ty != Type::Unit {
                checker.error(method.sig.output.span(), "`#[tell]` handler must return `Result<(), Fault>`");
                return None;
            }
            let Some(mail_id) = checker.kind_id_of_type(&item_ty) else {
                checker.error(method.sig.span(), "`#[tell]` parameter must be a registered or `#[kind]` type");
                return None;
            };
            (
                ActorHandlerKind::Tell { mail_kind_id: u64::from_le_bytes(mail_id.plain_bytes()), mail_ty: item_ty },
                Handled::Kind { kind: mail_id, answers: Answers::Nothing },
            )
        }
        Role::Answer => {
            if **ok_ty != Type::Unit {
                checker.error(method.sig.output.span(), "`#[answer]` handler must return `Result<(), Fault>`");
                return None;
            }
            let Type::Tuple(elems) = &item_ty else {
                checker.error(method.sig.span(), "`#[answer]` takes `(Answered<R>, C)`");
                return None;
            };
            if elems.len() != 2 {
                checker.error(method.sig.span(), "`#[answer]` takes `(Answered<R>, C)`");
                return None;
            }
            let Type::Answered(ans_ty) = &elems[0] else {
                checker.error(method.sig.span(), "`#[answer]` first tuple element must be `Answered<R>`");
                return None;
            };
            let ctx_ty = elems[1].clone();
            let Some(ans_id) = checker.kind_id_of_type(ans_ty) else {
                checker.error(method.sig.span(), "`#[answer]` answer type must be a kind");
                return None;
            };
            let Some(ctx_id) = checker.kind_id_of_type(&ctx_ty) else {
                checker.error(method.sig.span(), "`#[answer]` context type must be a kind");
                return None;
            };
            (
                ActorHandlerKind::Answer {
                    answer_kind_id: u64::from_le_bytes(ans_id.plain_bytes()),
                    answer_ty: (**ans_ty).clone(),
                    ctx_ty,
                },
                Handled::Answer { kind: ans_id, context: ctx_id },
            )
        }
        Role::On => {
            if **ok_ty != Type::Unit {
                checker.error(method.sig.output.span(), "`#[on]` handler must return `Result<(), Fault>`");
                return None;
            }
            let Some(stage_id) = checker.kind_id_of_type(&item_ty) else {
                checker.error(method.sig.span(), "`#[on]` stage type must be a kind");
                return None;
            };
            (
                ActorHandlerKind::On { stage_kind_id: u64::from_le_bytes(stage_id.plain_bytes()), stage_ty: item_ty },
                Handled::Stage { kind: stage_id },
            )
        }
        Role::Ended => {
            if **ok_ty != Type::Unit {
                checker.error(method.sig.output.span(), "`#[ended]` handler must return `Result<(), Fault>`");
                return None;
            }
            (ActorHandlerKind::Ended, Handled::Ended)
        }
        Role::Others => {
            if **ok_ty != Type::Unit {
                checker.error(method.sig.output.span(), "`#[others]` handler must return `Result<(), Fault>`");
                return None;
            }
            (ActorHandlerKind::Others, Handled::Others)
        }
    };

    // For `#[answer]`, allow `(ans, ctx)` tuple destructuring directly in parameter 1 by recording actual param pats in
    // PendingFunc via the AST method signature.
    let func_id =
        checker.push_func_sig(format!("{owner_name}::{short_name}"), Some(struct_id), None, &params, ret_ty.clone());

    // If parameter 1 is a tuple pattern `(a, b)`, rewrite local name / destructuring via a small wrapper or handle it in
    // `expr::lower_function_body` by storing the optional syn pattern on PendingFunc.
    let _ = method.sig.inputs.iter().nth(1);
    let mut param_pats = Vec::new();
    for input in &method.sig.inputs {
        if let FnArg::Typed(pt) = input
            && let syn::Pat::Tuple(tup) = &*pt.pat
        {
            param_pats.push(tup.clone());
        }
    }

    pending_bodies.push(PendingFunc {
        func_id,
        self_ty: Some(self_ty.clone()),
        params,
        ret_ty,
        block: &method.block,
        actor_ctx_struct: Some(struct_id),
    });
    if let Some(tup) = param_pats.first() {
        // Store binding names on parameter 1 for simple 2-element `(ans, ctx)` destructuring in `check/expr.rs`.
        if tup.elems.len() == 2 {
            let mut names = Vec::new();
            for elem in &tup.elems {
                match elem {
                    syn::Pat::Ident(ident) => names.push(ident.ident.to_string()),
                    _ => names.push(String::from("_")),
                }
            }
            checker.functions[func_id.0].locals[1].name = format!("__tuple2:{}:{}", names[0], names[1]);
        }
    }

    Some((ActorHandlerIr { func: func_id, kind, takes_turn }, section_entry))
}

fn collect_upgrades_impl<'b>(
    checker: &mut Checker<'_>,
    item_impl: &'b ItemImpl,
    actor: &mut PendingActor,
    pending_bodies: &mut Vec<PendingFunc<'b>>,
) {
    let struct_id = actor.struct_id;
    let self_ty = Type::Struct(struct_id);
    let owner_name = checker.structs[struct_id.0].name.clone();
    for impl_item in &item_impl.items {
        let ImplItem::Fn(method) = impl_item else {
            continue;
        };
        let short_name = method.sig.ident.to_string();
        match short_name.as_str() {
            "upgrade" => {
                let Some((params, ret_ty)) = checker.resolve_fn_signature(&method.sig, Some(&self_ty)) else {
                    continue;
                };
                let expected_self = Type::Ref { mutable: false, inner: Box::new(self_ty.clone()) };
                if params.len() != 1 || params[0].1 != expected_self || ret_ty != Type::Upgrade {
                    checker.error(method.sig.span(), "`upgrade` must have signature `fn upgrade(&self) -> Upgrade`");
                    continue;
                }
                let func_id = checker.push_func_sig(
                    format!("{owner_name}::upgrade"),
                    Some(struct_id),
                    None,
                    &params,
                    ret_ty.clone(),
                );
                pending_bodies.push(PendingFunc {
                    func_id,
                    self_ty: Some(self_ty.clone()),
                    params,
                    ret_ty,
                    block: &method.block,
                    actor_ctx_struct: Some(struct_id),
                });
                actor.upgrade_func = Some(func_id);
            }
            "take_over" => {
                let Some((params, ret_ty)) = checker.resolve_fn_signature(&method.sig, Some(&self_ty)) else {
                    continue;
                };
                let expected_ret = Type::Result { ok: Box::new(self_ty.clone()), err: Box::new(Type::TakeOverError) };
                if params.len() != 1 || params[0].1 != Type::Portable(struct_id) || ret_ty != expected_ret {
                    checker.error(
                        method.sig.span(),
                        "`take_over` must have signature `fn take_over(old: Portable<Self>) -> Result<Self, TakeOverError>`",
                    );
                    continue;
                }
                let func_id = checker.push_func_sig(
                    format!("{owner_name}::take_over"),
                    Some(struct_id),
                    None,
                    &params,
                    ret_ty.clone(),
                );
                pending_bodies.push(PendingFunc {
                    func_id,
                    self_ty: Some(self_ty.clone()),
                    params,
                    ret_ty,
                    block: &method.block,
                    actor_ctx_struct: Some(struct_id),
                });
                actor.take_over_func = Some(func_id);
            }
            other => {
                checker.error(
                    method.sig.ident.span(),
                    format!("unexpected method `{other}` inside `impl Upgrades` (expected `upgrade` or `take_over`)"),
                );
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Role {
    Request,
    Tell,
    Answer,
    On,
    Ended,
    Others,
}

fn extract_role(attrs: &[Attribute]) -> Option<Role> {
    for attr in attrs {
        let Some(ident) = attr.path().get_ident() else {
            continue;
        };
        match ident.to_string().as_str() {
            "request" => return Some(Role::Request),
            "tell" => return Some(Role::Tell),
            "answer" => return Some(Role::Answer),
            "on" => return Some(Role::On),
            "ended" => return Some(Role::Ended),
            "others" => return Some(Role::Others),
            _ => {}
        }
    }
    None
}

fn parse_actor_options(checker: &mut Checker<'_>, attrs: &[Attribute]) -> (Key, Spawned) {
    let mut keyed = Key::Singleton;
    let mut spawner = Spawned::Nobody;
    for attr in attrs {
        if attr.path().segments.last().is_none_or(|seg| seg.ident != "actor") {
            continue;
        }
        if matches!(attr.meta, syn::Meta::Path(_)) {
            continue;
        }
        let res = attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("key") {
                let ty: syn::Type = meta.value()?.parse()?;
                let is_unit = matches!(ty, syn::Type::Tuple(ref t) if t.elems.is_empty());
                keyed = if is_unit {
                    Key::Singleton
                } else {
                    Key::Instanced
                };
                Ok(())
            } else if meta.path.is_ident("parent") {
                let ty: syn::Type = meta.value()?.parse()?;
                if let syn::Type::Path(tp) = ty
                    && let Some(last) = tp.path.segments.last()
                {
                    let name = last.ident.to_string();
                    spawner = match name.as_str() {
                        "Top" => Spawned::Nobody,
                        "Anywhere" => Spawned::Anyone,
                        "Own" => Spawned::Own,
                        _ => {
                            let id = checker
                                .struct_by_name
                                .get(&name)
                                .and_then(|sid| checker.structs[sid.0].kind_id)
                                .or_else(|| checker.imported_kinds.get(&name).copied())
                                .unwrap_or_else(|| KindId::from_plain_bytes([0; 8]));
                            Spawned::Type { id }
                        }
                    };
                }
                Ok(())
            } else if meta.path.is_ident("depends") || meta.path.is_ident("spawns") {
                let content;
                syn::parenthesized!(content in meta.input);
                let _: proc_macro2::TokenStream = content.parse()?;
                Ok(())
            } else {
                Err(meta.error("unsupported `#[actor(...)]` option in Quine Slice 1"))
            }
        });
        if let Err(err) = res {
            checker.error(err.span(), err.to_string());
        }
    }
    (keyed, spawner)
}

fn return_wraps_later(output: &ReturnType) -> bool {
    let ReturnType::Type(_, ty) = output else {
        return false;
    };
    let syn::Type::Path(tp) = &**ty else {
        return false;
    };
    let Some(last) = tp.path.segments.last() else {
        return false;
    };
    let PathArguments::AngleBracketed(args) = &last.arguments else {
        return false;
    };
    let Some(GenericArgument::Type(syn::Type::Path(ok_tp))) = args.args.first() else {
        return false;
    };
    ok_tp.path.segments.last().is_some_and(|seg| seg.ident == "Later")
}
