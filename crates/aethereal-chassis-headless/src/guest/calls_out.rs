//! Host functions imported by guest wasm modules and the lending guard for calls out (ADR-0015).

use super::ELSEWHERE_BIT;
use super::answering::Answering;
use super::replay::lying;

use aethereal_actor::records::{self, Naming, Span, Spawning, refusal};
use aethereal_actor::{
    BlobId, Cancels, Check, HolderSet, Proof, ProtocolId, RecentWire, Refused, Relying, SeatNumber, Seated, Unreached,
};
use aethereal_data::{ActorId, ActorPath, Budget, KindId, KindKey, KindName, from_bytes, to_bytes};
use std::mem;
use std::ptr::NonNull;
use wasmtime::{Caller, Linker, Memory, Store};

/// What an instance's calls out are answered from: lent for the length of one call into it.
pub(super) enum Lending {
    /// No call is under way, and nothing is lent.
    Between,
    /// A call is under way, lent what answers its calls out, which lives on the caller's stack for the call, with the
    /// memory of the instance it is made into, which the instance found as it was loaded: so a call out reads and
    /// writes its guest's memory without finding the export by name.
    During { answering: NonNull<Answering<'static>>, memory: Memory },
    /// A move's read of what a guest holds is under way, lent what proves each reference it reads, which lives on the
    /// caller's stack for the call, with the memory of the instance it is made into: it makes no call out but a read's
    /// proof, and any other traps it (ADR-0054).
    Moving { checking: NonNull<Checking<'static>>, memory: Memory },
}

/// What a move's read of what a guest holds, its new state and the context of each ask it still waits on, proves each
/// reference it reads against, and what the proofs found: each guest the guest relies on once it has moved (ADR-0054).
pub(super) struct Checking<'a> {
    /// What each reference is checked against.
    pub(super) check: Check<'a>,
    /// Each reference kept so far, by the guest it reaches, the protocol, and the type it was proven of.
    pub(super) relies: HolderSet,
}

// SAFETY: a `Lending` crosses threads only as `Between`, when the instance moves with its part: it is `During` or
// `Moving` only for the length of one call into the instance, on the thread that makes it, which sets it back before it
// returns.
unsafe impl Send for Lending {}

/// The calls out a guest makes, each answered from what the call under way was lent (ADR-0015).
pub(super) fn calls_out(engine: &wasmtime::Engine) -> wasmtime::Result<Linker<Lending>> {
    let mut linker = Linker::new(engine);
    reads_out(&mut linker)?;
    relies_out(&mut linker)?;
    spawns_out(&mut linker)?;
    blobs_out(&mut linker)?;
    telemetry_out(&mut linker)?;
    stops_out(&mut linker)?;

    Ok(linker)
}

/// Links the calls out that read the table into `linker`.
pub(super) fn reads_out(linker: &mut Linker<Lending>) -> wasmtime::Result<()> {
    linker.func_wrap(
        "aethereal",
        "aethereal_child",
        |mut caller: Caller<'_, Lending>, parent: u64, at: u32, len| {
            let naming = guest_bytes(&mut caller, Span { at, len });
            let naming = naming.and_then(|naming| from_bytes::<Naming>(&naming, &mut Budget::new(1 << 10)).ok());
            answer(&mut caller, |answering| {
                let Some(naming) = naming else {
                    return u64::MAX;
                };
                answering.table.child(ActorId::new(parent), &naming.segment()).bits()
            })
        },
    )?;
    linker.func_wrap("aethereal", "aethereal_child_seat", |mut caller: Caller<'_, Lending>, id: u64| {
        answer(&mut caller, |answering| {
            answering.table.child_seat(ActorId::new(id)).map_or(u64::MAX, SeatNumber::number)
        })
    })?;
    linker.func_wrap("aethereal", "aethereal_has_made", |mut caller: Caller<'_, Lending>, id: u64| {
        answer(&mut caller, |answering| u32::from(answering.made.has_made(ActorId::new(id))))
    })?;
    linker.func_wrap(
        "aethereal",
        "aethereal_resolve",
        |mut caller: Caller<'_, Lending>, at: u32, len: u32, seated: u32| {
            let path = guest_bytes(&mut caller, Span { at, len });
            let path = path.and_then(|path| from_bytes::<ActorPath>(&path, &mut Budget::new(1 << 16)).ok());
            let resolved = answer(&mut caller, |answering| path.and_then(|path| answering.table.resolve(&path)))?;
            let Some(resolved) = resolved else {
                return Ok(0);
            };
            write_seated(&mut caller, resolved, seated)?;

            Ok(1)
        },
    )?;
    linker.func_wrap(
        "aethereal",
        "aethereal_reach",
        |mut caller: Caller<'_, Lending>, at: u32, len: u32, key: u64, seated: u32| {
            let path = guest_bytes(&mut caller, Span { at, len });
            let path = path.and_then(|path| from_bytes::<ActorPath>(&path, &mut Budget::new(1 << 16)).ok());
            let key = from_bytes::<KindKey>(&key.to_le_bytes(), &mut Budget::new(8)).ok();
            // A path or key the guest wrote that does not read back reaches no actor. One that reads back stands
            // beneath a root of a type the guest's code depends on, as a native build checks: the call traps, and the
            // turn fails, where it does not (ADR-0059).
            let reached = answer(&mut caller, |answering| {
                let nowhere = Seated { id: ActorId::new(0), seat: SeatNumber::NOWHERE };
                let (Some(path), Some(key)) = (path, key) else {
                    return Ok(nowhere);
                };
                if !answering.depends_beneath(&path) {
                    return Err(wasmtime::Error::msg(
                        "a guest reached a typed path beneath a root it does not depend on",
                    ));
                }

                Ok(answering.table.reach(&path, key))
            })??;

            write_seated(&mut caller, reached, seated)
        },
    )?;
    linker.func_wrap(
        "aethereal",
        "aethereal_reach_child",
        |mut caller: Caller<'_, Lending>, parent: u64, at: u32, len: u32, key: u64, seated: u32| {
            let naming = guest_bytes(&mut caller, Span { at, len });
            let naming = naming.and_then(|naming| from_bytes::<Naming>(&naming, &mut Budget::new(1 << 10)).ok());
            let key = from_bytes::<KindKey>(&key.to_le_bytes(), &mut Budget::new(8)).ok();
            // A segment or key the guest wrote that does not read back finds no child.
            let found = answer(&mut caller, |answering| {
                let (Some(naming), Some(key)) = (naming, key) else {
                    return None;
                };
                answering.table.reach_child(ActorId::new(parent), &naming.segment(), key)
            })?;
            let Some(found) = found else {
                return Ok(0);
            };
            write_seated(&mut caller, found, seated)?;

            Ok(1)
        },
    )?;
    linker.func_wrap(
        "aethereal",
        "aethereal_resolve_binding",
        |mut caller: Caller<'_, Lending>, at: u32, len: u32, seated: u32| {
            let path = guest_bytes(&mut caller, Span { at, len });
            let path = path.and_then(|path| from_bytes::<ActorPath>(&path, &mut Budget::new(1 << 16)).ok());
            let resolved =
                answer(&mut caller, |answering| path.and_then(|path| answering.table.resolve_binding(&path)))?;
            let Some(resolved) = resolved else {
                return Ok(0);
            };
            write_seated(&mut caller, resolved, seated)?;

            Ok(1)
        },
    )?;
    linker.func_wrap(
        "aethereal",
        "aethereal_reach_binding",
        |mut caller: Caller<'_, Lending>, at: u32, len: u32, key: u64, seated: u32| {
            let path = guest_bytes(&mut caller, Span { at, len });
            let path = path.and_then(|path| from_bytes::<ActorPath>(&path, &mut Budget::new(1 << 16)).ok());
            let key = from_bytes::<KindKey>(&key.to_le_bytes(), &mut Budget::new(8)).ok();
            let reached = answer(&mut caller, |answering| {
                let (Some(path), Some(key)) = (path, key) else {
                    return Seated { id: ActorId::new(0), seat: SeatNumber::NOWHERE };
                };

                answering.table.reach_binding(&path, key)
            })?;
            write_seated(&mut caller, reached, seated)
        },
    )?;
    linker.func_wrap(
        "aethereal",
        "aethereal_reach_child_binding",
        |mut caller: Caller<'_, Lending>, parent: u64, at: u32, len: u32, key: u64, seated: u32| {
            let naming = guest_bytes(&mut caller, Span { at, len });
            let naming = naming.and_then(|naming| from_bytes::<Naming>(&naming, &mut Budget::new(1 << 10)).ok());
            let key = from_bytes::<KindKey>(&key.to_le_bytes(), &mut Budget::new(8)).ok();
            let found = answer(&mut caller, |answering| {
                let (Some(naming), Some(key)) = (naming, key) else {
                    return None;
                };
                answering.table.reach_child_binding(ActorId::new(parent), &naming.segment(), key)
            })?;
            let Some(found) = found else {
                return Ok(0);
            };
            write_seated(&mut caller, found, seated)?;

            Ok(1)
        },
    )?;
    linker.func_wrap("aethereal", "aethereal_child_binding", |mut caller: Caller<'_, Lending>, slot: u64| {
        answer(&mut caller, |answering| {
            answering.table.child_binding(ActorId::new(slot)).map_or(u64::MAX, ActorId::bits)
        })
    })?;
    linker.func_wrap("aethereal", "aethereal_next_generation", |mut caller: Caller<'_, Lending>, slot: u64| {
        answer(&mut caller, |answering| answering.table.next_generation(ActorId::new(slot)))
    })?;
    linker.func_wrap("aethereal", "aethereal_parent_of", |mut caller: Caller<'_, Lending>, id: u64| {
        answer(&mut caller, |answering| answering.table.parent_of(ActorId::new(id)).map_or(u64::MAX, ActorId::bits))
    })?;
    linker.func_wrap(
        "aethereal",
        "aethereal_holds_protocol",
        |mut caller: Caller<'_, Lending>,
         path_at: u32,
         path_len: u32,
         key: u64,
         relying_at: u32,
         relying_len: u32,
         replaceable: u32| {
            let path = guest_bytes(&mut caller, Span { at: path_at, len: path_len });
            let path = path.and_then(|bytes| from_bytes::<ActorPath>(&bytes, &mut Budget::new(1 << 16)).ok());
            let key = from_bytes::<KindKey>(&key.to_le_bytes(), &mut Budget::new(8)).ok();
            let relying = if relying_len == 0 {
                Some(Vec::new())
            } else {
                guest_bytes(&mut caller, Span { at: relying_at, len: relying_len })
                    .and_then(|bytes| Relying::read_all(&bytes).map(Iterator::collect))
            };
            answer(&mut caller, |answering| {
                let (Some(path), Some(key), Some(relying)) = (path, key, relying) else {
                    return 1_u32;
                };
                let checked = if replaceable == 1 {
                    answering.table.holds_protocol_binding(&path, key, &relying)
                } else {
                    answering.table.holds_protocol(&path, key, &relying)
                };
                match checked {
                    Ok(()) => 0,
                    Err(Unreached::Missing) => 1,
                    Err(Unreached::Incompatible) => 2,
                }
            })
        },
    )?;
    linker.func_wrap("aethereal", "aethereal_is_live", |mut caller: Caller<'_, Lending>, id: u64| {
        answer(&mut caller, |answering| u32::from(answering.table.is_live(ActorId::new(id))))
    })?;
    linker.func_wrap("aethereal", "aethereal_held", |mut caller: Caller<'_, Lending>, id: u64| {
        answer(&mut caller, |answering| u32::from(answering.table.held(ActorId::new(id))))
    })?;
    linker.func_wrap(
        "aethereal",
        "aethereal_lists",
        |mut caller: Caller<'_, Lending>, id: u64, at: u32, len: u32| {
            let kinds = guest_bytes(&mut caller, Span { at, len });
            let kinds = kinds.and_then(|kinds| from_bytes::<Vec<KindId>>(&kinds, &mut Budget::new(1 << 10)).ok());
            answer(&mut caller, |answering| {
                // Ids the guest wrote that do not read back are listed by no type.
                let Some(kinds) = kinds else {
                    return 0;
                };
                u32::from(answering.table.lists(ActorId::new(id), &kinds))
            })
        },
    )?;

    Ok(())
}

