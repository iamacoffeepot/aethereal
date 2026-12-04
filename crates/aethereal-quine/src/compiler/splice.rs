//! Zero-linker WebAssembly section splicer for Quine (ADR-0066).
//!
//! Copies `aethereal-quine-runtime`'s standard WASM sections verbatim (so runtime function indices `0..N` never move
//! and zero runtime instructions are rewritten), appends user-compiled types, functions, indirect-table `Elem`
//! entries, passive `Data` segments (`memory.init` into `quine_rt_alloc`), a synthesized WASM `Start` function that
//! registers each actor, the `"aethereal.declared"` custom section, and an optional WASM `"name"` custom section for
//! debug/test builds.

use aethereal_actor::section;
use aethereal_data::to_bytes;
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use wasm_encoder::{
    CodeSection, ConstExpr, CustomSection, DataCountSection, DataSection, ElementSection, Elements, Encode, Function,
    FunctionSection, Instruction as Ins, Module, RawSection, RefType, SectionId, StartSection, TableSection, TableType,
    TypeSection, ValType,
};
use wasmparser::{ExternalKind, Parser, Payload, TypeRef, Validator};

/// Error produced when parsing the runtime shell or splicing a user module onto it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpliceError {
    /// Failed to parse the embedded runtime WASM binary.
    ParseRuntime(String),
    /// Required runtime section, table invariant, or export was missing from `quine_runtime.wasm`.
    MissingRuntimeItem(String),
    /// Invalid splice plan (e.g. no actors, or out-of-range function/type index).
    InvalidPlan(String),
    /// Failed to encode `"aethereal.declared"` bytes.
    EncodeDeclared(String),
    /// Spliced WASM failed `wasmparser::Validator`.
    InvalidWasm(String),
}

impl fmt::Display for SpliceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ParseRuntime(msg) => write!(f, "failed to parse quine runtime wasm: {msg}"),
            Self::MissingRuntimeItem(msg) => write!(f, "quine runtime wasm missing required item: {msg}"),
            Self::InvalidPlan(msg) => write!(f, "invalid quine splice plan: {msg}"),
            Self::EncodeDeclared(msg) => write!(f, "failed to encode aethereal.declared: {msg}"),
            Self::InvalidWasm(msg) => write!(f, "spliced wasm failed validation: {msg}"),
        }
    }
}

impl Error for SpliceError {}

/// Fixed WASM function indices of exported helpers inside `aethereal-quine-runtime`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuntimeExports {
    pub init_declared: u32,
    pub register_actor: u32,
    pub finalize: u32,
    pub alloc: u32,
    pub dealloc: u32,
    pub log: u32,
    pub reply_raw: u32,
    pub send_raw: u32,
    pub ask_raw: u32,
    pub hold_raw: u32,
    pub answer_raw: u32,
    pub subscribe_raw: u32,
    pub unsubscribe_raw: u32,
    pub watch: u32,
    pub close: u32,
    pub now: u32,
    pub wall_time: u32,
    pub me: u32,
    pub source: u32,
    pub item_context: u32,
    pub resolve: u32,
    pub set_fault: u32,
    pub writer_write_bytes: u32,
    pub reader_read_bytes: u32,
    pub reader_remaining: u32,
    pub old_field: u32,
    pub f32_round: u32,
    pub f64_round: u32,
    pub f32_min: u32,
    pub f32_max: u32,
    pub f64_min: u32,
    pub f64_max: u32,
    pub f32_sin: u32,
    pub f32_cos: u32,
    pub f32_hypot: u32,
    pub f32_exp: u32,
    pub f32_log2: u32,
    pub f32_mul_add: u32,
    pub f64_sin: u32,
    pub f64_cos: u32,
    pub f64_hypot: u32,
    pub f64_exp: u32,
    pub f64_log2: u32,
    pub f64_mul_add: u32,
}

