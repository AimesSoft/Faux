use faux_native::program::run::{Bridge, Dispatch, play_linked};
use std::ffi::c_void;

unsafe extern "C" {
    fn region_entry(
        index: usize,
        context: *mut c_void,
        meter: *mut u64,
        site: *mut u64,
        world: Bridge,
        result: *mut u64,
        args: *const u64,
        activation: *const u64,
        metered: u64,
    ) -> u32;
    #[cfg(patch_capable)]
    fn alternate_region_entry(
        index: usize,
        context: *mut c_void,
        meter: *mut u64,
        site: *mut u64,
        world: Bridge,
        result: *mut u64,
        args: *const u64,
        activation: *const u64,
        metered: u64,
    ) -> u32;
}

fn run() -> Result<(), String> {
    let mut args = std::env::args().skip(1).peekable();
    let image: (&str, Dispatch) = (include_str!(env!("N6_LINKED")), region_entry);
    #[cfg(patch_capable)]
    let image = if args.next_if(|flag| flag == "--alternate").is_some() {
        (
            include_str!(env!("N6_ALTERNATE")),
            alternate_region_entry as Dispatch,
        )
    } else {
        image
    };
    let frames = args
        .next()
        .map(|value| value.parse().map_err(|_| "帧数不合法"))
        .transpose()?;
    if args.next().is_some() {
        return Err("多余的参数".into());
    }
    unsafe { play_linked(image.0, image.1, frames) }
}

fn main() {
    if let Err(error) = run() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