/// Links the calls out by which a guest's proof relies on the actor it proves into `linker` (ADR-0054).
pub(super) fn relies_out(linker: &mut Linker<Lending>) -> wasmtime::Result<()> {
    linker.func_wrap(
        "aethereal",
        "aethereal_keeps",
        |mut caller: Caller<'_, Lending>, id: u64, at: u32, len: u32| {
            let actor = ActorId::new(id);
            answer_reading(&mut caller, Span { at, len }, |answering, written| {
                let Some(mut relying) = written.and_then(Relying::read_all) else {
                    return 0;
                };
                let keeps = answering.table.declared(actor).is_some_and(|declared| relying.all(|r| declared.keeps(r)));

                u32::from(keeps)
            })
        },
    )?;
    linker.func_wrap(
        "aethereal",
        "aethereal_proves",
        |mut caller: Caller<'_, Lending>, turn: u32, by: u64, id: u64, at: u32, len: u32| {
            let (by, on) = (ActorId::new(by), ActorId::new(id));
            // What lies outside the guest's memory, or does not read back, is kept by no type.
            answer_reading(&mut caller, Span { at, len }, |answering, written| {
                let proof = written.map_or(Proof::Unkept, |written| answering.proves(turn, (by, on), written));

                proof.code()
            })
        },
    )?;
    linker.func_wrap(
        "aethereal",
        "aethereal_reads",
        |mut caller: Caller<'_, Lending>, turn: u32, by: u64, id: u64, seat: u64, at: u32, len: u32| {
            let (by, on) = (ActorId::new(by), Seated { id: ActorId::new(id), seat: SeatNumber::new(seat) });
            let span = Span { at, len };
            if let Lending::Moving { checking, memory } = *caller.data() {
                return Ok(moving_reads(&caller, (checking, memory), span, on.id).code());
            }
            // What lies outside the guest's memory, or does not read back, is kept by no type.
            answer_reading(&mut caller, span, |answering, written| {
                let proof = written.map_or(Proof::Unkept, |written| answering.reads(turn, (by, on), written));

                proof.code()
            })
        },
    )?;
    linker.func_wrap(
        "aethereal",
        "aethereal_rely",
        |mut caller: Caller<'_, Lending>, turn: u32, by: u64, id: u64, at: u32, len: u32| {
            let (by, on) = (ActorId::new(by), ActorId::new(id));
            answer_reading(&mut caller, Span { at, len }, |answering, written| answering.vouch(turn, (by, on), written))
        },
    )?;

    Ok(())
}