impl RuntimeExports {
    fn from_map(exports: &BTreeMap<String, u32>) -> Result<Self, SpliceError> {
        let req = |name: &str| -> Result<u32, SpliceError> {
            exports.get(name).copied().ok_or_else(|| SpliceError::MissingRuntimeItem(format!("export `{name}`")))
        };

        Ok(Self {
            init_declared: req("quine_rt_init_declared")?,
            register_actor: req("quine_rt_register_actor")?,
            finalize: req("quine_rt_finalize")?,
            alloc: req("quine_rt_alloc")?,
            dealloc: req("quine_rt_dealloc")?,
            log: req("quine_rt_log")?,
            reply_raw: req("quine_rt_reply_raw")?,
            send_raw: req("quine_rt_send_raw")?,
            ask_raw: req("quine_rt_ask_raw")?,
            hold_raw: req("quine_rt_hold_raw")?,
            answer_raw: req("quine_rt_answer_raw")?,
            subscribe_raw: req("quine_rt_subscribe_raw")?,
            unsubscribe_raw: req("quine_rt_unsubscribe_raw")?,
            watch: req("quine_rt_watch")?,
            close: req("quine_rt_close")?,
            now: req("quine_rt_now")?,
            wall_time: req("quine_rt_wall_time")?,
            me: req("quine_rt_me")?,
            source: req("quine_rt_source")?,
            item_context: req("quine_rt_item_context")?,
            resolve: req("quine_rt_resolve")?,
            set_fault: req("quine_rt_set_fault")?,
            writer_write_bytes: req("quine_rt_writer_write_bytes")?,
            reader_read_bytes: req("quine_rt_reader_read_bytes")?,
            reader_remaining: req("quine_rt_reader_remaining")?,
            old_field: req("quine_rt_old_field")?,
            f32_round: req("quine_rt_f32_round")?,
            f64_round: req("quine_rt_f64_round")?,
            f32_min: req("quine_rt_f32_min")?,
            f32_max: req("quine_rt_f32_max")?,
            f64_min: req("quine_rt_f64_min")?,
            f64_max: req("quine_rt_f64_max")?,
            f32_sin: req("quine_rt_f32_sin")?,
            f32_cos: req("quine_rt_f32_cos")?,
            f32_hypot: req("quine_rt_f32_hypot")?,
            f32_exp: req("quine_rt_f32_exp")?,
            f32_log2: req("quine_rt_f32_log2")?,
            f32_mul_add: req("quine_rt_f32_mul_add")?,
            f64_sin: req("quine_rt_f64_sin")?,
            f64_cos: req("quine_rt_f64_cos")?,
            f64_hypot: req("quine_rt_f64_hypot")?,
            f64_exp: req("quine_rt_f64_exp")?,
            f64_log2: req("quine_rt_f64_log2")?,
            f64_mul_add: req("quine_rt_f64_mul_add")?,
        })
    }
}

/// Parsed, reusable template of `quine_runtime.wasm` ready for fast zero-linker splicing.
#[derive(Debug, Clone)]
pub struct RuntimeTemplate {
    raw_sections: BTreeMap<u8, Vec<u8>>,
    tables: Vec<wasmparser::TableType>,
    type_count: u32,
    imported_funcs: u32,
    defined_funcs: u32,
    existing_start: Option<u32>,
    existing_data_count: u32,
    exports: RuntimeExports,
}

/// One user function appended to the spliced module.
#[derive(Debug, Clone)]
pub struct SplicedFunction {
    /// Index into `SplicePlan::types` (0-based relative to the appended types).
    pub added_type_index: u32,
    /// WASM function body.
    pub body: Function,
    /// Optional human-readable name emitted into the WASM `"name"` custom section when `emit_names` is enabled.
    pub debug_name: Option<String>,
    /// Whether to assign a slot in `__indirect_function_table` (table 0) for `call_indirect` hooks.
    pub in_table: bool,
}

