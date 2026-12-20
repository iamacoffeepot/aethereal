//! Experimental subject-lifecycle breathing report (`cargo xtask style-breath [<path>]`).
//!
//! Computes overlapping def–use live intervals of local variables inside each function block. When a multi-statement
//! subject (or control-flow block) finishes and the next statement begins a disjoint subject with no blank line or
//! comment separating them, reports a candidate missing breath.

use std::collections::{BTreeMap, BTreeSet};
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{Block, Ident, Pat, Stmt};

/// One candidate missing blank line between disjoint statement lifecycles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BreathHint {
    pub line: usize,
    pub finished_subjects: Vec<String>,
}

/// Scans a parsed file and returns candidate missing subject-lifecycle breaths.
pub fn scan_file(file: &syn::File, source: &str) -> Vec<BreathHint> {
    let lines: Vec<&str> = source.lines().collect();
    let mut visitor = BreathVisitor { lines: &lines, hints: Vec::new() };

    visitor.visit_file(file);
    visitor.hints.sort_by_key(|h| h.line);
    visitor.hints
}

struct BreathVisitor<'a> {
    lines: &'a [&'a str],
    hints: Vec<BreathHint>,
}

impl<'ast> Visit<'ast> for BreathVisitor<'_> {
    fn visit_block(&mut self, block: &'ast Block) {
        analyze_block(block, self.lines, &mut self.hints);
        visit::visit_block(self, block);
    }
}

struct StmtInfo {
    start_line: usize,
    end_line: usize,
    defs: Vec<String>,
    uses: BTreeSet<String>,
    is_block_control: bool,
}

fn analyze_block(block: &Block, lines: &[&str], hints: &mut Vec<BreathHint>) {
    if block.stmts.len() < 3 {
        return;
    }

    let infos: Vec<StmtInfo> = block.stmts.iter().map(extract_stmt_info).collect();

    // Build [first_def, last_use] live intervals for each local binding in this block.
    let mut intervals: Vec<(usize, usize, String)> = Vec::new();
    for (idx, info) in infos.iter().enumerate() {
        for name in &info.defs {
            let mut last = idx;
            for (later_idx, later) in infos.iter().enumerate().skip(idx + 1) {
                if later.uses.contains(name) {
                    last = later_idx;
                }
            }
            intervals.push((idx, last, name.clone()));
        }
    }

    // Merge overlapping live intervals into connected subject paragraphs.
    intervals.sort_by_key(|(lo, hi, _)| (*lo, *hi));
    let mut paragraphs: Vec<(usize, usize, Vec<String>)> = Vec::new();
    for (lo, hi, name) in intervals {
        if let Some(last) = paragraphs.last_mut() {
            if lo <= last.1 {
                if hi > last.1 {
                    last.1 = hi;
                }
                if !last.2.contains(&name) {
                    last.2.push(name);
                }
                continue;
            }
        }
        paragraphs.push((lo, hi, vec![name]));
    }

    // Track which statements are covered by a merged multi-statement paragraph ending at `end_idx`.
    let mut paragraph_ends: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    for (lo, hi, names) in paragraphs {
        if hi > lo || infos[hi].is_block_control {
            paragraph_ends.insert(hi, names);
        }
    }

    for (end_idx, finished_subjects) in paragraph_ends {
        let next_idx = end_idx + 1;
        if next_idx >= infos.len() {
            continue;
        }

        let prev_end = infos[end_idx].end_line;
        let next_start = infos[next_idx].start_line;
        if !has_separator_between(lines, prev_end, next_start) {
            hints.push(BreathHint { line: next_start, finished_subjects });
        }
    }
}

fn has_separator_between(lines: &[&str], prev_end_1based: usize, next_start_1based: usize) -> bool {
    if next_start_1based <= prev_end_1based + 1 {
        return false;
    }

    for line_num in (prev_end_1based + 1)..next_start_1based {
        if let Some(line) = lines.get(line_num.saturating_sub(1)) {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with("//") {
                return true;
            }
        }
    }

    false
}

fn extract_stmt_info(stmt: &Stmt) -> StmtInfo {
    let start_line = stmt.span().start().line;
    let end_line = stmt.span().end().line;
    let mut defs = Vec::new();
    let mut uses = BTreeSet::new();
    let mut is_block_control = false;

    match stmt {
        Stmt::Local(local) => {
            collect_pat_idents(&local.pat, &mut defs);
            if let Some(init) = &local.init {
                collect_expr_idents(&init.expr, &mut uses);
                if let Some((_, diverge)) = &init.diverge {
                    collect_expr_idents(diverge, &mut uses);
                    is_block_control = true;
                }
            }
        }
        Stmt::Expr(expr, _) => {
            collect_expr_idents(expr, &mut uses);
            is_block_control = matches!(
                expr,
                syn::Expr::ForLoop(_)
                    | syn::Expr::While(_)
                    | syn::Expr::Loop(_)
                    | syn::Expr::If(_)
                    | syn::Expr::Match(_)
            );
        }
        Stmt::Macro(mac) => {
            for token in mac.mac.tokens.clone() {
                if let proc_macro2::TokenTree::Ident(ident) = token {
                    uses.insert(ident.to_string());
                }
            }
        }
        Stmt::Item(_) => {}
    }

    StmtInfo { start_line, end_line, defs, uses, is_block_control }
}

fn collect_pat_idents(pat: &Pat, out: &mut Vec<String>) {
    struct PatCollector<'a>(&'a mut Vec<String>);

    impl<'ast> Visit<'ast> for PatCollector<'_> {
        fn visit_pat_ident(&mut self, node: &'ast syn::PatIdent) {
            let name = node.ident.to_string();
            if name != "_" && !name.starts_with('_') {
                self.0.push(name);
            }
            visit::visit_pat_ident(self, node);
        }
    }

    PatCollector(out).visit_pat(pat);
}

fn collect_expr_idents(expr: &syn::Expr, out: &mut BTreeSet<String>) {
    struct IdentCollector<'a>(&'a mut BTreeSet<String>);

    impl<'ast> Visit<'ast> for IdentCollector<'_> {
        fn visit_ident(&mut self, node: &'ast Ident) {
            self.0.insert(node.to_string());
        }
    }

    IdentCollector(out).visit_expr(expr);
}

#[cfg(test)]
mod tests {
    use super::scan_file;

    #[test]
    fn merges_overlapping_intervals_and_flags_missing_breaths() {
        let source = r"
fn demo(w: usize) {
    let mut a = 5;
    a += 1;
    let mut b = 6;
    b += 6;
    let mut u = 0;
    let mut v = 0;
    for i in u..w {
        for j in v..w {
            let _ = (i, j);
        }
    }
    let done = w;
    let _ = done;
}
";
        let parsed = syn::parse_file(source).expect("valid Rust");
        let hints = scan_file(&parsed, source);
        let subjects: Vec<Vec<String>> = hints.into_iter().map(|h| h.finished_subjects).collect();

        assert_eq!(
            subjects,
            vec![vec![String::from("a")], vec![String::from("b")], vec![String::from("u"), String::from("v")]]
        );
    }

    #[test]
    fn allows_properly_spaced_subject_paragraphs() {
        let source = r"
fn demo(w: usize) {
    let mut a = 5;
    a += 1;

    let mut b = 6;
    b += 6;

    let mut u = 0;
    let mut v = 0;
    for i in u..w {
        for j in v..w {
            let _ = (i, j);
        }
    }

    let done = w;
    let _ = done;
}
";
        let parsed = syn::parse_file(source).expect("valid Rust");
        let hints = scan_file(&parsed, source);

        assert!(hints.is_empty());
    }
}
