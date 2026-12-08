//! Authoring a session in Rust, checked by the compiler (ADR-0069, §4): a [`SessionBuilder`] declares typed slots and
//! offers typed programs, each binding named by [`field!`](crate::field), and compiles down to the plain
//! [`SessionOpened`], [`ToolOffer`], and [`SlotDecl`] a session is opened with. It is typed by the session's driver, so
//! a provider's settings are set only on a session a provider drives, and an external agent's only on one it drives.
//!
//! A [`Slot<K>`] remembers the kind it holds, and a [`FieldRef<Owner, T>`] the struct it is a field of and the field's
//! Rust type, so binding a field of another program, a field that is not a reference, or a slot of another kind does
//! not compile. What the types cannot see, a name declared twice or an output bound twice, is refused as a
//! [`BuilderError`]. A session built here is still checked against its programs' manifests before its first turn, as
//! every session is, since its bundles are what run.

use crate::contract::settings::{CachePolicy, ProviderEndpoint, SamplingConfig, ThinkingConfig, ToolChoice};
use crate::{
    AcpDriver, AgentProfileName, FieldName, IdError, OutputBinding, ProgramDriver, SessionDriver, SessionId,
    SessionOpened, SlotDecl, SlotName, ToolName, ToolOffer,
};
use aethereal_bloomery_effects::https::HttpsAuth;
use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_bloomery_program::{Program, ProgramRef};
use aethereal_data::{Json, Kind, KindId, Str};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::error::Error;
use core::fmt;
use core::marker::PhantomData;

/// The most tokens a turn may write, unless the session says otherwise.
const DEFAULT_MAX_TOKENS: u32 = 4096;
/// The most turns a prompt may take, unless the session says otherwise.
const DEFAULT_MAX_TURNS_PER_PROMPT: u32 = 16;
/// The most bytes of a tool's result the model is shown, unless the session says otherwise.
const DEFAULT_MAX_TOOL_RESULT_BYTES: u32 = 16 * 1024;

/// A field of the struct `Owner`, whose Rust type is `T`, by its name: what [`field!`](crate::field) makes.
///
/// It is made from a function projecting an `Owner` to the field, which is never called: that it compiles proves the
/// field is there and of type `T`.
pub struct FieldRef<Owner, T> {
    name: &'static str,
    projects: PhantomData<fn(&Owner) -> &T>,
}

impl<Owner, T> FieldRef<Owner, T> {
    /// The field `name`, proven a field of `Owner` of type `T` by `_check`, which projects one to it.
    #[must_use]
    pub const fn from_projector(name: &'static str, _check: fn(&Owner) -> &T) -> Self {
        Self { name, projects: PhantomData }
    }

    /// The field's name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        self.name
    }
}

impl<Owner, T> Clone for FieldRef<Owner, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<Owner, T> Copy for FieldRef<Owner, T> {}

impl<Owner, T> fmt::Debug for FieldRef<Owner, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("FieldRef").field(&self.name).finish()
    }
}

/// The field `$field` of the struct `$owner`, written `field!($owner::$field)` with the struct named by its path, as a
/// [`FieldRef`] typed by both: it does not compile when `$owner` has no such field, and its type is the field's own.
///
/// ```rust
/// use aethereal_data::{Plain, Str};
/// use aethereal_bloomery_journal::{Blob, Ref};
/// use aethereal_bloomery_llm::{FieldRef, field};
///
/// #[derive(Plain)]
/// #[kind(name = "example.field.input")]
/// struct Input {
///     notes: Ref<Blob>,
///     title: Str,
/// }
///
/// let notes: FieldRef<Input, Ref<Blob>> = field!(Input::notes);
/// assert_eq!(notes.name(), "notes");
/// ```
///
/// A field the struct does not have does not compile.
///
/// ```compile_fail
/// use aethereal_data::Plain;
/// use aethereal_bloomery_journal::{Blob, Ref};
/// use aethereal_bloomery_llm::field;
///
/// #[derive(Plain)]
/// #[kind(name = "example.field.input")]
/// struct Input {
///     notes: Ref<Blob>,
/// }
///
/// let missing = field!(Input::nodes);
/// ```
#[macro_export]
macro_rules! field {
    ($first:ident $(:: $rest:ident)+) => {
        $crate::field!(@split [$first] $($rest)+)
    };
    (@split [$($owner:tt)+] $field:ident) => {
        $crate::FieldRef::from_projector(stringify!($field), |owner: &$($owner)+| &owner.$field)
    };
    (@split [$($owner:tt)+] $next:ident $($rest:ident)+) => {
        $crate::field!(@split [$($owner)+ :: $next] $($rest)+)
    };
}

/// A session slot holding an artifact of kind `K`, as its [`SessionBuilder`] declared it.
pub struct Slot<K> {
    name: SlotName,
    holds: PhantomData<fn() -> K>,
}

