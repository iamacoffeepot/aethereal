//! What the store's tools take and answer: the store's own asks, which its crate builds with no tools.

use crate::{CheckIn, ListStored, Pin, Stored, StoredBinary, Unpin};
use aethereal_tools::{Done, ToolSpec};

impl ToolSpec for CheckIn {
    const NAME: &'static str = "check_in";
    const DOC: &'static str = "Copies a file into the store and names it. Called from a Claude session, the file is \
        one the session put directly in its drop box, `/session/drop`, named by its path there, such as \
        `/session/drop/engine`; a link there is not followed. Otherwise it is at a path on the hub's machine. The \
        name pointed at it is 1 to 128 of ASCII letters, digits, `_`, `-`, and `.`, and not the 64 lowercase \
        hexadecimal digits that spell a hash. Answers the BLAKE3 hash of its bytes, how many bytes it holds, and \
        whether they were not already stored. A name checked in again moves to the newer bytes.";
    type Input = Self;
    type Output = StoredBinary;
}

impl ToolSpec for ListStored {
    const NAME: &'static str = "list_stored";
    const DOC: &'static str = "Lists binaries in the store, the last checked in first, up to `limit` (20 when left \
        out), after passing over `skip` of them, and says how many more there are after those as `omitted`. `show` is \
        `Kept` for entries that have a name, are pinned, or are held by an engine (when left out), or `All` for every \
        entry in the store. Each entry has its hash, names, byte length, pin flag, and hold flag.";
    type Input = Self;
    type Output = Stored;
}

impl ToolSpec for Pin {
    const NAME: &'static str = "pin";
    const DOC: &'static str = "Keeps a stored binary, by a name or its 64-digit hash, from being pruned until it is \
        unpinned. A name pins the bytes it points at now, which stay pinned when the name moves to newer ones.";
    type Input = Self;
    type Output = Done;
}

impl ToolSpec for Unpin {
    const NAME: &'static str = "unpin";
    const DOC: &'static str = "Clears the pin of a stored binary, by a name or its 64-digit hash. Its names and the \
        engines that hold it still keep it.";
    type Input = Self;
    type Output = Done;
}
