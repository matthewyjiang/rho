//! The system calls a sandboxed command can't make: those that reach the
//! host past the namespaces `bwrap` gives it. For the kernel's filter machine
//! (`seccomp(2)`), which goes through them at each call.

use libc::{
    BPF_ABS, BPF_JEQ, BPF_JGE, BPF_JMP, BPF_K, BPF_LD, BPF_RET, BPF_W, SECCOMP_RET_ALLOW,
    SECCOMP_RET_ERRNO, SECCOMP_RET_KILL_PROCESS,
};

/// How the kernel names the processor whose calls the numbers below are.
#[cfg(target_arch = "x86_64")]
const ARCH: u32 = 0xc000_003e;
#[cfg(target_arch = "aarch64")]
const ARCH: u32 = 0xc000_00b7;

/// Where x86-64's second set of numbers for the same calls starts (x32). No
/// other processor has any this high.
const OTHER_NUMBERS: u32 = 0x4000_0000;

/// Where `struct seccomp_data` has what is looked at.
const NUMBER: u32 = 0;
const PROCESSOR: u32 = 4;
/// The lower half of the first argument, all the kernel reads of an `int`.
const FIRST_ARGUMENT: u32 = 16;
const SECOND_ARGUMENT: u32 = 24;

/// Since Linux 6.19; `libc` doesn't have it.
const F_SETDELEG: u32 = 1040;

const REFUSED: [libc::c_long; 6] = [
    // Opens sockets, and more, without a call this could look at.
    libc::SYS_io_uring_setup,
    libc::SYS_io_uring_enter,
    libc::SYS_io_uring_register,
    // Reach the keys of the session Rho runs in.
    libc::SYS_add_key,
    libc::SYS_request_key,
    libc::SYS_keyctl,
];

/// The program, as `bwrap` reads it.
pub(super) fn program() -> Vec<u8> {
    let load = |offset| (BPF_LD | BPF_W | BPF_ABS, 0, 0, offset);
    let answer = |answer| (BPF_RET | BPF_K, 0, 0, answer);
    let refuse = answer(SECCOMP_RET_ERRNO | libc::EPERM as u32);
    // Goes on with the next line if so, else with the one after it.
    let is = |value| (BPF_JMP | BPF_JEQ | BPF_K, 0, 1, value);
    let is_not = |value| (BPF_JMP | BPF_JEQ | BPF_K, 1, 0, value);
    let mut lines = vec![
        load(PROCESSOR),
        is_not(ARCH),
        answer(SECCOMP_RET_KILL_PROCESS),
        load(NUMBER),
        (BPF_JMP | BPF_JGE | BPF_K, 0, 1, OTHER_NUMBERS),
        refuse,
    ];
    for call in REFUSED {
        lines.extend([is(call as u32), refuse]);
    }
    // Each of these makes whoever wants to write a file wait for its holder, as
    // Git on the host for a project's branch.
    lines.extend([
        (BPF_JMP | BPF_JEQ | BPF_K, 0, 6, libc::SYS_fcntl as u32),
        load(SECOND_ARGUMENT),
        is(libc::F_SETLEASE as u32),
        refuse,
        is(F_SETDELEG),
        refuse,
        load(NUMBER),
    ]);
    // Some kinds of socket know no namespace. Internet ones do, and those with
    // a path reach only what the sandbox shows, which has none.
    lines.extend([
        is_not(libc::SYS_socket as u32),
        answer(SECCOMP_RET_ALLOW),
        load(FIRST_ARGUMENT),
    ]);
    for family in [libc::AF_UNIX, libc::AF_INET, libc::AF_INET6] {
        lines.extend([is(family as u32), answer(SECCOMP_RET_ALLOW)]);
    }
    lines.push(refuse);
    let line = |(code, then, or_else, value): (u32, u8, u8, u32)| {
        let [a, b] = (code as u16).to_ne_bytes();
        let [c, d, e, f] = value.to_ne_bytes();
        [a, b, then, or_else, c, d, e, f]
    };
    lines.into_iter().flat_map(line).collect()
}