impl<K> Slot<K> {
    /// The slot's name.
    #[must_use]
    pub const fn name(&self) -> &SlotName {
        &self.name
    }
}

impl<K> Clone for Slot<K> {
    fn clone(&self) -> Self {
        Self { name: self.name.clone(), holds: PhantomData }
    }
}

impl<K> fmt::Debug for Slot<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Slot").field(&self.name).finish()
    }
}

/// Why a session is not built as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BuilderError {
    /// Two slots share a name.
    RepeatedSlot {
        /// The name.
        slot: SlotName,
    },
    /// Two tools share a name.
    RepeatedTool {
        /// The name.
        tool: ToolName,
    },
    /// A slot is not this session's, or this session declares it of another kind.
    ForeignSlot {
        /// The tool binding it.
        tool: ToolName,
        /// The slot.
        slot: SlotName,
    },
    /// A field's name is not a field name.
    FieldName {
        /// The tool binding it.
        tool: ToolName,
        /// Why.
        error: IdError,
    },
    /// An input field is bound twice.
    RepeatedInput {
        /// The tool.
        tool: ToolName,
        /// The field.
        field: FieldName,
    },
    /// The result is bound twice: the same field twice, two fields to one slot, or the result whole beside another
    /// binding of it.
    RepeatedOutput {
        /// The tool.
        tool: ToolName,
    },
}

impl fmt::Display for BuilderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RepeatedSlot { slot } => write!(f, "the session declares slot {slot} twice"),
            Self::RepeatedTool { tool } => write!(f, "the session offers tool {tool} twice"),
            Self::ForeignSlot { tool, slot } => {
                write!(f, "tool {tool} binds slot {slot}, which this session does not declare of that kind")
            }
            Self::FieldName { tool, error } => write!(f, "tool {tool} binds a field whose name is refused: {error}"),
            Self::RepeatedInput { tool, field } => write!(f, "tool {tool} binds input field {field} twice"),
            Self::RepeatedOutput { tool } => write!(f, "tool {tool} binds its result twice"),
        }
    }
}

impl Error for BuilderError {}