/// What the proof of a reference to the actor `on` names, which a move's read of what a guest holds read, for the
/// protocol the bytes `span` says lie in the guest's memory hold, finds, as `checking` proves it: kept by no type when
/// they lie outside it, or do not read back (ADR-0054).
pub(super) fn moving_reads(
    caller: &Caller<'_, Lending>,
    (mut checking, memory): (NonNull<Checking<'static>>, Memory),
    span: Span,
    on: ActorId,
) -> Proof {
    // SAFETY: `Moving` holds a pointer to the `Checking` its call lent, which lives on the stack of `Instance::reread`
    // for the call, and is set back to `Between` before that returns. The guest's call out runs within that call, on
    // its thread, and nothing else reaches the `Checking` while it runs.
    let checking = unsafe { checking.as_mut() };

    lying(memory.data(caller), span).map_or(Proof::Unkept, |written| checking.reads(on, written))
}

impl Checking<'_> {
    /// What the proof of a reference to the actor `on` stands for, for the protocol `written` holds, one [`Relying`]
    /// after another as [`Relying::to_bytes`] writes them, finds against the code `on` runs once the group has moved,
    /// as a cast's proof does: when it is kept, the guest relies on `on` for it once it has moved. Bytes that do not
    /// read back are kept by no type.
    pub(super) fn reads(&mut self, on: ActorId, written: &[u8]) -> Proof {
        let Some(declared) = self.check.declared(on) else {
            return Proof::Ended;
        };
        let Some(relying) = Relying::read_all(written) else {
            return Proof::Unkept;
        };
        let kept = relying.clone().all(|relying| relying.kept_by(&declared));
        if !kept {
            return Proof::Unkept;
        }
        self.relies.hold(on, (ProtocolId::written(written), declared), relying);

        Proof::Kept
    }
}

