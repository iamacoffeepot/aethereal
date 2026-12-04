//! Exhaustive Core IR to WebAssembly emitter and splicer driver (ADR-0066).
//!
//! Every enum in [`crate::ir`] is matched exhaustively across `layout`, `expr`, and `actor` with zero `_ => {}`
//! catch-all arms.

mod actor;
mod expr;
mod layout;
mod ops;

use crate::check::types::{is_wasm_scalar, scalar_val_type, type_layout};
use crate::ir::{Func, FuncId, Module};
use crate::splice::{RuntimeExports, RuntimeTemplate, SpliceError, SplicePlan, SplicedActor, SplicedFunction};
use wasm_encoder::{Function, ValType};

/// Shared emission state building a [`SplicePlan`] from a checked Core IR [`Module`].
pub struct EmitContext<'a> {
    pub module: &'a Module,
    pub rt: RuntimeExports,
    pub first_user_func: u32,
    pub first_user_data: u32,
    pub types: Vec<(Vec<ValType>, Vec<ValType>)>,
    pub functions: Vec<SplicedFunction>,
    pub func_wasm_indices: Vec<u32>,
}

impl EmitContext<'_> {
    pub fn intern_type(&mut self, params: Vec<ValType>, results: Vec<ValType>) -> u32 {
        if let Some(pos) = self.types.iter().position(|(p, r)| p == &params && r == &results) {
            return u32::try_from(pos).unwrap_or(u32::MAX);
        }
        let idx = u32::try_from(self.types.len()).unwrap_or(u32::MAX);
        self.types.push((params, results));
        idx
    }

    pub fn push_function(
        &mut self,
        params: Vec<ValType>,
        results: Vec<ValType>,
        body: Function,
        debug_name: String,
        in_table: bool,
    ) -> u32 {
        let added_type_index = self.intern_type(params, results);
        let idx = u32::try_from(self.functions.len()).unwrap_or(u32::MAX);
        self.functions.push(SplicedFunction { added_type_index, body, debug_name: Some(debug_name), in_table });
        idx
    }

    #[must_use]
    pub fn wasm_func_index(&self, id: FuncId) -> u32 {
        self.func_wasm_indices[id.0]
    }

    /// Computes the WASM `(params, results)` signature for a user Core IR [`Func`].
    ///
    /// Calling convention:
    /// - If `ret_ty` is an aggregate (non-scalar, non-ZST), parameter 0 is `sret_ptr: i32` and WASM results is `[]`.
    /// - Otherwise, if `ret_ty` is a scalar with `ValType`, WASM results is `[val_type]`; if ZST, `[]`.
    /// - Each user parameter is passed as its scalar `ValType` (if scalar), `i32` pointer (if aggregate), or omitted
    ///   (if ZST).
    #[must_use]
    pub fn user_func_signature(&self, func: &Func) -> (Vec<ValType>, Vec<ValType>) {
        let mut params = Vec::new();
        let ret_layout = type_layout(&func.ret_ty, &self.module.structs, &self.module.enums);
        let ret_is_sret = !is_wasm_scalar(&func.ret_ty) && ret_layout.size > 0;
        if ret_is_sret {
            params.push(ValType::I32);
        }
        for decl in func.locals.iter().take(func.param_count) {
            if let Some(vt) = scalar_val_type(&decl.ty) {
                params.push(vt);
            } else {
                let lay = type_layout(&decl.ty, &self.module.structs, &self.module.enums);
                if lay.size > 0 {
                    params.push(ValType::I32);
                }
            }
        }
        let results = if ret_is_sret {
            Vec::new()
        } else if let Some(vt) = scalar_val_type(&func.ret_ty) {
            vec![vt]
        } else {
            Vec::new()
        };
        (params, results)
    }
}

/// Emits a checked Core IR [`Module`] onto `template` and returns a validated standalone `.wasm` guest module.
///
/// # Errors
///
/// Returns [`SpliceError`] if splicing or `wasmparser::Validator` fails.
pub fn emit_module(module: &Module, template: &RuntimeTemplate, emit_names: bool) -> Result<Vec<u8>, SpliceError> {
    let mut ctx = EmitContext {
        module,
        rt: *template.exports(),
        first_user_func: template.first_user_func_index(),
        first_user_data: template.first_user_data_index(),
        types: Vec::new(),
        functions: Vec::new(),
        func_wasm_indices: Vec::with_capacity(module.functions.len()),
    };

    for idx in 0..module.functions.len() {
        let wasm_idx = ctx.first_user_func + u32::try_from(idx).unwrap_or(0);
        ctx.func_wasm_indices.push(wasm_idx);
    }

    for func in &module.functions {
        let (params, results) = ctx.user_func_signature(func);
        let body = expr::emit_user_func(&ctx, func);
        ctx.push_function(params, results, body, func.name.clone(), false);
    }

    let mut actors: Vec<SplicedActor> = Vec::with_capacity(module.actors.len());
    for actor_ir in &module.actors {
        let spliced = actor::emit_actor(&mut ctx, actor_ir);
        actors.push(spliced);
    }

    let plan = SplicePlan {
        actors,
        passive_data: module.passive_data.clone(),
        types: ctx.types,
        functions: ctx.functions,
        emit_names,
    };
    template.splice(&plan)
}