/// A session as Rust code writes it: its driver `D` and system prompt, its typed slots, and its typed tool offers,
/// built into the [`SessionOpened`] that opens it. A session a provider program drives is begun with
/// [`SessionBuilder::new`], one an external agent drives with [`SessionBuilder::acp`]; the slots and offers of both
/// are written alike.
///
/// ```rust
/// use aethereal_data::{Plain, Str, text};
/// use aethereal_bloomery_journal::{Batch, Blob, Ref};
/// use aethereal_bloomery_llm::{OutputBinding, SessionBuilder, SessionId, SlotName, ToolName, field};
/// use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, ProgramRef, Pure};
///
/// #[derive(Plain)]
/// #[kind(name = "example.builder.append_input")]
/// struct AppendInput {
///     notes: Ref<Blob>,
///     line: Str,
/// }
///
/// #[derive(Plain)]
/// #[kind(name = "example.builder.appended")]
/// struct Appended {
///     notes: Ref<Blob>,
///     lines: u32,
/// }
///
/// #[derive(Default)]
/// struct Append;
///
/// impl Program for Append {
///     const NAME: ProgramName = ProgramName::new("append");
///
///     type Mode = Pure;
///     type Input = AppendInput;
///     type Result = Appended;
///
///     async fn run(&self, input: &AppendInput, env: &mut Env) -> Result<Appended, FaultError> {
///         let mut notes = env.read(input.notes).await?.0;
///         notes.extend_from_slice(input.line.as_bytes());
///         Ok(Appended { notes: env.stage(&Blob(notes))?, lines: 1 })
///     }
/// }
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let mut batch = Batch::new();
/// let bundle = batch.stage(&Blob(b"bundle".to_vec()))?;
/// let notes = batch.stage(&Blob(b"".to_vec()))?;
/// let provider = ProgramRef { bundle, name: ProgramName::new("provider") };
///
/// let mut session = SessionBuilder::new(
///     SessionId::parse("notes")?,
///     provider,
///     text!("model"),
///     text!("You keep notes."),
/// );
/// let slot = session.slot(SlotName::parse("notes")?, notes)?;
/// session
///     .offer::<Append>(ToolName::parse("append")?, bundle)?
///     .bind_input(field!(AppendInput::notes), &slot)?
///     .bind_output(field!(Appended::notes), &slot)?;
/// let opened = session.build();
///
/// let offer = &opened.tools[0];
/// assert_eq!(offer.input_bindings.get("notes"), Some(slot.name()));
/// assert!(matches!(&offer.output_binding, Some(OutputBinding::Fields(fields)) if fields.len() == 1));
/// # Ok(())
/// # }
/// ```
///
/// A field of another struct than the program's input does not compile.
///
/// ```compile_fail
/// # use aethereal_data::{Plain, Str};
/// # use aethereal_bloomery_journal::{Batch, Blob, Ref};
/// # use aethereal_bloomery_llm::{SessionBuilder, SessionId, SlotName, ToolName, field};
/// # use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, ProgramRef, Pure};
/// # #[derive(Plain)]
/// # #[kind(name = "example.builder.append_input")]
/// # struct AppendInput { notes: Ref<Blob>, line: Str }
/// # #[derive(Plain)]
/// # #[kind(name = "example.builder.appended")]
/// # struct Appended { notes: Ref<Blob>, lines: u32 }
/// # #[derive(Default)]
/// # struct Append;
/// # impl Program for Append {
/// #     const NAME: ProgramName = ProgramName::new("append");
/// #     type Mode = Pure;
/// #     type Input = AppendInput;
/// #     type Result = Appended;
/// #     async fn run(&self, _: &AppendInput, _: &mut Env) -> Result<Appended, FaultError> { todo!() }
/// # }
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let bundle = Batch::new().stage(&Blob(b"bundle".to_vec()))?;
/// # let provider = ProgramRef { bundle, name: ProgramName::new("provider") };
/// # let mut session = SessionBuilder::new(SessionId::parse("s")?, provider, Str::empty(), Str::empty());
/// let slot = session.slot(SlotName::parse("notes")?, bundle)?;
/// // `Appended::notes` is a field of the result, not of the input.
/// session.offer::<Append>(ToolName::parse("append")?, bundle)?.bind_input(field!(Appended::notes), &slot)?;
/// # Ok(())
/// # }
/// ```
///
/// A field that is not a reference does not compile.
///
/// ```compile_fail
/// # use aethereal_data::{Plain, Str};
/// # use aethereal_bloomery_journal::{Batch, Blob, Ref};
/// # use aethereal_bloomery_llm::{SessionBuilder, SessionId, SlotName, ToolName, field};
/// # use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, ProgramRef, Pure};
/// # #[derive(Plain)]
/// # #[kind(name = "example.builder.append_input")]
/// # struct AppendInput { notes: Ref<Blob>, line: Str }
/// # #[derive(Plain)]
/// # #[kind(name = "example.builder.appended")]
/// # struct Appended { notes: Ref<Blob>, lines: u32 }
/// # #[derive(Default)]
/// # struct Append;
/// # impl Program for Append {
/// #     const NAME: ProgramName = ProgramName::new("append");
/// #     type Mode = Pure;
/// #     type Input = AppendInput;
/// #     type Result = Appended;
/// #     async fn run(&self, _: &AppendInput, _: &mut Env) -> Result<Appended, FaultError> { todo!() }
/// # }
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let bundle = Batch::new().stage(&Blob(b"bundle".to_vec()))?;
/// # let provider = ProgramRef { bundle, name: ProgramName::new("provider") };
/// # let mut session = SessionBuilder::new(SessionId::parse("s")?, provider, Str::empty(), Str::empty());
/// let slot = session.slot(SlotName::parse("notes")?, bundle)?;
/// // `line` is text the model writes, not a reference a slot fills.
/// session.offer::<Append>(ToolName::parse("append")?, bundle)?.bind_input(field!(AppendInput::line), &slot)?;
/// # Ok(())
/// # }
/// ```
///
/// A slot of another kind than the field's reference does not compile.
///
/// ```compile_fail
/// # use aethereal_data::{Plain, Str};
/// # use aethereal_bloomery_journal::{Batch, Blob, Ref};
/// # use aethereal_bloomery_llm::{SessionBuilder, SessionId, SlotName, ToolName, field};
/// # use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, ProgramRef, Pure};
/// #[derive(Plain)]
/// #[kind(name = "example.builder.folder")]
/// struct Folder { notes: Vec<Ref<Blob>> }
///
/// #[derive(Plain)]
/// #[kind(name = "example.builder.file_input")]
/// struct FileInput { folder: Ref<Folder>, name: Str }
/// # #[derive(Default)]
/// # struct File;
/// # impl Program for File {
/// #     const NAME: ProgramName = ProgramName::new("file");
/// #     type Mode = Pure;
/// #     type Input = FileInput;
/// #     type Result = Folder;
/// #     async fn run(&self, _: &FileInput, _: &mut Env) -> Result<Folder, FaultError> { todo!() }
/// # }
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let bundle = Batch::new().stage(&Blob(b"bundle".to_vec()))?;
/// # let provider = ProgramRef { bundle, name: ProgramName::new("provider") };
/// # let mut session = SessionBuilder::new(SessionId::parse("s")?, provider, Str::empty(), Str::empty());
/// let blobs = session.slot(SlotName::parse("blobs")?, bundle)?;
/// // A `Slot<Blob>` into a `Ref<Folder>` field.
/// session.offer::<File>(ToolName::parse("file")?, bundle)?.bind_input(field!(FileInput::folder), &blobs)?;
/// # Ok(())
/// # }
/// ```
///
/// A session an external agent drives is written the same way, from [`SessionBuilder::acp`]: its slots and offers are
/// declared and bound as above, and it takes the agent's settings in place of a provider's.
///
/// ```rust
/// use aethereal_data::text;
/// use aethereal_bloomery_llm::{AgentProfileName, SessionBuilder, SessionDriver, SessionId};
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let mut session = SessionBuilder::acp(
///     SessionId::parse("review")?,
///     AgentProfileName::parse("claude")?,
///     text!("You review changes."),
/// );
/// session.model(text!("opus")).mode(text!("plan")).max_tool_result_bytes(4096);
/// let opened = session.build();
///
/// let SessionDriver::Acp(driver) = &opened.driver else {
///     panic!("an external agent drives the session");
/// };
/// assert_eq!(driver.agent.as_str(), "claude");
/// assert_eq!(driver.mode.as_deref(), Some("plan"));
/// assert_eq!(opened.max_tool_result_bytes, 4096);
/// # Ok(())
/// # }
/// ```
///
/// A provider's settings do not compile on a session an external agent drives.
///
/// ```compile_fail
/// # use aethereal_data::Str;
/// # use aethereal_bloomery_llm::{AgentProfileName, SessionBuilder, SessionId};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let mut session = SessionBuilder::acp(SessionId::parse("s")?, AgentProfileName::parse("claude")?, Str::empty());
/// // The agent keeps its own loop: no turn of it is asked for with a token limit.
/// session.max_tokens(1024);
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone)]
pub struct SessionBuilder<D = ProgramDriver> {
    session: SessionId,
    driver: D,
    system: Str,
    tools: Vec<ToolOffer>,
    slots: BTreeMap<SlotName, SlotDecl>,
    max_tool_result_bytes: u32,
}

