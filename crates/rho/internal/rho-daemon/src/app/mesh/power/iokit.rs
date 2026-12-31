//! The machine going to sleep, as IOKit's system power notifications say:
//! `kIOMessageSystemWillSleep` before, which the machine waits on until it
//! is acknowledged (`IOAllowPowerChange`), for up to 30 seconds, and
//! `kIOMessageSystemHasPoweredOn` after waking. The notifications arrive on
//! a run loop, on a thread of their own.

use std::{
    ffi::c_void,
    sync::atomic::{AtomicU32, Ordering},
};

use core_foundation_sys::runloop::{
    kCFRunLoopCommonModes, CFRunLoopAddSource, CFRunLoopGetCurrent, CFRunLoopRun,
    CFRunLoopSourceRef,
};
use tokio::runtime::Handle;

use super::Sleeper;

/// `io_connect_t`, `io_object_t` and `io_service_t`: Mach ports.
type MachPort = u32;
type NotificationPort = *mut c_void;
type ServiceInterest = unsafe extern "C" fn(
    refcon: *mut c_void,
    service: MachPort,
    message_type: u32,
    message_argument: *mut c_void,
);

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IORegisterForSystemPower(
        refcon: *mut c_void,
        port: *mut NotificationPort,
        callback: ServiceInterest,
        notifier: *mut MachPort,
    ) -> MachPort;
    fn IONotificationPortGetRunLoopSource(port: NotificationPort) -> CFRunLoopSourceRef;
    fn IOAllowPowerChange(kernel_port: MachPort, notification_id: isize) -> i32;
}

/// `iokit_common_msg(0x270)`: may the machine sleep now, idle?
const CAN_SYSTEM_SLEEP: u32 = 0xE000_0270;
/// `iokit_common_msg(0x280)`: the machine is going to sleep.
const SYSTEM_WILL_SLEEP: u32 = 0xE000_0280;
/// `iokit_common_msg(0x300)`: the machine woke.
const SYSTEM_HAS_POWERED_ON: u32 = 0xE000_0300;

/// What the notification callback reaches, for the daemon's lifetime.
struct Watcher {
    sleeper: Sleeper,
    runtime: Handle,
    /// The root power domain's port, which acknowledges a notification;
    /// set before the run loop delivers any.
    root_port: AtomicU32,
}

/// Tells `sleeper`, running its goodbye on `runtime`, each time the
/// machine goes to sleep and wakes, for as long as the process runs.
pub(super) fn watch(sleeper: Sleeper, runtime: Handle) {
    let spawned = std::thread::Builder::new()
        .name("rho-power".to_owned())
        .spawn(move || run(sleeper, runtime));
    if let Err(error) = spawned {
        tracing::info!(target: "rho_coding_agent::app::mesh::power::iokit", %error, "linked machines won't hear when this machine goes to sleep");
    }
}

fn run(sleeper: Sleeper, runtime: Handle) {
    // Leaked: the callback may run until the process exits.
    let watcher: &'static Watcher = Box::leak(Box::new(Watcher {
        sleeper,
        runtime,
        root_port: AtomicU32::new(0),
    }));
    let mut port: NotificationPort = std::ptr::null_mut();
    let mut notifier: MachPort = 0;
    // SAFETY: the out-pointers are valid locals, and `refcon` points at a
    // `Watcher` that lives for the rest of the process, which
    // `on_power` alone reads.
    let root_port = unsafe {
        IORegisterForSystemPower(
            std::ptr::from_ref(watcher).cast_mut().cast(),
            &mut port,
            on_power,
            &mut notifier,
        )
    };
    if root_port == 0 {
        tracing::info!(target: "rho_coding_agent::app::mesh::power::iokit",
            "linked machines won't hear when this machine goes to sleep: IOKit refused to say"
        );
        return;
    }
    watcher.root_port.store(root_port, Ordering::Release);
    // SAFETY: `port` is the notification port IOKit just made, and the
    // source and run loop are this thread's, which runs it from here on.
    unsafe {
        let source = IONotificationPortGetRunLoopSource(port);
        CFRunLoopAddSource(CFRunLoopGetCurrent(), source, kCFRunLoopCommonModes);
        CFRunLoopRun();
    }
}

/// IOKit's notification `message_type`, for the `Watcher` at `refcon`.
unsafe extern "C" fn on_power(
    refcon: *mut c_void,
    _service: MachPort,
    message_type: u32,
    message_argument: *mut c_void,
) {
    // SAFETY: `refcon` is the leaked `Watcher` `run` registered.
    let watcher = unsafe { &*refcon.cast::<Watcher>() };
    match message_type {
        CAN_SYSTEM_SLEEP => allow(watcher, message_argument),
        SYSTEM_WILL_SLEEP => {
            watcher.runtime.block_on(watcher.sleeper.going_to_sleep());
            allow(watcher, message_argument);
        }
        SYSTEM_HAS_POWERED_ON => watcher.sleeper.woke(),
        _ => {}
    }
}

/// Lets the machine sleep, acknowledging the notification `argument`
/// names.
fn allow(watcher: &Watcher, argument: *mut c_void) {
    let root_port = watcher.root_port.load(Ordering::Acquire);
    // SAFETY: `root_port` is the port `IORegisterForSystemPower` answered,
    // and `argument` the notification id IOKit passed, as an integer.
    unsafe {
        IOAllowPowerChange(root_port, argument as isize);
    }
}
