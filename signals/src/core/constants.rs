//! Port of `src/core/constants.ts` (Solid 2.0.4). Flag bits keep their names and values.
#![allow(dead_code)]
pub const REACTIVE_NONE: u32 = 0;
pub const REACTIVE_CHECK: u32 = 1 << 0;
pub const REACTIVE_DIRTY: u32 = 1 << 1;
pub const REACTIVE_RECOMPUTING_DEPS: u32 = 1 << 2;
pub const REACTIVE_IN_HEAP: u32 = 1 << 3;
pub const REACTIVE_IN_HEAP_HEIGHT: u32 = 1 << 4;
pub const REACTIVE_ZOMBIE: u32 = 1 << 5;
pub const REACTIVE_DISPOSED: u32 = 1 << 6;
pub const REACTIVE_JOINED: u32 = 1 << 7;
pub const REACTIVE_SNAPSHOT_STALE: u32 = 1 << 8;
pub const REACTIVE_LAZY: u32 = 1 << 9;
pub const REACTIVE_MANUAL_WRITE: u32 = 1 << 10;
pub const REACTIVE_FRAME_READ: u32 = 1 << 11;
pub const REACTIVE_MISSED_WAKE: u32 = 1 << 12;
pub const REACTIVE_REASK: u32 = 1 << 13;
pub const REACTIVE_STAGED_READ: u32 = 1 << 14;
pub const REACTIVE_PROBED: u32 = 1 << 15;
pub const REACTIVE_LANE_DIRTY: u32 = 1 << 16;
pub const REACTIVE_LANE_READ: u32 = 1 << 17;
pub const REACTIVE_SCREEN_READ: u32 = 1 << 18;
pub const REACTIVE_PROBE_UNANSWERED: u32 = 1 << 19;
pub const REACTIVE_WINDOW: u32 = 1 << 21;
pub const REACTIVE_AHEAD: u32 = 1 << 20;
pub const REACTIVE_RELEASE_AFTER: u32 = 1 << 22;
pub const REACTIVE_OWNER_READS: u32 = 1 << 23;
pub const WINDOW_KINDS: u32 = 24;
pub const CONFIG_OWNED_WRITE: u32 = 1 << 0;
pub const CONFIG_NO_SNAPSHOT: u32 = 1 << 1;
pub const CONFIG_TRANSPARENT: u32 = 1 << 2;
pub const CONFIG_IN_SNAPSHOT_SCOPE: u32 = 1 << 3;
pub const CONFIG_CHILDREN_FORBIDDEN: u32 = 1 << 4;
pub const CONFIG_AUTO_DISPOSE: u32 = 1 << 5;
pub const CONFIG_SYNC: u32 = 1 << 6;
pub const CONFIG_STAGED: u32 = 1 << 7;
pub const CONFIG_HELD: u32 = 1 << 8;
pub const CONFIG_HELD_FRAME: u32 = 1 << 20;
pub const CONFIG_INPUTS_PUBLISHED: u32 = 1 << 10;
pub const CONFIG_OVERRIDE: u32 = 1 << 11;
pub const CONFIG_SLOT_NODE: u32 = 1 << 12;
pub const CONFIG_MANUAL_WRITE: u32 = 1 << 18;
pub const CONFIG_STAGED_ERROR: u32 = 1 << 21;
pub const CONFIG_GUESS: u32 = 1 << 13;
pub const CONFIG_VERDICT: u32 = 1 << 15;
pub const CONFIG_REDERIVE: u32 = 1 << 14;
pub const CONFIG_LAGS: u32 = 1 << 19;
pub const CONFIG_AUTHORITATIVE: u32 = 1 << 17;
pub const CONFIG_HAS_SNAPSHOT: u32 = 1 << 9;
pub const CONFIG_FRESH_READ: u32 = 1 << 16;
pub const CONFIG_PROMOTED: u32 = 1 << 22;
pub const CONFIG_PLUMBING: u32 = 1 << 25;
pub const CONFIG_WIDE: u32 = 1 << 26;
pub const CONFIG_SUPERSEDES: u32 = 1 << 27;
pub const CONFIG_KEY_BAG: u32 = 1 << 28;
pub const CONFIG_FRAME: u32 = 1 << 23;
pub const CONFIG_MOUNT_AHEAD: u32 = 1 << 24;
pub const CONFIG_ASYNC: u32 = 1 << 29;
pub const CONFIG_OWN_PROBE: u32 = REACTIVE_WINDOW << 9;
pub const CONFIG_AHEAD: u32 = REACTIVE_AHEAD << 11;
pub const STATUS_NONE: u32 = 0;
pub const STATUS_PENDING: u32 = 1 << 0;
pub const STATUS_ERROR: u32 = 1 << 1;
pub const STATUS_UNINITIALIZED: u32 = 1 << 2;
pub const STATUS_NO_VALUE: u32 = 1 << 3;
pub const CAUGHT_REARMED: u32 = 2;
pub const EFFECT_PURE: u32 = 0;
pub const EFFECT_RENDER: u32 = 1;
pub const EFFECT_USER: u32 = 2;
pub const EFFECT_TRACKED: u32 = 3;
// NOT_PENDING = {}  (ported where it is used)
// NO_SNAPSHOT = {}  (ported where it is used)
// SUPPORTS_PROXY = typeof Proxy === "function"  (ported where it is used)
// defaultContext = {}  (ported where it is used)
// NewSet = Set  (ported where it is used)
// EVENT_HANDLER_READ = "an event handler expression"  (ported where it is used)

port::thread_local! {
    static REFRESH_: port::Symbol = port::Symbol::new(Some("refresh"));
}
/// `$REFRESH = Symbol("refresh")`: the key a refreshable answers with its node (a store proxy: its family's
/// projection node)
#[allow(non_snake_case)]
pub fn REFRESH() -> port::Symbol { REFRESH_.with(|s| s.clone()) }
/// `$REFRESH` as a property key
#[allow(non_snake_case)]
pub fn REFRESH_KEY() -> port::PropertyKey { port::PropertyKey::sym(&REFRESH()) }