impl SessionBuilder<ProgramDriver> {
    /// A session `session` of `model` through `provider`, prompted by `system`, with no slots or tools, and the
    /// defaults: 4096 tokens a turn, 16 turns a prompt, 16384 bytes of a tool's result shown, no reasoning, the
    /// provider's default cache, its default sampling, the model's choice of tools, no output schema, and the
    /// provider's own endpoint, credentials, and options.
    #[must_use]
    pub const fn new(session: SessionId, provider: ProgramRef, model: Str, system: Str) -> Self {
        let driver = ProgramDriver {
            provider,
            model,
            max_tokens: DEFAULT_MAX_TOKENS,
            max_turns_per_prompt: DEFAULT_MAX_TURNS_PER_PROMPT,
            thinking: ThinkingConfig::Off,
            cache_policy: CachePolicy::ProviderDefault,
            sampling: SamplingConfig { temperature_millis: None, top_p_millis: None, stop_sequences: Vec::new() },
            tool_choice: ToolChoice::Auto,
            output_schema: None,
            endpoint: None,
            auth: None,
            provider_options: None,
        };

        Self::driven(session, driver, system)
    }

    /// Sets the most tokens the model may write in one turn.
    pub const fn max_tokens(&mut self, max_tokens: u32) -> &mut Self {
        self.driver.max_tokens = max_tokens;
        self
    }

    /// Sets the most turns one prompt may take.
    pub const fn max_turns_per_prompt(&mut self, max_turns_per_prompt: u32) -> &mut Self {
        self.driver.max_turns_per_prompt = max_turns_per_prompt;
        self
    }

    /// Sets how the model reasons.
    pub const fn thinking(&mut self, thinking: ThinkingConfig) -> &mut Self {
        self.driver.thinking = thinking;
        self
    }

    /// Sets how long the provider is asked to keep the prompt's prefix cached.
    pub const fn cache_policy(&mut self, cache_policy: CachePolicy) -> &mut Self {
        self.driver.cache_policy = cache_policy;
        self
    }

    /// Sets the sampling parameters.
    pub fn sampling(&mut self, sampling: SamplingConfig) -> &mut Self {
        self.driver.sampling = sampling;
        self
    }

    /// Sets whether and which tools the model must call.
    pub fn tool_choice(&mut self, tool_choice: ToolChoice) -> &mut Self {
        self.driver.tool_choice = tool_choice;
        self
    }

    /// Sets the JSON Schema the model's final answer is held to.
    pub fn output_schema(&mut self, output_schema: Json) -> &mut Self {
        self.driver.output_schema = Some(output_schema);
        self
    }

    /// Sets the endpoint overriding the provider's own.
    pub fn endpoint(&mut self, endpoint: ProviderEndpoint) -> &mut Self {
        self.driver.endpoint = Some(endpoint);
        self
    }

    /// Sets the secret the provider's requests are sent with, by name.
    pub fn auth(&mut self, auth: HttpsAuth) -> &mut Self {
        self.driver.auth = Some(auth);
        self
    }