/// Declaration and indirect-table hook bindings for one actor in a [`SplicePlan`].
/// Every `Option<u32>` holds a 0-based index into `SplicePlan::functions` (which MUST have `in_table: true`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplicedActor {
    /// Wire actor declaration written into `"aethereal.declared"` and registered at module `start`.
    pub declared: section::Made,
    /// Fixed actor state size in bytes (`0` for unit/zero-sized state).
    pub state_size: u32,
    /// Actor state alignment in bytes (clamped to `>= 1`).
    pub state_align: u32,
    pub begin: Option<u32>,
    pub turn: Option<u32>,
    pub end: Option<u32>,
    pub encode_state: Option<u32>,
    pub decode_state: Option<u32>,
    pub drop_state: Option<u32>,
    pub upgrade: Option<u32>,
    pub take_over: Option<u32>,
}

/// Complete description of user code, data, and actor declarations to splice onto a [`RuntimeTemplate`].
#[derive(Debug, Clone)]
pub struct SplicePlan {
    /// Declared actors and their indirect-table hook bindings.
    pub actors: Vec<SplicedActor>,
    /// User-defined passive data blobs (e.g. UTF-8 string literals) appended after the declared-bytes segment.
    /// Passive segment index of `passive_data[i]` is `template.first_user_data_index() + i`.
    pub passive_data: Vec<Vec<u8>>,
    /// Function signatures `(params, results)` appended to the `Type` section.
    pub types: Vec<(Vec<ValType>, Vec<ValType>)>,
    /// User functions appended to `Function` and `Code` sections.
    /// Absolute WASM function index of `functions[i]` is `template.first_user_func_index() + i`.
    pub functions: Vec<SplicedFunction>,
    /// Whether to emit a WASM `"name"` custom section for user functions (defaults to `cfg!(debug_assertions)`).
    pub emit_names: bool,
}

impl Default for SplicePlan {
    fn default() -> Self {
        Self {
            actors: Vec::new(),
            passive_data: Vec::new(),
            types: Vec::new(),
            functions: Vec::new(),
            emit_names: cfg!(debug_assertions),
        }
    }
}