/// Writes `seated`, its id and seat, as 16 bytes into the guest's memory at `at`.
pub(super) fn write_seated(caller: &mut Caller<'_, Lending>, seated: Seated, at: u32) -> wasmtime::Result<()> {
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&seated.id.bits().to_le_bytes());
    bytes[8..].copy_from_slice(&seated.seat.number().to_le_bytes());

    write_guest(caller, at, &bytes)
}

/// Links the calls out that seat and spawn children, and that read the head a child is spawned from, into `linker`.
pub(super) fn spawns_out(linker: &mut Linker<Lending>) -> wasmtime::Result<()> {
    linker.func_wrap("aethereal", "aethereal_take_seat", |mut caller: Caller<'_, Lending>| {
        answer(&mut caller, |answering| {
            let seat = answering.seats.take();
            answering.given.seats.push(seat);
            let is_elsewhere = !answering.seats.is_own(seat);
            let elsewhere = if is_elsewhere {
                ELSEWHERE_BIT
            } else {
                0
            };

            seat.number() | elsewhere
        })
    })?;
    linker.func_wrap("aethereal", "aethereal_give_back_seat", |mut caller: Caller<'_, Lending>, seat: u64| {
        answer(&mut caller, |answering| {
            let seat = SeatNumber::new(seat);
            let given = answering.given.seats.iter().position(|handed| *handed == seat);
            if let Some(given) = given {
                answering.given.seats.remove(given);
                answering.seats.give_back(seat);
                answering.given.take_back(seat, answering.seats);
            }
        })
    })?;
    linker.func_wrap("aethereal", "aethereal_now", |mut caller: Caller<'_, Lending>| {
        answer(&mut caller, |answering| answering.table.now().nanos())
    })?;
    linker.func_wrap("aethereal", "aethereal_wall_time", |mut caller: Caller<'_, Lending>| {
        answer(&mut caller, |answering| answering.table.wall_time().millis())
    })?;
    linker.func_wrap(
        "aethereal",
        "aethereal_sent_is",
        |mut caller: Caller<'_, Lending>, item: u32, actor_type: u64| {
            let actor_type = from_bytes::<KindId>(&actor_type.to_le_bytes(), &mut Budget::new(8));
            // An id that does not read back, or an item past the batch, is sent as no type.
            answer(&mut caller, |answering| {
                let Ok(actor_type) = actor_type else {
                    return 0;
                };
                let is = answering.sender_type(item).is_some_and(|sender_type| sender_type.is(actor_type));

                u32::from(is)
            })
        },
    )?;
    linker.func_wrap(
        "aethereal",
        "aethereal_sent_proves",
        |mut caller: Caller<'_, Lending>, item: u32, source: u64, at: u32, len: u32| {
            let source = ActorId::new(source);
            // What lies outside the guest's memory, or does not read back, or an item past the batch, is listed by no
            // type.
            answer_reading(&mut caller, Span { at, len }, |answering, written| {
                let proves = written.is_some_and(|written| answering.sent_proves(item, source, written));

                u32::from(proves)
            })
        },
    )?;
    linker.func_wrap("aethereal", "aethereal_runs_stage", |mut caller: Caller<'_, Lending>, stage: u64| {
        let stage = from_bytes::<KindId>(&stage.to_le_bytes(), &mut Budget::new(8));
        answer(&mut caller, |answering| u32::from(stage.is_ok_and(|stage| answering.table.runs_stage(stage))))
    })?;
    linker.func_wrap("aethereal", "aethereal_spawn", |mut caller: Caller<'_, Lending>, at: u32, len: u32| {
        let spawning = guest_bytes(&mut caller, Span { at, len });
        answer(&mut caller, |answering| {
            // Read within the engine's limit, as a config the engine reads is.
            let mut budget = Budget::new(answering.instances.read_limit());
            let spawning = spawning.and_then(|bytes| from_bytes::<Spawning>(&bytes, &mut budget).ok());
            spawning.map_or_else(|| refusal(&Refused::NotMade), |spawning| answering.spawn(&spawning))
        })
    })?;
    linker.func_wrap(
        "aethereal",
        "aethereal_head",
        |mut caller: Caller<'_, Lending>, at: u32, len: u32, blob: u32| {
            let kind = guest_bytes(&mut caller, Span { at, len });
            let kind = kind.and_then(|kind| from_bytes::<KindName>(&kind, &mut Budget::new(1 << 10)).ok());
            // A name the guest wrote that does not read back has no head.
            let head = answer(&mut caller, |answering| kind.and_then(|kind| answering.head(&kind)))?;
            let Some(head) = head else {
                return Ok(0);
            };
            let mut written = [0u8; 12];
            written[..4].copy_from_slice(&head.engine().to_le_bytes());
            written[4..].copy_from_slice(&head.bits().to_le_bytes());
            write_guest(&mut caller, blob, &written)?;

            Ok(1)
        },
    )?;
    linker.func_wrap(
        "aethereal",
        "aethereal_named_len",
        |mut caller: Caller<'_, Lending>, engine: u32, bits: u64, at: u32, len: u32| {
            let kind = guest_bytes(&mut caller, Span { at, len });
            let kind = kind.and_then(|kind| from_bytes::<KindName>(&kind, &mut Budget::new(1 << 10)).ok());
            answer(&mut caller, |answering| {
                let encoded = kind.and_then(|kind| answering.named(BlobId::new(engine, bits), &kind));
                let Some(encoded) = encoded else {
                    answering.reply.clear();
                    return 0_u32;
                };
                let len = u32::try_from(encoded.len()).unwrap_or(0);
                answering.reply = if len == 0 {
                    Vec::new()
                } else {
                    encoded
                };

                len
            })
        },
    )?;

    Ok(())
}