    /// Sets options of the provider's own.
    pub fn provider_options(&mut self, provider_options: Json) -> &mut Self {
        self.driver.provider_options = Some(provider_options);
        self
    }
}

impl SessionBuilder<AcpDriver> {
    /// A session `session` the external agent of the profile `agent` drives, prompted by `system`, with no slots or
    /// tools, and the defaults: 16384 bytes of a tool's result shown, and the agent's own model and mode in a new
    /// session of its own.
    #[must_use]
    pub const fn acp(session: SessionId, agent: AgentProfileName, system: Str) -> Self {
        let driver = AcpDriver { agent, model: None, mode: None, external_session_id: None };

        Self::driven(session, driver, system)
    }

    /// Sets the model the agent is asked to use.
    pub fn model(&mut self, model: Str) -> &mut Self {
        self.driver.model = Some(model);
        self
    }

    /// Sets the mode the agent is asked to work in.
    pub fn mode(&mut self, mode: Str) -> &mut Self {
        self.driver.mode = Some(mode);
        self
    }

    /// Resumes the agent's own session `external_session_id` rather than starting one.
    pub fn resume(&mut self, external_session_id: Str) -> &mut Self {
        self.driver.external_session_id = Some(external_session_id);
        self
    }
}

impl<D> SessionBuilder<D> {
    /// A session `session` driven by `driver`, prompted by `system`, with no slots or tools, and the default bytes of
    /// a tool's result shown.
    const fn driven(session: SessionId, driver: D, system: Str) -> Self {
        Self {
            session,
            driver,
            system,
            tools: Vec::new(),
            slots: BTreeMap::new(),
            max_tool_result_bytes: DEFAULT_MAX_TOOL_RESULT_BYTES,
        }
    }

    /// Sets the most bytes of a tool's result the model is shown.
    pub const fn max_tool_result_bytes(&mut self, max_tool_result_bytes: u32) -> &mut Self {
        self.max_tool_result_bytes = max_tool_result_bytes;
        self
    }

    /// Declares the slot `name`, holding `initial` from the session's opening.
    ///
    /// # Errors
    ///
    /// [`BuilderError::RepeatedSlot`] when the session already declares a slot of the name.
    pub fn slot<K: Kind>(&mut self, name: SlotName, initial: Ref<K>) -> Result<Slot<K>, BuilderError> {
        self.declare(name, SlotDecl::Filled(initial.erase()))
    }

    /// Declares the slot `name`, empty until a tool's result fills it with an artifact of kind `K`.
    ///
    /// # Errors
    ///
    /// [`BuilderError::RepeatedSlot`] when the session already declares a slot of the name.
    pub fn empty_slot<K: Kind>(&mut self, name: SlotName) -> Result<Slot<K>, BuilderError> {
        self.declare(name, SlotDecl::Empty { kind_key: K::KEY, kind_id: KindId::of::<K>() })
    }

    /// Offers the program `P` of `bundle` to the model as the tool `tool_name`, its fields bound to slots through the
    /// [`OfferBuilder`] answered.
    ///
    /// # Errors
    ///
    /// [`BuilderError::RepeatedTool`] when the session already offers a tool of the name.
    pub fn offer<P: Program>(
        &mut self,
        tool_name: ToolName,
        bundle: Ref<Blob>,
    ) -> Result<OfferBuilder<'_, P>, BuilderError> {
        if self.tools.iter().any(|offer| offer.tool_name == tool_name) {
            return Err(BuilderError::RepeatedTool { tool: tool_name });
        }

        let offer = self.tools.push_mut(ToolOffer {
            tool_name,
            description: None,
            program: ProgramRef::of::<P>(bundle),
            input_bindings: BTreeMap::new(),
            output_binding: None,
        });

        Ok(OfferBuilder { offer, slots: &self.slots, program: PhantomData })
    }

    /// The session's opening, as built.
    #[must_use]
    pub fn build(self) -> SessionOpened
    where
        D: Into<SessionDriver>,
    {
        SessionOpened {
            session: self.session,
            driver: self.driver.into(),
            system: self.system,
            tools: self.tools,
            slots: self.slots,
            max_tool_result_bytes: self.max_tool_result_bytes,
        }
    }

    /// Declares the slot `name` as `decl`, refusing a name declared already.
    fn declare<K>(&mut self, name: SlotName, decl: SlotDecl) -> Result<Slot<K>, BuilderError> {
        if self.slots.contains_key(&name) {
            return Err(BuilderError::RepeatedSlot { slot: name });
        }
        self.slots.insert(name.clone(), decl);

        Ok(Slot { name, holds: PhantomData })
    }
}