impl RuntimeTemplate {
    /// Parses a pre-compiled `aethereal-quine-runtime` `.wasm` binary into a reusable [`RuntimeTemplate`].
    ///
    /// # Errors
    ///
    /// Returns [`SpliceError::ParseRuntime`] or [`SpliceError::MissingRuntimeItem`] if the runtime binary is malformed
    /// or missing required sections/exports.
    pub fn parse(runtime_wasm: &[u8]) -> Result<Self, SpliceError> {
        let mut raw_sections: BTreeMap<u8, Vec<u8>> = BTreeMap::new();
        let mut tables: Vec<wasmparser::TableType> = Vec::new();
        let mut type_count = 0u32;
        let mut imported_funcs = 0u32;
        let mut defined_funcs = 0u32;
        let mut func_exports: BTreeMap<String, u32> = BTreeMap::new();
        let mut existing_start: Option<u32> = None;
        let mut existing_data_count = 0u32;

        for payload in Parser::new(0).parse_all(runtime_wasm) {
            let payload = payload.map_err(|err| SpliceError::ParseRuntime(err.to_string()))?;
            match payload {
                Payload::TypeSection(reader) => {
                    type_count = reader.count();
                    raw_sections.insert(SectionId::Type as u8, runtime_wasm[reader.range()].to_vec());
                }
                Payload::ImportSection(reader) => {
                    let range = reader.range();
                    for imp in reader.into_imports() {
                        let imp = imp.map_err(|err| SpliceError::ParseRuntime(err.to_string()))?;
                        if matches!(imp.ty, TypeRef::Func(_)) {
                            imported_funcs += 1;
                        }
                    }
                    raw_sections.insert(SectionId::Import as u8, runtime_wasm[range].to_vec());
                }
                Payload::FunctionSection(reader) => {
                    defined_funcs = reader.count();
                    raw_sections.insert(SectionId::Function as u8, runtime_wasm[reader.range()].to_vec());
                }
                Payload::TableSection(reader) => {
                    for table in reader {
                        let table = table.map_err(|err| SpliceError::ParseRuntime(err.to_string()))?;
                        tables.push(table.ty);
                    }
                }
                Payload::MemorySection(reader) => {
                    raw_sections.insert(SectionId::Memory as u8, runtime_wasm[reader.range()].to_vec());
                }
                Payload::GlobalSection(reader) => {
                    raw_sections.insert(SectionId::Global as u8, runtime_wasm[reader.range()].to_vec());
                }
                Payload::ExportSection(reader) => {
                    let range = reader.range();
                    for exp in reader {
                        let exp = exp.map_err(|err| SpliceError::ParseRuntime(err.to_string()))?;
                        if exp.kind == ExternalKind::Func {
                            func_exports.insert(exp.name.to_owned(), exp.index);
                        }
                    }
                    raw_sections.insert(SectionId::Export as u8, runtime_wasm[range].to_vec());
                }
                Payload::StartSection { func, .. } => {
                    existing_start = Some(func);
                }
                Payload::ElementSection(reader) => {
                    raw_sections.insert(SectionId::Element as u8, runtime_wasm[reader.range()].to_vec());
                }
                Payload::CodeSectionStart { range, .. } => {
                    raw_sections.insert(SectionId::Code as u8, runtime_wasm[range].to_vec());
                }
                Payload::DataSection(reader) => {
                    existing_data_count = reader.count();
                    raw_sections.insert(SectionId::Data as u8, runtime_wasm[reader.range()].to_vec());
                }
                _ => {}
            }
        }

        for required in [SectionId::Type, SectionId::Function, SectionId::Code] {
            if !raw_sections.contains_key(&(required as u8)) {
                return Err(SpliceError::MissingRuntimeItem(format!("section {required:?}")));
            }
        }
        if tables.is_empty() {
            return Err(SpliceError::MissingRuntimeItem(String::from("indirect function table (table 0)")));
        }
        if tables[0].initial < 1 {
            return Err(SpliceError::MissingRuntimeItem(String::from(
                "indirect function table must reserve slot 0 for None hooks",
            )));
        }

        let exports = RuntimeExports::from_map(&func_exports)?;

        Ok(Self {
            raw_sections,
            tables,
            type_count,
            imported_funcs,
            defined_funcs,
            existing_start,
            existing_data_count,
            exports,
        })
    }

    /// Fixed WASM function indices of all runtime exports.
    #[must_use]
    pub const fn exports(&self) -> &RuntimeExports {
        &self.exports
    }

    /// WASM function index that `SplicePlan::functions[0]` will receive.
    #[must_use]
    pub const fn first_user_func_index(&self) -> u32 {
        self.imported_funcs + self.defined_funcs
    }

    /// WASM passive data segment index reserved for the serialized `"aethereal.declared"` bytes.
    #[must_use]
    pub const fn declared_data_index(&self) -> u32 {
        self.existing_data_count
    }

    /// WASM passive data segment index that `SplicePlan::passive_data[0]` will receive.
    #[must_use]
    pub const fn first_user_data_index(&self) -> u32 {
        self.existing_data_count + 1
    }