/// Links the call out that reads whether the blocking turn the call runs was asked to stop into `linker`: nought for
/// every other call (ADR-0072).
pub(super) fn stops_out(linker: &mut Linker<Lending>) -> wasmtime::Result<()> {
    linker.func_wrap("aethereal", "aethereal_is_cancelled", |mut caller: Caller<'_, Lending>| {
        answer(&mut caller, |answering| u32::from(answering.cancels.is_some_and(Cancels::is_cancelled)))
    })?;

    Ok(())
}

/// Links the calls out that read engine telemetry (recent logs and memory stats) into `linker` (ADR-0053).
pub(super) fn telemetry_out(linker: &mut Linker<Lending>) -> wasmtime::Result<()> {
    linker.func_wrap("aethereal", "aethereal_recent_len", |mut caller: Caller<'_, Lending>, since: u64| {
        answer(&mut caller, |answering| {
            let recent = answering.table.recent(since);
            let encoded = to_bytes(&RecentWire::of(&recent)).unwrap_or_default();
            let len = u32::try_from(encoded.len()).unwrap_or(0);
            answering.reply = if len == 0 {
                Vec::new()
            } else {
                encoded
            };

            len
        })
    })?;
    linker.func_wrap("aethereal", "aethereal_engine_stats_len", |mut caller: Caller<'_, Lending>| {
        answer(&mut caller, |answering| {
            let stats = answering.table.engine_stats();
            let encoded = to_bytes(&stats).unwrap_or_default();
            let len = u32::try_from(encoded.len()).unwrap_or(0);
            answering.reply = if len == 0 {
                Vec::new()
            } else {
                encoded
            };

            len
        })
    })?;
    linker.func_wrap("aethereal", "aethereal_reply_read", |mut caller: Caller<'_, Lending>, at: u32| {
        let bytes = answer(&mut caller, |answering| mem::take(&mut answering.reply))?;
        write_guest(&mut caller, at, &bytes)
    })?;

    Ok(())
}