/// One tool offer of a [`SessionBuilder`]: the program `P`, its input's reference fields bound to slots of their
/// kinds, and its result, or its result's reference fields, bound to slots of theirs.
pub struct OfferBuilder<'a, P: Program> {
    offer: &'a mut ToolOffer,
    slots: &'a BTreeMap<SlotName, SlotDecl>,
    program: PhantomData<fn() -> P>,
}

impl<P: Program> OfferBuilder<'_, P> {
    /// Tells the model `description` of the tool, in place of the program's own.
    pub fn description(&mut self, description: Str) -> &mut Self {
        self.offer.description = Some(description);
        self
    }

    /// Fills the input field `field` from `slot`, hidden from the model.
    ///
    /// # Errors
    ///
    /// The field is bound already, or the slot is not this session's of kind `K`.
    pub fn bind_input<K: Kind>(
        &mut self,
        field: FieldRef<P::Input, Ref<K>>,
        slot: &Slot<K>,
    ) -> Result<&mut Self, BuilderError> {
        let slot = self.declared(slot)?;
        let field = self.field_name(field.name())?;
        if self.offer.input_bindings.contains_key(&field) {
            return Err(BuilderError::RepeatedInput { tool: self.offer.tool_name.clone(), field });
        }
        self.offer.input_bindings.insert(field, slot);

        Ok(self)
    }

    /// Fills `slot` from the result field `field`, which the model is not shown.
    ///
    /// # Errors
    ///
    /// The result is bound whole already, the field is bound already, another field fills the slot, or the slot is not
    /// this session's of kind `K`.
    pub fn bind_output<K: Kind>(
        &mut self,
        field: FieldRef<P::Result, Ref<K>>,
        slot: &Slot<K>,
    ) -> Result<&mut Self, BuilderError> {
        let slot = self.declared(slot)?;
        let field = self.field_name(field.name())?;
        let repeated = BuilderError::RepeatedOutput { tool: self.offer.tool_name.clone() };
        let binding = self.offer.output_binding.get_or_insert_with(|| OutputBinding::Fields(BTreeMap::new()));
        let OutputBinding::Fields(fields) = binding else {
            return Err(repeated);
        };

        // A field bound twice, or two fields filling one slot, would leave the slot's update ambiguous.
        let is_bound = fields.contains_key(&field);
        let is_filled = fields.values().any(|filled| *filled == slot);
        if is_bound || is_filled {
            return Err(repeated);
        }
        fields.insert(field, slot);

        Ok(self)
    }

    /// Fills `slot` with the result whole, which the model is told only went well.
    ///
    /// # Errors
    ///
    /// The result is bound already, or the slot is not this session's of the result's kind.
    pub fn bind_output_root(&mut self, slot: &Slot<P::Result>) -> Result<&mut Self, BuilderError> {
        let slot = self.declared(slot)?;
        if self.offer.output_binding.is_some() {
            return Err(BuilderError::RepeatedOutput { tool: self.offer.tool_name.clone() });
        }
        self.offer.output_binding = Some(OutputBinding::Root(slot));

        Ok(self)
    }

    /// The name of `slot`, when the session declares it of kind `K`: a slot of another builder is refused.
    fn declared<K: Kind>(&self, slot: &Slot<K>) -> Result<SlotName, BuilderError> {
        let foreign = || BuilderError::ForeignSlot { tool: self.offer.tool_name.clone(), slot: slot.name.clone() };
        let decl = self.slots.get(&slot.name).ok_or_else(foreign)?;
        let same_key = decl.kind_key() == K::KEY;
        let same_id = decl.kind_id() == KindId::of::<K>();
        if !(same_key && same_id) {
            return Err(foreign());
        }

        Ok(slot.name.clone())
    }

    /// The field name `name`, checked: a raw identifier names the field without its `r#`, as its schema does.
    fn field_name(&self, name: &str) -> Result<FieldName, BuilderError> {
        let name = name.strip_prefix("r#").unwrap_or(name);
        FieldName::parse(name).map_err(|error| BuilderError::FieldName { tool: self.offer.tool_name.clone(), error })
    }
}

