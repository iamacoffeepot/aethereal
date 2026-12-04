//! Pattern lowering, literal range checking, and match exhaustiveness checking (ADR-0066).

use crate::check::{Checker, ConstVal};
use crate::ir::{IntType, LocalId, Pattern, Type};
use std::collections::BTreeSet;
use syn::spanned::Spanned;
use syn::{Expr, Lit, LitInt, Pat};

/// Parses an integer literal with exact width and signedness range checking (including negated `MIN` literals).
///
/// # Errors
///
/// Returns an error message if the literal's suffix disagrees with `target` or its value is out of range.
pub fn parse_int_literal(lit: &LitInt, target: IntType, negated: bool) -> Result<i128, String> {
    let suffix = lit.suffix();
    if !suffix.is_empty() {
        let Some(suffix_ty) = int_type_from_suffix(suffix) else {
            return Err(format!("integer suffix `{suffix}` is outside the Quine subset"));
        };
        if suffix_ty != target {
            return Err(format!("integer literal suffix `{suffix}` does not match expected type `{target:?}`"));
        }
    }
    let digits = lit.base10_digits();
    let mag: u128 = digits.parse().map_err(|_| format!("integer literal `{lit}` overflows 128 bits"))?;
    let val: i128 = if negated {
        if !target.is_signed() {
            return Err(format!("cannot negate unsigned integer type `{target:?}`"));
        }
        let max_neg = (target.min_value()).unsigned_abs();
        if mag > max_neg {
            return Err(format!("integer literal `-{lit}` is out of range for `{target:?}`"));
        }
        if mag == i128::MIN.unsigned_abs() {
            i128::MIN
        } else {
            -(i128::try_from(mag).map_err(|_| format!("integer literal `-{lit}` out of range"))?)
        }
    } else {
        let max_pos = u128::try_from(target.max_value()).unwrap_or(0);
        if mag > max_pos {
            return Err(format!("integer literal `{lit}` is out of range for `{target:?}`"));
        }
        i128::try_from(mag).map_err(|_| format!("integer literal `{lit}` out of range"))?
    };

    if val < target.min_value() || val > target.max_value() {
        return Err(format!("integer literal `{val}` is out of range for `{target:?}`"));
    }
    Ok(val)
}

/// Maps a Rust integer literal suffix (`i8`, `u64`, etc.) to [`IntType`].
#[must_use]
pub fn int_type_from_suffix(suffix: &str) -> Option<IntType> {
    match suffix {
        "i8" => Some(IntType::I8),
        "u8" => Some(IntType::U8),
        "i16" => Some(IntType::I16),
        "u16" => Some(IntType::U16),
        "i32" => Some(IntType::I32),
        "u32" => Some(IntType::U32),
        "i64" => Some(IntType::I64),
        "u64" => Some(IntType::U64),
        _ => None,
    }
}

/// Evaluates a pattern constant expression (integer or negative integer literal) for range patterns.
pub fn eval_pat_int(checker: &mut Checker<'_>, expr: &Expr, target: IntType) -> Option<i128> {
    match expr {
        Expr::Lit(lit) => {
            if let Lit::Int(int_lit) = &lit.lit {
                match parse_int_literal(int_lit, target, false) {
                    Ok(v) => Some(v),
                    Err(msg) => {
                        checker.error(int_lit.span(), msg);
                        None
                    }
                }
            } else {
                checker.error(lit.span(), "expected integer literal in range pattern");
                None
            }
        }
        Expr::Unary(un) if matches!(un.op, syn::UnOp::Neg(_)) => {
            if let Expr::Lit(lit) = &*un.expr
                && let Lit::Int(int_lit) = &lit.lit
            {
                return match parse_int_literal(int_lit, target, true) {
                    Ok(v) => Some(v),
                    Err(msg) => {
                        checker.error(un.span(), msg);
                        None
                    }
                };
            }
            checker.error(un.span(), "expected negated integer literal in range pattern");
            None
        }
        Expr::Path(path) if path.path.segments.len() == 1 => {
            let name = path.path.segments[0].ident.to_string();
            if let Some(ConstVal::Int { ty, value }) = checker.consts.get(&name)
                && *ty == target
            {
                return Some(*value);
            }
            checker.error(path.span(), format!("unknown integer constant `{name}` in pattern"));
            None
        }
        _ => {
            checker.error(expr.span(), "unsupported bound in range pattern");
            None
        }
    }
}