    /// Splices `plan` onto this runtime template, emitting a standalone `.wasm` guest module.
    ///
    /// # Errors
    ///
    /// Returns [`SpliceError::InvalidPlan`], [`SpliceError::EncodeDeclared`], or [`SpliceError::InvalidWasm`].
    pub fn splice(&self, plan: &SplicePlan) -> Result<Vec<u8>, SpliceError> {
        if plan.actors.is_empty() {
            return Err(SpliceError::InvalidPlan(String::from("at least one actor must be declared")));
        }

        let declared: Vec<section::Made> = plan.actors.iter().map(|actor| actor.declared.clone()).collect();
        let declared_bytes = to_bytes(&declared).map_err(|err| SpliceError::EncodeDeclared(err.to_string()))?;

        let first_user_fn = self.first_user_func_index();
        let added_user_fns = u32::try_from(plan.functions.len())
            .map_err(|_| SpliceError::InvalidPlan(String::from("too many funcs")))?;
        let fn_start = first_user_fn + added_user_fns;

        let added_type_count =
            u32::try_from(plan.types.len()).map_err(|_| SpliceError::InvalidPlan(String::from("too many types")))?;
        let ty_start = self.type_count + added_type_count;
        let mut added_types = TypeSection::new();
        for (params, results) in &plan.types {
            added_types.ty().function(params.iter().copied(), results.iter().copied());
        }
        added_types.ty().function([], []);
        let added_types_bytes = encode_section(&added_types);
        let type_payload = append_vec_section(
            &self.raw_sections[&(SectionId::Type as u8)],
            added_type_count + 1,
            strip_vec_header(&added_types_bytes)?,
        )?;

        let TableSplice { fn_table_slots, table_section, elem_payload } =
            self.build_table_and_elements(plan, first_user_fn, added_type_count)?;

        let mut added_funcs = FunctionSection::new();
        for func in &plan.functions {
            added_funcs.function(self.type_count + func.added_type_index);
        }
        added_funcs.function(ty_start);
        let added_funcs_bytes = encode_section(&added_funcs);
        let func_payload = append_vec_section(
            &self.raw_sections[&(SectionId::Function as u8)],
            added_user_fns + 1,
            strip_vec_header(&added_funcs_bytes)?,
        )?;

        let start_body = self.build_start_function(&declared_bytes, &plan.actors, &fn_table_slots)?;
        let mut added_code = CodeSection::new();
        for func in &plan.functions {
            added_code.function(&func.body);
        }
        added_code.function(&start_body);
        let added_code_bytes = encode_section(&added_code);
        let code_payload = append_vec_section(
            &self.raw_sections[&(SectionId::Code as u8)],
            added_user_fns + 1,
            strip_vec_header(&added_code_bytes)?,
        )?;

        let added_data_count = 1 + u32::try_from(plan.passive_data.len())
            .map_err(|_| SpliceError::InvalidPlan(String::from("too many passive data segments")))?;
        let mut added_data = DataSection::new();
        added_data.passive(declared_bytes.iter().copied());
        for blob in &plan.passive_data {
            added_data.passive(blob.iter().copied());
        }
        let added_data_bytes = encode_section(&added_data);
        let data_payload = if let Some(existing) = self.raw_sections.get(&(SectionId::Data as u8)) {
            append_vec_section(existing, added_data_count, strip_vec_header(&added_data_bytes)?)?
        } else {
            strip_section_len(&added_data_bytes)?.to_vec()
        };

        let name_section = if plan.emit_names {
            build_name_section(first_user_fn, &plan.functions, fn_start)
        } else {
            None
        };
        let wasm = self.assemble_module(
            &type_payload,
            &func_payload,
            &table_section,
            fn_start,
            elem_payload.as_deref(),
            self.existing_data_count + added_data_count,
            &code_payload,
            &data_payload,
            &declared_bytes,
            name_section.as_deref(),
        );
        #[cfg(debug_assertions)]
        validate_wasm(&wasm)?;

        Ok(wasm)
    }