/// Links the calls out that read and put blobs, and that read a refusal's fault, into `linker`.
pub(super) fn blobs_out(linker: &mut Linker<Lending>) -> wasmtime::Result<()> {
    linker.func_wrap(
        "aethereal",
        "aethereal_blob_len",
        |mut caller: Caller<'_, Lending>, engine: u32, bits: u64| {
            answer(&mut caller, |answering| {
                let blob = answering.blob(BlobId::new(engine, bits));
                blob.map_or(u64::MAX, |bytes| u64::try_from(bytes.len()).unwrap_or(u64::MAX))
            })
        },
    )?;
    linker.func_wrap(
        "aethereal",
        "aethereal_blob_read",
        |mut caller: Caller<'_, Lending>, engine: u32, bits: u64, at: u32| {
            let bytes = answer(&mut caller, |answering| answering.blob(BlobId::new(engine, bits)).map(<[u8]>::to_vec))?;
            write_guest(&mut caller, at, &bytes.unwrap_or_default())
        },
    )?;
    linker.func_wrap(
        "aethereal",
        "aethereal_blob_hash",
        |mut caller: Caller<'_, Lending>, engine: u32, bits: u64, at: u32| {
            let hash = answer(&mut caller, |answering| answering.hash(BlobId::new(engine, bits)))?;
            let Some(hash) = hash else {
                return Ok(0);
            };
            write_guest(&mut caller, at, &hash.bytes())?;

            Ok(1)
        },
    )?;
    linker.func_wrap("aethereal", "aethereal_put", |mut caller: Caller<'_, Lending>, at: u32, len: u32, id: u32| {
        let bytes = guest_bytes_kept(&mut caller, Span { at, len })?;
        let put =
            answer(&mut caller, |answering| bytes.ok_or(Refused::NotMade).and_then(|bytes| answering.put(bytes)))?;

        write_put(&mut caller, put, id)
    })?;
    // Text is checked once, here, as the host copies it out of the guest, and kept as text (ADR-0062).
    linker.func_wrap(
        "aethereal",
        "aethereal_put_utf8",
        |mut caller: Caller<'_, Lending>, at: u32, len: u32, id: u32| {
            let bytes = guest_bytes_kept(&mut caller, Span { at, len })?;
            let put = answer(&mut caller, |answering| {
                bytes.ok_or(Refused::NotMade).and_then(|bytes| answering.put_utf8(bytes))
            })?;

            write_put(&mut caller, put, id)
        },
    )?;
    linker.func_wrap("aethereal", "aethereal_refusal", |mut caller: Caller<'_, Lending>, at: u32| {
        let fault =
            answer(&mut caller, |answering| answering.given.births.back().and_then(|(_, birth)| birth.fault()))?;
        let Some(fault) = fault else {
            return Ok(());
        };
        let mut bytes = Vec::with_capacity(records::fault_len(&fault));
        records::write_fault(&mut bytes, &fault);

        write_guest(&mut caller, at, &bytes)
    })?;

    Ok(())
}