/// Checks basic match exhaustiveness for unguarded arms across `bool`, `Option`, `Result`, `Answered`, user `Enum`s,
/// `Upgrade`/`Level`/`Why`, and wildcard/binding fallbacks.
pub fn check_match_exhaustive(
    checker: &mut Checker<'_>,
    span: proc_macro2::Span,
    scrutinee_ty: &Type,
    arms: &[(Pattern, bool)],
) {
    let unguarded: Vec<&Pattern> = arms.iter().filter(|(_, has_guard)| !*has_guard).map(|(p, _)| p).collect();
    if unguarded.iter().any(|p| is_irrefutable(p)) {
        return;
    }

    match scrutinee_ty {
        Type::Bool => {
            let mut has_true = false;
            let mut has_false = false;
            for pat in &unguarded {
                collect_bool_coverage(pat, &mut has_true, &mut has_false);
            }
            if !(has_true && has_false) {
                checker.error(span, "non-exhaustive `match` on `bool`: cover both `true` and `false`");
            }
        }
        Type::Option(_) => {
            let mut has_none = false;
            let mut has_some = false;
            for pat in &unguarded {
                collect_option_coverage(pat, &mut has_none, &mut has_some);
            }
            if !(has_none && has_some) {
                checker.error(span, "non-exhaustive `match` on `Option`: cover both `Some(_)` and `None`");
            }
        }
        Type::Result { .. } => {
            let mut has_ok = false;
            let mut has_err = false;
            for pat in &unguarded {
                collect_result_coverage(pat, &mut has_ok, &mut has_err);
            }
            if !(has_ok && has_err) {
                checker.error(span, "non-exhaustive `match` on `Result`: cover both `Ok(_)` and `Err(_)`");
            }
        }
        Type::Answered(_) => {
            let mut has_yes = false;
            let mut has_no = false;
            for pat in &unguarded {
                collect_answered_coverage(pat, &mut has_yes, &mut has_no);
            }
            if !(has_yes && has_no) {
                checker.error(span, "non-exhaustive `match` on `Answered`: cover both `Yes(_)` and `No(_)`");
            }
        }
        Type::Enum(enum_id) => {
            let total = checker.enums[enum_id.0].variants.len();
            let mut covered = BTreeSet::new();
            for pat in &unguarded {
                collect_enum_coverage(pat, &mut covered);
            }
            if covered.len() < total {
                let missing: Vec<String> = checker.enums[enum_id.0]
                    .variants
                    .iter()
                    .enumerate()
                    .filter(|(idx, _)| !covered.contains(idx))
                    .map(|(_, v)| v.name.clone())
                    .collect();
                checker.error(span, format!("non-exhaustive `match` on enum: missing {}", missing.join(", ")));
            }
        }
        Type::Upgrade => {
            let mut covered = BTreeSet::new();
            for pat in &unguarded {
                collect_int_coverage(pat, &mut covered);
            }
            if !(covered.contains(&0) && covered.contains(&1)) {
                checker.error(span, "non-exhaustive `match` on `Upgrade`: cover `Now` and `Later`");
            }
        }
        Type::Why => {
            let mut covered = BTreeSet::new();
            for pat in &unguarded {
                collect_int_coverage(pat, &mut covered);
            }
            if !(covered.contains(&0) && covered.contains(&1)) {
                checker.error(span, "non-exhaustive `match` on `Why`: cover `Closed` and `Faulted`");
            }
        }
        Type::Level => {
            let mut covered = BTreeSet::new();
            for pat in &unguarded {
                collect_int_coverage(pat, &mut covered);
            }
            if !(0..4).all(|v| covered.contains(&v)) {
                checker.error(span, "non-exhaustive `match` on `Level`: cover Debug, Info, Warn, and Error");
            }
        }
        _ => {
            checker.error(span, "non-exhaustive `match`: add a wildcard `_` arm");
        }
    }
}

/// Returns whether a pattern always matches any value of its type.
#[must_use]
pub fn is_irrefutable(pat: &Pattern) -> bool {
    match pat {
        Pattern::Wild | Pattern::Binding { .. } => true,
        Pattern::Struct { fields, .. } => fields.iter().all(|(_, p)| is_irrefutable(p)),
        Pattern::Tuple { elems, .. } => elems.iter().all(is_irrefutable),
        Pattern::Or(cases) => cases.iter().any(is_irrefutable),
        _ => false,
    }
}

fn collect_bool_coverage(pat: &Pattern, has_true: &mut bool, has_false: &mut bool) {
    match pat {
        Pattern::Bool(true) => *has_true = true,
        Pattern::Bool(false) => *has_false = true,
        Pattern::Wild | Pattern::Binding { .. } => {
            *has_true = true;
            *has_false = true;
        }
        Pattern::Or(cases) => {
            for case in cases {
                collect_bool_coverage(case, has_true, has_false);
            }
        }
        _ => {}
    }
}