    fn build_table_and_elements(
        &self,
        plan: &SplicePlan,
        first_user_fn: u32,
        added_type_count: u32,
    ) -> Result<TableSplice, SpliceError> {
        let table0_initial = u32::try_from(self.tables[0].initial)
            .map_err(|_| SpliceError::InvalidPlan(String::from("table 0 initial exceeds u32")))?;
        let mut fn_table_slots: Vec<Option<u32>> = Vec::with_capacity(plan.functions.len());
        let mut table_funcs: Vec<u32> = Vec::new();
        for (idx, func) in plan.functions.iter().enumerate() {
            if func.added_type_index >= added_type_count {
                return Err(SpliceError::InvalidPlan(format!(
                    "function {idx} references out-of-range added type {}",
                    func.added_type_index,
                )));
            }
            if func.in_table {
                let slot = table0_initial
                    + u32::try_from(table_funcs.len())
                        .map_err(|_| SpliceError::InvalidPlan(String::from("too many table slots")))?;
                let abs_fn = first_user_fn
                    + u32::try_from(idx).map_err(|_| SpliceError::InvalidPlan(String::from("too many funcs")))?;
                table_funcs.push(abs_fn);
                fn_table_slots.push(Some(slot));
            } else {
                fn_table_slots.push(None);
            }
        }
        let added_slots = u64::try_from(table_funcs.len())
            .map_err(|_| SpliceError::InvalidPlan(String::from("too many table slots")))?;

        let mut table_section = TableSection::new();
        for (i, table) in self.tables.iter().enumerate() {
            let min = if i == 0 {
                table.initial + added_slots
            } else {
                table.initial
            };
            let max = if i == 0 {
                table.maximum.map(|m| m + added_slots)
            } else {
                table.maximum
            };
            table_section.table(TableType {
                element_type: RefType::FUNCREF,
                table64: table.table64,
                minimum: min,
                maximum: max,
                shared: table.shared,
            });
        }

        let elem_payload = if table_funcs.is_empty() {
            self.raw_sections.get(&(SectionId::Element as u8)).cloned()
        } else {
            let mut added_elem = ElementSection::new();
            added_elem.active(
                Some(0),
                &ConstExpr::i32_const(table0_initial.cast_signed()),
                Elements::Functions(Cow::Borrowed(&table_funcs)),
            );
            let added_elem_bytes = encode_section(&added_elem);
            let payload = if let Some(existing) = self.raw_sections.get(&(SectionId::Element as u8)) {
                append_vec_section(existing, 1, strip_vec_header(&added_elem_bytes)?)?
            } else {
                strip_section_len(&added_elem_bytes)?.to_vec()
            };
            Some(payload)
        };

        Ok(TableSplice { fn_table_slots, table_section, elem_payload })
    }

    #[allow(clippy::too_many_arguments, reason = "assembles canonical WASM sections in spec order")]
    fn assemble_module(
        &self,
        type_payload: &[u8],
        func_payload: &[u8],
        table_section: &TableSection,
        fn_start: u32,
        elem_payload: Option<&[u8]>,
        data_count: u32,
        code_payload: &[u8],
        data_payload: &[u8],
        declared_bytes: &[u8],
        name_section: Option<&[u8]>,
    ) -> Vec<u8> {
        let mut module = Module::new();
        module.section(&RawSection { id: SectionId::Type as u8, data: type_payload });
        if let Some(data) = self.raw_sections.get(&(SectionId::Import as u8)) {
            module.section(&RawSection { id: SectionId::Import as u8, data });
        }
        module.section(&RawSection { id: SectionId::Function as u8, data: func_payload });
        module.section(table_section);
        if let Some(data) = self.raw_sections.get(&(SectionId::Memory as u8)) {
            module.section(&RawSection { id: SectionId::Memory as u8, data });
        }
        if let Some(data) = self.raw_sections.get(&(SectionId::Global as u8)) {
            module.section(&RawSection { id: SectionId::Global as u8, data });
        }
        if let Some(data) = self.raw_sections.get(&(SectionId::Export as u8)) {
            module.section(&RawSection { id: SectionId::Export as u8, data });
        }
        module.section(&StartSection { function_index: fn_start });
        if let Some(data) = elem_payload {
            module.section(&RawSection { id: SectionId::Element as u8, data });
        }
        module.section(&DataCountSection { count: data_count });
        module.section(&RawSection { id: SectionId::Code as u8, data: code_payload });
        module.section(&RawSection { id: SectionId::Data as u8, data: data_payload });
        module.section(&CustomSection { name: Cow::Borrowed(section::NAME), data: Cow::Borrowed(declared_bytes) });
        if let Some(name_data) = name_section {
            module.section(&CustomSection { name: Cow::Borrowed("name"), data: Cow::Borrowed(name_data) });
        }

        module.finish()
    }

