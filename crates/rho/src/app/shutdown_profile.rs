//! Unmerged macOS diagnostic. Only the isolated MCP fixture creates the sink.
//! Resolve our own frame return addresses in-process. No dumps, arguments,
//! paths, register values, thread names or environment contents leave here.

use std::{
    collections::HashMap,
    ffi::CStr,
    fs::{File, OpenOptions},
    io::Write,
    mem::MaybeUninit,
    path::PathBuf,
    ptr,
    sync::OnceLock,
    time::{Duration, Instant},
};

static LOG: OnceLock<(Instant, File)> = OnceLock::new();

pub(super) fn begin() {
    let Some(owner) = std::env::var_os("RHO_TEST_OWNER_LOCK") else {
        return;
    };
    let profile = PathBuf::from(owner).with_file_name("mcp-shutdown-profile");
    let Ok(file) = OpenOptions::new().append(true).open(profile) else {
        return;
    };
    if LOG.set((Instant::now(), file)).is_err() {
        return;
    }
    note("sessions-stopped");
    let _ = std::thread::Builder::new().spawn(|| {
        let mut symbols = HashMap::new();
        loop {
            // Sample cadence only, independent of the signal, lock and wait protocol.
            std::thread::park_timeout(Duration::from_millis(250));
            sample(&mut symbols);
        }
    });
}

pub(super) fn note(label: &str) {
    if let Some((start, file)) = LOG.get() {
        let mut file = file;
        let _ = file.write_all(format!("{} {label}\n", start.elapsed().as_millis()).as_bytes());
    }
}

unsafe extern "C" {
    fn thread_get_state(thread: u32, flavor: i32, words: *mut u32, count: *mut u32) -> i32;
    fn mach_port_deallocate(task: u32, port: u32) -> i32;
    fn mach_vm_read_overwrite(task: u32, address: u64, size: u64, to: u64, read: *mut u64) -> i32;
}

fn sample(symbols: &mut HashMap<String, usize>) {
    let mut ports = ptr::null_mut();
    let mut count = 0;
    // SAFETY: only enumerate our own task. Each port and the out-of-line array
    // returned by task_threads are released below, including the sampler's.
    #[expect(
        deprecated,
        reason = "temporary CI-only self-profile using libc's Mach bindings"
    )]
    let task = unsafe { libc::mach_task_self() };
    let me = unsafe { libc::pthread_mach_thread_np(libc::pthread_self()) };
    if unsafe { libc::task_threads(task, &mut ports, &mut count) } != 0 || ports.is_null() {
        note("thread-list-unavailable");
        return;
    }
    let threads = unsafe { std::slice::from_raw_parts(ports, count as usize) };
    for &thread in threads {
        if thread != me {
            thread_sample(task, thread, symbols);
        }
        unsafe { mach_port_deallocate(task, thread) };
    }
    unsafe { libc::vm_deallocate(task, ports as usize, std::mem::size_of_val(threads)) };
}

fn thread_sample(task: u32, thread: u32, symbols: &mut HashMap<String, usize>) {
    let mut info = MaybeUninit::<libc::thread_basic_info>::uninit();
    let mut size = libc::THREAD_BASIC_INFO_COUNT;
    // SAFETY: flavor matches output layout. A thread can disappear between calls.
    if unsafe {
        libc::thread_info(
            thread,
            libc::THREAD_BASIC_INFO as u32,
            info.as_mut_ptr().cast(),
            &mut size,
        )
    } != 0
    {
        return;
    }
    let info = unsafe { info.assume_init() };
    let micros =
        |t: libc::time_value_t| i64::from(t.seconds) * 1_000_000 + i64::from(t.microseconds);
    let mut line = format!(
        "thread={thread} state={} user_us={} system_us={}",
        info.run_state,
        micros(info.user_time),
        micros(info.system_time)
    );
    // Darwin ARM_THREAD_STATE64: x0..28, frame pointer, link, sp, pc, cpsr/pad.
    let mut regs = [0_u64; 34];
    let mut words = 68;
    // SAFETY: 68 32-bit words, enough for one ARM_THREAD_STATE64 (flavor 6).
    if unsafe { thread_get_state(thread, 6, regs.as_mut_ptr().cast(), &mut words) } == 0 {
        let mut frame = regs[29];
        let sp = regs[31];
        let mut pcs = vec![regs[32], regs[30]];
        for _ in 0..48 {
            if frame < sp || !frame.is_multiple_of(16) {
                break;
            }
            let mut record = [0_u64; 2];
            let mut read = 0;
            // SAFETY: ask the kernel for this task's frame link and return PC
            // only. Never dereference a potentially stale frame pointer.
            let result = unsafe {
                mach_vm_read_overwrite(task, frame, 16, record.as_mut_ptr() as u64, &mut read)
            };
            if result != 0 || read != 16 {
                break;
            }
            pcs.push(record[1]);
            if record[0] <= frame {
                break;
            }
            frame = record[0];
        }
        for pc in pcs {
            let name = symbol(pc).unwrap_or_else(|| "unknown".to_owned());
            let next = symbols.len();
            let id = symbols.entry(name.clone()).or_insert_with(|| {
                note(&format!("sym={next} {name}"));
                next
            });
            line.push_str(&format!(" {id}"));
        }
    }
    note(&line);
}

fn symbol(pc: u64) -> Option<String> {
    let mut info = MaybeUninit::<libc::Dl_info>::uninit();
    // SAFETY: dladdr looks up a code location without executing it. Only use
    // the resolved symbol; discard the image name and addresses entirely.
    if unsafe { libc::dladdr((pc & 0x0000_ffff_ffff_ffff) as *const _, info.as_mut_ptr()) } == 0 {
        return None;
    }
    let name = unsafe { info.assume_init().dli_sname };
    if name.is_null() {
        return None;
    }
    let name = unsafe { CStr::from_ptr(name) }.to_str().ok()?;
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"_.$:".contains(&b))
    {
        return None;
    }
    Some(name.chars().take(320).collect())
}
