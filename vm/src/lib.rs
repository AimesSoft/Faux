#![deny(unsafe_code)]
mod code;
pub mod extern_json;
pub mod count;
mod fits;
pub mod key;
pub mod load;
mod lower;
mod machine;
mod opt;
mod runtime;
pub mod save;
mod verify;
pub use code::{Code, PreparedCode, compile, compile_text, prepare_entries, verify, verify_text};
pub use load::{Budget, Passes, Report, cache_key, compile_beside, compile_cached, compile_cached_beside, compile_optimized, verify_optimized};
pub use machine::{
    BatchPayload, ExternHandler, Failure, HostRequest, MixedArgument, MixedCall, MixedCode, MixedCodeArg, MixedReturn, MixedContinuation,
    MixedEffect, MixedEntities, MixedEntry, MixedFrame, MixedLaunch, MixedLocation, MixedNative,
    MixedNativeContext, MixedNativeOutcome, MixedNativeResult, MixedNativeResume, MixedNativeWords, MixedOutcome,
    MixedQuery, MixedRegionContext, MixedRegionHost, MixedSession, MixedSnapshot, MixedVmContinuation, MixedVmOutcome,
    MixedWords, MixedWorld, Overlay, Run,
    Session, Simulation,
};
pub use runtime::World;