    fn build_start_function(
        &self,
        declared_bytes: &[u8],
        actors: &[SplicedActor],
        fn_table_slots: &[Option<u32>],
    ) -> Result<Function, SpliceError> {
        let decl_len = u32::try_from(declared_bytes.len())
            .map_err(|_| SpliceError::InvalidPlan(String::from("aethereal.declared exceeds u32")))?;

        let mut f = Function::new([(1, ValType::I32)]);
        if let Some(old_start) = self.existing_start {
            f.instruction(&Ins::Call(old_start));
        }

        f.instruction(&Ins::I32Const(decl_len.cast_signed()));
        f.instruction(&Ins::I32Const(1));
        f.instruction(&Ins::Call(self.exports.alloc));
        f.instruction(&Ins::LocalSet(0));
        f.instruction(&Ins::LocalGet(0));
        f.instruction(&Ins::I32Const(0));
        f.instruction(&Ins::I32Const(decl_len.cast_signed()));
        f.instruction(&Ins::MemoryInit { mem: 0, data_index: self.declared_data_index() });
        f.instruction(&Ins::LocalGet(0));
        f.instruction(&Ins::I32Const(decl_len.cast_signed()));
        f.instruction(&Ins::Call(self.exports.init_declared));
        f.instruction(&Ins::LocalGet(0));
        f.instruction(&Ins::I32Const(decl_len.cast_signed()));
        f.instruction(&Ins::I32Const(1));
        f.instruction(&Ins::Call(self.exports.dealloc));
        f.instruction(&Ins::DataDrop(self.declared_data_index()));

        let resolve_slot = |opt: Option<u32>, label: &str| -> Result<i32, SpliceError> {
            let Some(fn_idx) = opt else {
                return Ok(0);
            };
            let slot = fn_table_slots.get(fn_idx as usize).copied().flatten().ok_or_else(|| {
                SpliceError::InvalidPlan(format!(
                    "actor hook `{label}` references function {fn_idx} without `in_table: true`"
                ))
            })?;
            Ok(slot.cast_signed())
        };

        for (idx, actor) in actors.iter().enumerate() {
            let actor_idx =
                u32::try_from(idx).map_err(|_| SpliceError::InvalidPlan(String::from("too many actors")))?;
            f.instruction(&Ins::I32Const(actor_idx.cast_signed()));
            f.instruction(&Ins::I32Const(actor.state_size.cast_signed()));
            f.instruction(&Ins::I32Const(actor.state_align.max(1).cast_signed()));
            f.instruction(&Ins::I32Const(resolve_slot(actor.begin, "begin")?));
            f.instruction(&Ins::I32Const(resolve_slot(actor.turn, "turn")?));
            f.instruction(&Ins::I32Const(resolve_slot(actor.end, "end")?));
            f.instruction(&Ins::I32Const(resolve_slot(actor.encode_state, "encode_state")?));
            f.instruction(&Ins::I32Const(resolve_slot(actor.decode_state, "decode_state")?));
            f.instruction(&Ins::I32Const(resolve_slot(actor.drop_state, "drop_state")?));
            f.instruction(&Ins::I32Const(resolve_slot(actor.upgrade, "upgrade")?));
            f.instruction(&Ins::I32Const(resolve_slot(actor.take_over, "take_over")?));
            f.instruction(&Ins::Call(self.exports.register_actor));
        }

        f.instruction(&Ins::Call(self.exports.finalize));
        f.instruction(&Ins::End);

        Ok(f)
    }
}