/// Writes the id of the blob a put made at `id` in the guest's memory and answers zero, or answers why it was refused.
fn write_put(caller: &mut Caller<'_, Lending>, put: Result<BlobId, Refused>, id: u32) -> wasmtime::Result<u64> {
    let put = match put {
        Ok(blob) => blob,
        Err(refused) => return Ok(refusal(&refused)),
    };
    let mut written = [0u8; 12];
    written[..4].copy_from_slice(&put.engine().to_le_bytes());
    written[4..].copy_from_slice(&put.bits().to_le_bytes());
    write_guest(caller, id, &written)?;

    Ok(0)
}

/// Answers a call out with `answer`, from what the call under way was lent. A call out made with nothing lent, which
/// only a call the host does not lend to makes, traps the guest.
pub(super) fn answer<R>(
    caller: &mut Caller<'_, Lending>,
    answer: impl FnOnce(&mut Answering<'_>) -> R,
) -> wasmtime::Result<R> {
    let (mut answering, _) = lent(caller)?;
    // SAFETY: `During` holds a pointer to the `Answering` its call lent, which lives on the stack of
    // `Instance::lending`, and is set back to `Between` before that returns. The guest's call out runs within that
    // call, on its thread, and nothing else reaches the `Answering` while it runs.
    let answering = unsafe { answering.as_mut() };

    Ok(answer(answering))
}

/// Answers a call out with `answer`, from what the call under way was lent and the bytes `span` says lie in the
/// memory of the guest that makes it, read where they lie, as [`answer`] does: none when they lie outside it. Nothing
/// is copied out, so a call out that is answered this way allocates nothing.
pub(super) fn answer_reading<R>(
    caller: &mut Caller<'_, Lending>,
    span: Span,
    answer: impl FnOnce(&mut Answering<'_>, Option<&[u8]>) -> R,
) -> wasmtime::Result<R> {
    let (mut answering, memory) = lent(caller)?;
    // SAFETY: as in `answer`: `During` holds a pointer to the `Answering` its call lent, which lives on the stack of
    // `Instance::lending` for the call, on this thread, and nothing else reaches it while the guest's call out runs.
    // The guest's memory is the store's, apart from what it lends.
    let answering = unsafe { answering.as_mut() };

    Ok(answer(answering, lying(memory.data(&*caller), span)))
}

/// What the call under way was lent to answer a call out with, and the memory of the guest that makes it. A call out
/// made with nothing lent, which only a call the host does not lend to makes, traps the guest.
pub(super) fn lent(caller: &Caller<'_, Lending>) -> wasmtime::Result<(NonNull<Answering<'static>>, Memory)> {
    let Lending::During { answering, memory } = *caller.data() else {
        return Err(wasmtime::Error::msg("a call out made outside a call that answers one"));
    };

    Ok((answering, memory))
}

/// Writes `bytes` at `at` in the memory of the guest that makes a call out.
pub(super) fn write_guest(caller: &mut Caller<'_, Lending>, at: u32, bytes: &[u8]) -> wasmtime::Result<()> {
    let (_, memory) = lent(caller)?;

    memory.write(caller, usize::try_from(at).unwrap_or(usize::MAX), bytes).map_err(wasmtime::Error::from)
}

/// The bytes `span` says lie in the memory of the guest that makes a call out: nothing when they lie outside it.
pub(super) fn guest_bytes(caller: &mut Caller<'_, Lending>, span: Span) -> Option<Vec<u8>> {
    let (_, memory) = lent(caller).ok()?;

    lying(memory.data(&*caller), span).map(<[u8]>::to_vec)
}

/// The bytes `span` says lie in the memory of the guest that makes a call out, copied into a buffer taken from those
/// the actor whose call it is keeps, to put: so a guest's buffers are reused as a native actor's are (ADR-0042).
/// Nothing when they lie outside its memory, and then no buffer is taken.
pub(super) fn guest_bytes_kept(caller: &mut Caller<'_, Lending>, span: Span) -> wasmtime::Result<Option<Vec<u8>>> {
    let (_, memory) = lent(caller)?;
    let Some(room) = lying(memory.data(&*caller), span).map(<[u8]>::len) else {
        return Ok(None);
    };
    let mut buffer = answer(caller, |answering| answering.buffer(room))?;
    if let Some(bytes) = lying(memory.data(&*caller), span) {
        buffer.extend_from_slice(bytes);
    }

    Ok(Some(buffer))
}

/// Makes `call` into the instance whose store is `store` and memory `memory`, its calls out answered from `answering`
/// and `memory` for its length.
pub(super) fn lending<R>(
    (store, memory): (&mut Store<Lending>, Memory),
    answering: &mut Answering<'_>,
    call: impl FnOnce(&mut Store<Lending>) -> R,
) -> R {
    *store.data_mut() = Lending::During { answering: NonNull::from(answering).cast(), memory };
    let called = call(store);
    *store.data_mut() = Lending::Between;

    called
}