fn collect_option_coverage(pat: &Pattern, has_none: &mut bool, has_some: &mut bool) {
    match pat {
        Pattern::OptionNone => *has_none = true,
        Pattern::OptionSome { inner, .. } if is_irrefutable(inner) => *has_some = true,
        Pattern::Wild | Pattern::Binding { .. } => {
            *has_none = true;
            *has_some = true;
        }
        Pattern::Or(cases) => {
            for case in cases {
                collect_option_coverage(case, has_none, has_some);
            }
        }
        _ => {}
    }
}

fn collect_result_coverage(pat: &Pattern, has_ok: &mut bool, has_err: &mut bool) {
    match pat {
        Pattern::ResultOk { inner, .. } if is_irrefutable(inner) => *has_ok = true,
        Pattern::ResultErr { inner, .. } if is_irrefutable(inner) => *has_err = true,
        Pattern::Wild | Pattern::Binding { .. } => {
            *has_ok = true;
            *has_err = true;
        }
        Pattern::Or(cases) => {
            for case in cases {
                collect_result_coverage(case, has_ok, has_err);
            }
        }
        _ => {}
    }
}

fn collect_answered_coverage(pat: &Pattern, has_yes: &mut bool, has_no: &mut bool) {
    match pat {
        Pattern::AnsweredYes { inner, .. } if is_irrefutable(inner) => *has_yes = true,
        Pattern::AnsweredNo => *has_no = true,
        Pattern::Wild | Pattern::Binding { .. } => {
            *has_yes = true;
            *has_no = true;
        }
        Pattern::Or(cases) => {
            for case in cases {
                collect_answered_coverage(case, has_yes, has_no);
            }
        }
        _ => {}
    }
}

fn collect_enum_coverage(pat: &Pattern, covered: &mut BTreeSet<usize>) {
    match pat {
        Pattern::EnumVariant { variant, fields, .. } if fields.iter().all(|(_, p)| is_irrefutable(p)) => {
            covered.insert(*variant);
        }
        Pattern::Or(cases) => {
            for case in cases {
                collect_enum_coverage(case, covered);
            }
        }
        _ => {}
    }
}

fn collect_int_coverage(pat: &Pattern, covered: &mut BTreeSet<i128>) {
    match pat {
        Pattern::Int { value, .. } => {
            covered.insert(*value);
        }
        Pattern::Or(cases) => {
            for case in cases {
                collect_int_coverage(case, covered);
            }
        }
        _ => {}
    }
}

/// Collects every [`LocalId`] bound by a lowered [`Pattern`].
pub fn collect_pattern_bindings(pat: &Pattern, out: &mut Vec<LocalId>) {
    match pat {
        Pattern::Binding { local, .. } => out.push(*local),
        Pattern::OptionSome { inner, .. }
        | Pattern::ResultOk { inner, .. }
        | Pattern::ResultErr { inner, .. }
        | Pattern::AnsweredYes { inner, .. } => collect_pattern_bindings(inner, out),
        Pattern::EnumVariant { fields, .. } | Pattern::Struct { fields, .. } => {
            for (_, field_pat) in fields {
                collect_pattern_bindings(field_pat, out);
            }
        }
        Pattern::Tuple { elems, .. } => {
            for elem in elems {
                collect_pattern_bindings(elem, out);
            }
        }
        Pattern::Or(cases) => {
            if let Some(first) = cases.first() {
                collect_pattern_bindings(first, out);
            }
        }
        Pattern::Wild
        | Pattern::Bool(_)
        | Pattern::Char(_)
        | Pattern::Int { .. }
        | Pattern::IntRange { .. }
        | Pattern::OptionNone
        | Pattern::AnsweredNo => {}
    }
}

/// Checks whether a `syn::Pat` is a simple variable binding or wildcard (for fast `let` bindings).
#[must_use]
pub fn simple_ident_pat(pat: &Pat) -> Option<(String, bool, Option<&syn::Type>)> {
    match pat {
        Pat::Ident(ident) if ident.subpat.is_none() => {
            Some((ident.ident.to_string(), ident.mutability.is_some(), None))
        }
        Pat::Wild(_) => Some((String::from("_"), false, None)),
        Pat::Type(pat_type) => {
            let (name, is_mut, _) = simple_ident_pat(&pat_type.pat)?;
            Some((name, is_mut, Some(&pat_type.ty)))
        }
        Pat::Paren(paren) => simple_ident_pat(&paren.pat),
        _ => None,
    }
}