struct TableSplice {
    fn_table_slots: Vec<Option<u32>>,
    table_section: TableSection,
    elem_payload: Option<Vec<u8>>,
}

/// Validates a WebAssembly binary using `wasmparser::Validator`.
///
/// # Errors
///
/// Returns [`SpliceError::InvalidWasm`] if validation fails.
pub fn validate_wasm(wasm: &[u8]) -> Result<(), SpliceError> {
    Validator::new().validate_all(wasm).map(|_| ()).map_err(|err| SpliceError::InvalidWasm(err.to_string()))
}

fn encode_section<S: Encode>(section: &S) -> Vec<u8> {
    let mut buf = Vec::new();
    section.encode(&mut buf);
    buf
}

fn read_uleb(bytes: &[u8]) -> Result<(u32, usize), SpliceError> {
    let mut val = 0u32;
    let mut shift = 0u32;
    for (i, &byte) in bytes.iter().enumerate() {
        val |= u32::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok((val, i + 1));
        }
        shift += 7;
        if shift >= 35 {
            return Err(SpliceError::ParseRuntime(String::from("overflowing uleb128 in wasm section")));
        }
    }
    Err(SpliceError::ParseRuntime(String::from("truncated uleb128 in wasm section")))
}

fn encode_uleb(mut val: u32, out: &mut Vec<u8>) {
    loop {
        let mut byte = (val & 0x7f) as u8;
        val >>= 7;
        if val != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if val == 0 {
            break;
        }
    }
}

fn strip_section_len(section_bytes: &[u8]) -> Result<&[u8], SpliceError> {
    let (_, len_sz) = read_uleb(section_bytes)?;
    Ok(&section_bytes[len_sz..])
}

fn strip_vec_header(section_bytes: &[u8]) -> Result<&[u8], SpliceError> {
    let (_, len_sz) = read_uleb(section_bytes)?;
    let (_, cnt_sz) = read_uleb(&section_bytes[len_sz..])?;
    Ok(&section_bytes[len_sz + cnt_sz..])
}

fn append_vec_section(raw_existing: &[u8], added_count: u32, added_bytes: &[u8]) -> Result<Vec<u8>, SpliceError> {
    let (old_count, head_len) = read_uleb(raw_existing)?;
    let mut out = Vec::with_capacity(raw_existing.len() + added_bytes.len() + 5);
    encode_uleb(old_count + added_count, &mut out);
    out.extend_from_slice(&raw_existing[head_len..]);
    out.extend_from_slice(added_bytes);
    Ok(out)
}

/// Builds a WASM `"name"` custom section payload (subsection id `1`: function names) for spliced user functions.
fn build_name_section(first_user_fn: u32, functions: &[SplicedFunction], fn_start: u32) -> Option<Vec<u8>> {
    let mut entries: Vec<(u32, &str)> = Vec::new();
    for (idx, func) in functions.iter().enumerate() {
        if let Some(name) = &func.debug_name
            && let Ok(offset) = u32::try_from(idx)
        {
            entries.push((first_user_fn + offset, name.as_str()));
        }
    }
    if entries.is_empty() {
        return None;
    }
    entries.push((fn_start, "quine::start"));

    let mut sub = Vec::new();
    encode_uleb(u32::try_from(entries.len()).ok()?, &mut sub);
    for (fn_idx, name) in entries {
        encode_uleb(fn_idx, &mut sub);
        encode_uleb(u32::try_from(name.len()).ok()?, &mut sub);
        sub.extend_from_slice(name.as_bytes());
    }

    let mut payload = Vec::with_capacity(sub.len() + 6);
    payload.push(1);
    encode_uleb(u32::try_from(sub.len()).ok()?, &mut payload);
    payload.extend_from_slice(&sub);
    Some(payload)
}