impl<P: Program> fmt::Debug for OfferBuilder<'_, P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OfferBuilder").field("offer", &self.offer).finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::{program, slot, tool};
    use aethereal_bloomery_journal::Batch;
    use aethereal_bloomery_program::{Env, FaultError, ProgramName, Pure};
    use aethereal_data::{Plain, text};

    /// A folder of notes: a second kind of slot.
    #[derive(Debug, Clone, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.llm.sample.folder")]
    struct Folder {
        notes: Vec<Ref<Blob>>,
    }

    /// A program's input reading a note.
    #[derive(Debug, Clone, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.llm.sample.file_input")]
    struct FileInput {
        note: Ref<Blob>,
        folder: Ref<Folder>,
    }

    /// A program's result of two notes and a folder.
    #[derive(Debug, Clone, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.llm.sample.filed")]
    struct Filed {
        kept: Ref<Blob>,
        copy: Ref<Blob>,
        folder: Ref<Folder>,
    }

    /// Files a note into a folder.
    #[derive(Default)]
    struct File;

    impl Program for File {
        const NAME: ProgramName = ProgramName::new("file");

        type Mode = Pure;
        type Input = FileInput;
        type Result = Filed;

        async fn run(&self, input: &FileInput, _: &mut Env) -> Result<Filed, FaultError> {
            Ok(Filed { kept: input.note, copy: input.note, folder: input.folder })
        }
    }

    /// Refiles a folder whole.
    #[derive(Default)]
    struct Refile;

    impl Program for Refile {
        const NAME: ProgramName = ProgramName::new("refile");

        type Mode = Pure;
        type Input = FileInput;
        type Result = Folder;

        async fn run(&self, input: &FileInput, _: &mut Env) -> Result<Folder, FaultError> {
            Ok(Folder { notes: Vec::from([input.note]) })
        }
    }

    /// A note's blob.
    fn note_blob() -> Ref<Blob> {
        let Ok(note) = Batch::new().stage(&Blob(b"note".to_vec())) else {
            panic!("a note stages");
        };
        note
    }

    /// A session with a filled `note` slot and an empty `folder` slot, and the two slots.
    fn session() -> (SessionBuilder, Slot<Blob>, Slot<Folder>) {
        let Ok(id) = SessionId::parse("s") else {
            panic!("`s` is a session's identifier");
        };
        let mut builder = SessionBuilder::new(id, program(), Str::empty(), Str::empty());
        let Ok(note) = builder.slot(slot("note"), note_blob()) else {
            panic!("the first slot is declared");
        };
        let Ok(folder) = builder.empty_slot::<Folder>(slot("folder")) else {
            panic!("a slot of another name is declared");
        };

        (builder, note, folder)
    }

    #[test]
    fn slots_and_bindings_compile_down_to_the_offer_and_slot_table() -> Result<(), BuilderError> {
        // Catches a binding written under another field's name, an output bound whole recorded by field, a filled slot
        // recorded empty or an empty one with another kind, and an offer named after its program rather than its tool.
        let (mut builder, note, folder) = session();
        builder
            .offer::<File>(tool("file_note"), note_blob())?
            .description(text!("Files a note."))
            .bind_input(field!(FileInput::note), &note)?
            .bind_input(field!(FileInput::folder), &folder)?
            .bind_output(field!(Filed::folder), &folder)?;
        builder.offer::<Refile>(tool("refile"), note_blob())?.bind_output_root(&folder)?;
        let opened = builder.build();

        assert_eq!(opened.slots.get("note"), Some(&SlotDecl::Filled(note_blob().erase())));
        let empty = SlotDecl::Empty { kind_key: Folder::KEY, kind_id: KindId::of::<Folder>() };
        assert_eq!(opened.slots.get("folder"), Some(&empty));
        let [file, refile] = opened.tools.as_slice() else {
            panic!("two tools are offered");
        };
        assert_eq!(file.tool_name.as_str(), "file_note");
        assert_eq!(file.program, ProgramRef::of::<File>(note_blob()));
        assert_eq!(file.description.as_deref(), Some("Files a note."));
        let inputs: Vec<(&str, &str)> =
            file.input_bindings.iter().map(|(field, slot)| (field.as_str(), slot.as_str())).collect();
        assert_eq!(inputs, [("folder", "folder"), ("note", "note")]);
        let outputs = BTreeMap::from([(FieldName::parse("folder").map_err(|_| repeated("file"))?, slot("folder"))]);
        assert_eq!(file.output_binding, Some(OutputBinding::Fields(outputs)));
        assert_eq!(refile.output_binding, Some(OutputBinding::Root(slot("folder"))));

        Ok(())
    }

    /// The refusal of a result bound twice by the tool `name`.
    fn repeated(name: &str) -> BuilderError {
        BuilderError::RepeatedOutput { tool: tool(name) }
    }

    #[test]
    fn names_declared_twice_are_refused() {
        // Catches a second slot or tool of a name replacing the first, so a binding made to the first is silently
        // rebound to the second.
        let (mut builder, _, _) = session();
        assert_eq!(
            builder.slot(slot("note"), note_blob()).err(),
            Some(BuilderError::RepeatedSlot { slot: slot("note") })
        );
        assert_eq!(
            builder.empty_slot::<Blob>(slot("folder")).err(),
            Some(BuilderError::RepeatedSlot { slot: slot("folder") })
        );
        assert!(builder.offer::<File>(tool("file"), note_blob()).is_ok());
        let again = builder.offer::<Refile>(tool("file"), note_blob()).err();
        assert_eq!(again, Some(BuilderError::RepeatedTool { tool: tool("file") }));
    }

    #[test]
    fn a_result_or_input_bound_twice_is_refused() {
        // Catches an input field bound to two slots, the last silently winning; a result bound whole and by field, or
        // whole twice; and two fields filling one slot, whose update would be ambiguous.
        let (mut builder, note, folder) = session();
        let Ok(mut offer) = builder.offer::<File>(tool("file"), note_blob()) else {
            panic!("the tool is offered");
        };
        assert!(offer.bind_input(field!(FileInput::note), &note).is_ok());
        let input = offer.bind_input(field!(FileInput::note), &note).err();
        assert!(matches!(input, Some(BuilderError::RepeatedInput { field, .. }) if field.as_str() == "note"));
        assert!(offer.bind_output(field!(Filed::kept), &note).is_ok());
        assert_eq!(offer.bind_output(field!(Filed::copy), &note).err(), Some(repeated("file")));
        assert_eq!(offer.bind_output(field!(Filed::kept), &note).err(), Some(repeated("file")));

        let Ok(mut whole) = builder.offer::<Refile>(tool("refile"), note_blob()) else {
            panic!("the tool is offered");
        };
        assert!(whole.bind_output_root(&folder).is_ok());
        assert_eq!(whole.bind_output_root(&folder).err(), Some(repeated("refile")));
    }

    #[test]
    fn a_slot_of_another_session_is_refused() {
        // Catches a slot handle trusted by its name alone, so a slot another builder declared of another kind is
        // bound under a name this session gives a slot of another kind, or none.
        let (mut builder, _, _) = session();
        let Ok(id) = SessionId::parse("other") else {
            panic!("`other` is a session's identifier");
        };
        let mut other = SessionBuilder::new(id, program(), Str::empty(), Str::empty());
        let Ok(stranger) = other.slot::<Blob>(slot("stranger"), note_blob()) else {
            panic!("the other session declares its slot");
        };
        let Ok(shadow) = other.empty_slot::<Blob>(slot("folder")) else {
            panic!("the other session declares its slot");
        };
        let Ok(mut offer) = builder.offer::<File>(tool("file"), note_blob()) else {
            panic!("the tool is offered");
        };

        let unknown = offer.bind_input(field!(FileInput::note), &stranger).err();
        assert_eq!(unknown, Some(BuilderError::ForeignSlot { tool: tool("file"), slot: slot("stranger") }));
        let mistyped = offer.bind_input(field!(FileInput::note), &shadow).err();
        assert_eq!(mistyped, Some(BuilderError::ForeignSlot { tool: tool("file"), slot: slot("folder") }));
    }

    /// Declares a filled `note` slot and an empty `folder` slot in `builder`, and offers [`File`] over both.
    fn declare_and_offer<D>(builder: &mut SessionBuilder<D>) -> Result<(), BuilderError> {
        let note = builder.slot(slot("note"), note_blob())?;
        let folder = builder.empty_slot::<Folder>(slot("folder"))?;
        builder
            .offer::<File>(tool("file"), note_blob())?
            .bind_input(field!(FileInput::note), &note)?
            .bind_input(field!(FileInput::folder), &folder)?
            .bind_output(field!(Filed::folder), &folder)?;

        Ok(())
    }

    #[test]
    fn an_agent_driven_session_compiles_its_slots_and_offers_as_a_provider_driven_one() -> Result<(), BuilderError> {
        // Catches a builder for an external agent that drops or rewrites the slots and offers, loses the bytes of a
        // tool's result shown, leaves the agent's model, mode, or own session unset, or opens the session as one a
        // provider drives, which the session's reactor would then run.
        let Ok(agent) = AgentProfileName::parse("claude") else {
            panic!("`claude` is an agent profile's name");
        };
        let Ok(id) = SessionId::parse("s") else {
            panic!("`s` is a session's identifier");
        };
        let mut acp = SessionBuilder::acp(id.clone(), agent.clone(), text!("You file notes."));
        acp.model(text!("opus")).mode(text!("plan")).resume(text!("external-7")).max_tool_result_bytes(512);
        declare_and_offer(&mut acp)?;
        let mut provided = SessionBuilder::new(id, program(), text!("model"), text!("You file notes."));
        provided.max_tool_result_bytes(512);
        declare_and_offer(&mut provided)?;
        let (acp, provided) = (acp.build(), provided.build());

        assert_eq!(acp.slots, provided.slots);
        assert_eq!(acp.tools, provided.tools);
        assert_eq!((acp.max_tool_result_bytes, &acp.system), (512, &provided.system));
        let driver = AcpDriver {
            agent,
            model: Some(text!("opus")),
            mode: Some(text!("plan")),
            external_session_id: Some(text!("external-7")),
        };
        assert_eq!(acp.driver, SessionDriver::Acp(driver));
        assert_eq!(acp.program(), None);
        assert!(provided.program().is_some_and(|driver| driver.provider == program()));

        Ok(())
    }
}
