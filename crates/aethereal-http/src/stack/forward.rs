//! The handlers every stack forwards to its `Serving` (ADR-0035), written by one macro, [`stack!`](crate::stack!):
//! each of HTTP's and TCP's kinds, of its actor layers' answers, and of its body streams' kinds is one call, and the
//! orphan rule keeps this crate from writing them for every stack type itself. The paths are written whole, through
//! this crate, so a crate that invokes it needs no dependency of its own on `aethereal-tcp`.

/// Writes the stack `$stack`, whose layers are `$layers`, whose actor layers pass on each of `$inward`, and which
/// depends on TCP and on each of `$depends`, its actor layers and its handlers, as it finds each at its typed path
/// (ADR-0035): its `Actor`, a root, which begins by finding its layers and listening; `Stack`; and each of its
/// handlers of HTTP's and TCP's kinds, of its actor layers' answers, and of its body streams' kinds, one call into its
/// `Serving`.
///
/// The stack's type holds its `Serving` as the field `serving`, and the program writes the one handler the macro does
/// not, of its listen's answer, `Receives<Answer<Listening, Binding>>`, as only it decides what a port it cannot listen
/// on means: one stack quits, failing the boot, and another logs it and serves nothing.
///
/// ```ignore
/// #[derive(Bound)]
/// #[kind(name = "aether.hub.local_stack")]
/// pub struct LocalStack {
///     serving: Serving<Self, (MarkOwner, McpRoutes)>,
/// }
///
/// aethereal_http::stack!(LocalStack, (MarkOwner, McpRoutes), [], depends(Mcp));
///
/// impl Receives<Answer<Listening, Binding>> for LocalStack { /* .. */ }
/// ```
#[macro_export]
macro_rules! stack {
    ($stack:ident, $layers:ty, [$($inward:ty),*], depends($($depends:ty),*)) => {
        impl $crate::stack::__actor::ChildOf for $stack {
            type Key = ();
            type Parent = $crate::stack::__actor::Top;
            type Life = $crate::stack::__actor::Permanent;
        }

        impl $crate::stack::__actor::Actor for $stack {
            type Config = $crate::stack::StackSettings;
            type Handles = (
                $crate::stack::__actor::Answer<$crate::stack::__tcp::Listening, $crate::stack::Binding>,
                $crate::stack::__actor::Part<$crate::stack::__tcp::Accepting>,
                $crate::stack::__actor::Answer<$crate::stack::__tcp::Unbound, $crate::stack::__actor::Number>,
                $crate::stack::__actor::Part<$crate::stack::__tcp::Reading>,
                $crate::stack::__actor::Answer<$crate::stack::__tcp::HungUp, $crate::stack::__actor::Number>,
                $crate::stack::__actor::Answer<$crate::stack::__tcp::Wrote, $crate::stack::Sending>,
                $crate::stack::__actor::Answer<$crate::stack::Response, $crate::stack::Answering>,
                $crate::stack::__actor::Answer<$crate::stack::__actor::Slept, $crate::stack::Deadline>,
                $crate::stack::Gather,
                $crate::stack::__tcp::Shut,
                $crate::stack::__actor::Answer<$crate::stack::Outward, $crate::stack::ParkedResponse>,
                $crate::stack::__actor::Answer<$crate::stack::PartStep, $crate::stack::ParkedPart>,
                $crate::stack::__actor::Open<$crate::stack::InboundBody>,
                $crate::stack::__actor::More,
                $crate::stack::__actor::Enough,
                $crate::stack::__actor::Ended,
                $crate::stack::__actor::Part<$crate::stack::OutboundBody>,
                $crate::stack::__actor::Answer<$crate::stack::SourceEnd, $crate::stack::__actor::Number>,
                $($crate::stack::__actor::Answer<$crate::stack::Inward<$inward>, $crate::stack::Parked>,)*
            );
            type Depends = ($crate::stack::__tcp::Tcp, $($depends,)*);
            type Spawns = ();
            type Mode = $crate::stack::__actor::SyncTurn;

            fn begin(
                settings: $crate::stack::StackSettings,
                turn: &mut $crate::stack::__actor::Beginning<'_, Self>,
            ) -> Result<Self, $crate::stack::__actor::Fault> {
                let layers: $crate::stack::Layers<$layers> = $crate::stack::layers(turn)?;

                Ok(Self { serving: $crate::stack::Serving::listen(turn, &settings, layers)? })
            }

            fn end(self, _: &mut $crate::stack::__actor::Ending<'_, Self>) -> Result<(), $crate::stack::__actor::Fault> {
                Ok(())
            }
        }

        impl $crate::stack::Stack for $stack {}

        impl $crate::stack::__actor::Takes<$crate::stack::__actor::Part<$crate::stack::__tcp::Accepting>> for $stack {
            type From = $crate::stack::__actor::Anyone;
        }

        impl $crate::stack::__actor::Carries<$crate::stack::__actor::Part<$crate::stack::__tcp::Accepting>> for $stack {
            type Answers = ();
        }

        impl $crate::stack::__actor::Handles<$crate::stack::__actor::Part<$crate::stack::__tcp::Accepting>> for $stack {
            type Returns = ();

            fn handle(
                &mut self,
                part: $crate::stack::__actor::Part<$crate::stack::__tcp::Accepting>,
                turn: &mut $crate::stack::__actor::Turn<'_, Self>,
            ) -> Result<(), $crate::stack::__actor::Fault> {
                self.serving.accept(part, turn)
            }
        }

        impl $crate::stack::__actor::Receives<$crate::stack::__actor::Answer<$crate::stack::__tcp::Unbound, $crate::stack::__actor::Number>>
            for $stack
        {
            fn handle(
                &mut self,
                unbound: ($crate::stack::__actor::Answered<$crate::stack::__tcp::Unbound>, $crate::stack::__actor::Number),
                turn: &mut $crate::stack::__actor::Turn<'_, Self>,
            ) -> Result<(), $crate::stack::__actor::Fault> {
                self.serving.unbound(unbound, turn)
            }
        }

        impl $crate::stack::__actor::Takes<$crate::stack::__actor::Part<$crate::stack::__tcp::Reading>> for $stack {
            type From = $crate::stack::__actor::Anyone;
        }

        impl $crate::stack::__actor::Carries<$crate::stack::__actor::Part<$crate::stack::__tcp::Reading>> for $stack {
            type Answers = ();
        }

        impl $crate::stack::__actor::Handles<$crate::stack::__actor::Part<$crate::stack::__tcp::Reading>> for $stack {
            type Returns = ();

            fn handle(
                &mut self,
                part: $crate::stack::__actor::Part<$crate::stack::__tcp::Reading>,
                turn: &mut $crate::stack::__actor::Turn<'_, Self>,
            ) -> Result<(), $crate::stack::__actor::Fault> {
                self.serving.read(part, turn)
            }
        }

        impl $crate::stack::__actor::Receives<$crate::stack::__actor::Answer<$crate::stack::__tcp::HungUp, $crate::stack::__actor::Number>>
            for $stack
        {
            fn handle(
                &mut self,
                hung_up: ($crate::stack::__actor::Answered<$crate::stack::__tcp::HungUp>, $crate::stack::__actor::Number),
                turn: &mut $crate::stack::__actor::Turn<'_, Self>,
            ) -> Result<(), $crate::stack::__actor::Fault> {
                self.serving.hung_up(hung_up, turn)
            }
        }

        impl $crate::stack::__actor::Receives<
            $crate::stack::__actor::Answer<$crate::stack::__tcp::Wrote, $crate::stack::Sending>,
        > for $stack
        {
            fn handle(
                &mut self,
                wrote: ($crate::stack::__actor::Answered<$crate::stack::__tcp::Wrote>, $crate::stack::Sending),
                turn: &mut $crate::stack::__actor::Turn<'_, Self>,
            ) -> Result<(), $crate::stack::__actor::Fault> {
                self.serving.wrote(wrote, turn)
            }
        }

        impl $crate::stack::__actor::Receives<
            $crate::stack::__actor::Answer<$crate::stack::Response, $crate::stack::Answering>,
        > for $stack
        {
            fn handle(
                &mut self,
                answered: (
                    $crate::stack::__actor::Answered<$crate::stack::Response>,
                    $crate::stack::Answering,
                ),
                turn: &mut $crate::stack::__actor::Turn<'_, Self>,
            ) -> Result<(), $crate::stack::__actor::Fault> {
                self.serving.answered(answered, turn)
            }
        }

        impl $crate::stack::__actor::Receives<
            $crate::stack::__actor::Answer<$crate::stack::__actor::Slept, $crate::stack::Deadline>,
        > for $stack
        {
            fn handle(
                &mut self,
                slept: ($crate::stack::__actor::Answered<$crate::stack::__actor::Slept>, $crate::stack::Deadline),
                turn: &mut $crate::stack::__actor::Turn<'_, Self>,
            ) -> Result<(), $crate::stack::__actor::Fault> {
                self.serving.slept(slept, turn)
            }
        }

        impl $crate::stack::__actor::Takes<$crate::stack::Gather> for $stack {
            type From = $crate::stack::__actor::Anyone;
        }

        impl $crate::stack::__actor::Carries<$crate::stack::Gather> for $stack {
            type Answers = <$crate::stack::__actor::Reply<$crate::stack::Gathered> as $crate::stack::__actor::Answering>::Answers;
        }

        impl $crate::stack::__actor::Handles<$crate::stack::Gather> for $stack {
            type Returns = $crate::stack::__actor::Reply<$crate::stack::Gathered>;

            fn handle(
                &mut self,
                gather: $crate::stack::Gather,
                turn: &mut $crate::stack::__actor::Turn<'_, Self>,
            ) -> Result<$crate::stack::__actor::Reply<$crate::stack::Gathered>, $crate::stack::__actor::Fault> {
                self.serving.gather(gather, turn)
            }
        }

        impl $crate::stack::__actor::Takes<$crate::stack::__tcp::Shut> for $stack {
            type From = $crate::stack::__actor::Anyone;
        }

        impl $crate::stack::__actor::Carries<$crate::stack::__tcp::Shut> for $stack {
            type Answers = ();
        }

        impl $crate::stack::__actor::Handles<$crate::stack::__tcp::Shut> for $stack {
            type Returns = ();

            fn handle(
                &mut self,
                _: $crate::stack::__tcp::Shut,
                turn: &mut $crate::stack::__actor::Turn<'_, Self>,
            ) -> Result<(), $crate::stack::__actor::Fault> {
                self.serving.shut(turn)
            }
        }

        impl $crate::stack::__actor::Receives<
            $crate::stack::__actor::Answer<$crate::stack::Outward, $crate::stack::ParkedResponse>,
        > for $stack
        {
            fn handle(
                &mut self,
                returned: (
                    $crate::stack::__actor::Answered<$crate::stack::Outward>,
                    $crate::stack::ParkedResponse,
                ),
                turn: &mut $crate::stack::__actor::Turn<'_, Self>,
            ) -> Result<(), $crate::stack::__actor::Fault> {
                self.serving.returned(returned, turn)
            }
        }

        impl $crate::stack::__actor::Receives<
            $crate::stack::__actor::Answer<$crate::stack::PartStep, $crate::stack::ParkedPart>,
        > for $stack
        {
            fn handle(
                &mut self,
                passed: (
                    $crate::stack::__actor::Answered<$crate::stack::PartStep>,
                    $crate::stack::ParkedPart,
                ),
                turn: &mut $crate::stack::__actor::Turn<'_, Self>,
            ) -> Result<(), $crate::stack::__actor::Fault> {
                self.serving.passed(passed, turn)
            }
        }

        impl $crate::stack::__actor::Takes<$crate::stack::__actor::Open<$crate::stack::InboundBody>> for $stack {
            type From = $crate::stack::__actor::Speaks<($crate::stack::__actor::Part<$crate::stack::InboundBody>,)>;
        }

        impl $crate::stack::__actor::Carries<$crate::stack::__actor::Open<$crate::stack::InboundBody>> for $stack {
            type Answers = <$crate::stack::__actor::Later<$crate::stack::BodyRead> as $crate::stack::__actor::Answering>::Answers;
        }

        impl $crate::stack::__actor::Handles<$crate::stack::__actor::Open<$crate::stack::InboundBody>> for $stack {
            type Returns = $crate::stack::__actor::Later<$crate::stack::BodyRead>;

            fn handle(
                &mut self,
                open: $crate::stack::__actor::Open<$crate::stack::InboundBody>,
                turn: &mut $crate::stack::__actor::Turn<
                    '_,
                    Self,
                    $crate::stack::__actor::Speaks<($crate::stack::__actor::Part<$crate::stack::InboundBody>,)>,
                >,
            ) -> Result<$crate::stack::__actor::Later<$crate::stack::BodyRead>, $crate::stack::__actor::Fault> {
                self.serving.open_body(open, turn)
            }
        }

        impl $crate::stack::__actor::Takes<$crate::stack::__actor::More> for $stack {
            type From = $crate::stack::__actor::Anyone;
        }

        impl $crate::stack::__actor::Carries<$crate::stack::__actor::More> for $stack {
            type Answers = ();
        }

        impl $crate::stack::__actor::Handles<$crate::stack::__actor::More> for $stack {
            type Returns = ();

            fn handle(
                &mut self,
                more: $crate::stack::__actor::More,
                turn: &mut $crate::stack::__actor::Turn<'_, Self>,
            ) -> Result<(), $crate::stack::__actor::Fault> {
                self.serving.grant_body(&more, turn)
            }
        }

        impl $crate::stack::__actor::Takes<$crate::stack::__actor::Enough> for $stack {
            type From = $crate::stack::__actor::Anyone;
        }

        impl $crate::stack::__actor::Carries<$crate::stack::__actor::Enough> for $stack {
            type Answers = ();
        }

        impl $crate::stack::__actor::Handles<$crate::stack::__actor::Enough> for $stack {
            type Returns = ();

            fn handle(
                &mut self,
                enough: $crate::stack::__actor::Enough,
                turn: &mut $crate::stack::__actor::Turn<'_, Self>,
            ) -> Result<(), $crate::stack::__actor::Fault> {
                self.serving.stop_reading(&enough, turn)
            }
        }

        impl $crate::stack::__actor::Receives<$crate::stack::__actor::Ended> for $stack {
            fn handle(
                &mut self,
                ended: $crate::stack::__actor::Ended,
                turn: &mut $crate::stack::__actor::Turn<'_, Self>,
            ) -> Result<(), $crate::stack::__actor::Fault> {
                self.serving.lose_reader(&ended, turn)
            }
        }

        impl $crate::stack::__actor::Takes<$crate::stack::__actor::Part<$crate::stack::OutboundBody>> for $stack {
            type From = $crate::stack::__actor::Anyone;
        }

        impl $crate::stack::__actor::Carries<$crate::stack::__actor::Part<$crate::stack::OutboundBody>> for $stack {
            type Answers = ();
        }

        impl $crate::stack::__actor::Handles<$crate::stack::__actor::Part<$crate::stack::OutboundBody>> for $stack {
            type Returns = ();

            fn handle(
                &mut self,
                part: $crate::stack::__actor::Part<$crate::stack::OutboundBody>,
                turn: &mut $crate::stack::__actor::Turn<'_, Self>,
            ) -> Result<(), $crate::stack::__actor::Fault> {
                self.serving.take_part(part, turn)
            }
        }

        impl $crate::stack::__actor::Receives<
            $crate::stack::__actor::Answer<$crate::stack::SourceEnd, $crate::stack::__actor::Number>,
        > for $stack
        {
            fn handle(
                &mut self,
                ended: ($crate::stack::__actor::Answered<$crate::stack::SourceEnd>, $crate::stack::__actor::Number),
                turn: &mut $crate::stack::__actor::Turn<'_, Self>,
            ) -> Result<(), $crate::stack::__actor::Fault> {
                self.serving.end_source(ended, turn)
            }
        }

        $(
            impl $crate::stack::__actor::Receives<
                $crate::stack::__actor::Answer<$crate::stack::Inward<$inward>, $crate::stack::Parked>,
            > for $stack
            {
                fn handle(
                    &mut self,
                    entered: (
                        $crate::stack::__actor::Answered<$crate::stack::Inward<$inward>>,
                        $crate::stack::Parked,
                    ),
                    turn: &mut $crate::stack::__actor::Turn<'_, Self>,
                ) -> Result<(), $crate::stack::__actor::Fault> {
                    self.serving.entered(entered, turn)
                }
            }
        )*
    };
}
