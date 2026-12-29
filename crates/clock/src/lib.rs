//! Loaded into a game with `LD_PRELOAD`. While Claude thinks, the game is frozen; this library
//! takes the frozen time off every clock, so that the game never sees a jump.
//!
//! The total frozen time, in nanoseconds, stands in the file that `SEYIR_CLOCK` names. It only
//! changes while the game is frozen, so the game cannot read it half-way through a change.
//!
//! A deadline that the game works out from a shifted clock is in the past for the kernel. The
//! functions that take such a deadline are therefore wrapped too, and add the frozen time back.
#![allow(clippy::missing_safety_doc)]

use libc::{c_int, c_long, c_void, clockid_t, itimerspec, time_t, timespec, timeval};
use std::mem::transmute;
use std::sync::atomic::{AtomicI64, AtomicPtr, Ordering::*};

const SECOND: i64 = 1_000_000_000;
static ZERO: AtomicI64 = AtomicI64::new(0);
static FROZEN: AtomicPtr<AtomicI64> = AtomicPtr::new(std::ptr::null_mut());

#[used]
#[unsafe(link_section = ".init_array")]
static START: extern "C" fn() = {
    extern "C" fn start() {
        unsafe {
            let path = libc::getenv(c"SEYIR_CLOCK".as_ptr());
            if path.is_null() {
                return;
            }
            let fd = libc::open(path, libc::O_RDONLY | libc::O_CLOEXEC);
            if fd < 0 {
                return;
            }
            let at = libc::mmap(std::ptr::null_mut(), 8, libc::PROT_READ, libc::MAP_SHARED, fd, 0);
            libc::close(fd);
            if at != libc::MAP_FAILED {
                FROZEN.store(at.cast(), Release);
            }
        }
    }
    start
};

fn frozen() -> i64 {
    let at = FROZEN.load(Acquire);
    if at.is_null() { ZERO.load(Relaxed) } else { unsafe { (*at).load(Relaxed) } }
}

/// Clocks that go on while a process is frozen. Processor-time clocks stand still by themselves.
fn runs(clock: clockid_t) -> bool {
    matches!(clock, 0 | 1 | 4..=7)
}

fn shift(t: timespec, by: i64) -> timespec {
    let n = t.tv_nsec + by % SECOND;
    timespec { tv_sec: t.tv_sec + by / SECOND + n.div_euclid(SECOND), tv_nsec: n.rem_euclid(SECOND) }
}

unsafe fn later(t: *const timespec) -> timespec {
    shift(unsafe { *t }, frozen())
}

/// The next definition of a function. The version matters for `pthread_cond_timedwait`, of which
/// glibc still holds an old one with another layout.
macro_rules! real {
    ($name:literal, $version:expr, $type:ty) => {{
        static AT: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
        let mut at = AT.load(Acquire);
        if at.is_null() {
            let version: Option<&std::ffi::CStr> = $version;
            unsafe {
                if let Some(v) = version {
                    at = libc::dlvsym(libc::RTLD_NEXT, $name.as_ptr(), v.as_ptr());
                }
                if at.is_null() {
                    at = libc::dlsym(libc::RTLD_NEXT, $name.as_ptr());
                }
                if at.is_null() {
                    libc::abort();
                }
            }
            AT.store(at, Release);
        }
        unsafe { transmute::<*mut c_void, $type>(at) }
    }};
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn clock_gettime(clock: clockid_t, to: *mut timespec) -> c_int {
    let f = real!(c"clock_gettime", None, unsafe extern "C" fn(clockid_t, *mut timespec) -> c_int);
    unsafe {
        let r = f(clock, to);
        if r == 0 && runs(clock) {
            *to = shift(*to, -frozen());
        }
        r
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn gettimeofday(to: *mut timeval, zone: *mut c_void) -> c_int {
    let f = real!(c"gettimeofday", None, unsafe extern "C" fn(*mut timeval, *mut c_void) -> c_int);
    unsafe {
        let r = f(to, zone);
        if r == 0 && !to.is_null() {
            let t = shift(timespec { tv_sec: (*to).tv_sec, tv_nsec: (*to).tv_usec * 1000 }, -frozen());
            *to = timeval { tv_sec: t.tv_sec, tv_usec: t.tv_nsec / 1000 };
        }
        r
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn time(to: *mut time_t) -> time_t {
    let mut t = timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe {
        clock_gettime(libc::CLOCK_REALTIME, &mut t);
        if !to.is_null() {
            *to = t.tv_sec;
        }
    }
    t.tv_sec
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn clock_nanosleep(
    clock: clockid_t,
    flags: c_int,
    until: *const timespec,
    left: *mut timespec,
) -> c_int {
    type F = unsafe extern "C" fn(clockid_t, c_int, *const timespec, *mut timespec) -> c_int;
    let f = real!(c"clock_nanosleep", None, F);
    unsafe {
        if flags & libc::TIMER_ABSTIME != 0 && runs(clock) && !until.is_null() {
            return f(clock, flags, &later(until), left);
        }
        f(clock, flags, until, left)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pthread_cond_timedwait(
    cond: *mut c_void,
    mutex: *mut c_void,
    until: *const timespec,
) -> c_int {
    type F = unsafe extern "C" fn(*mut c_void, *mut c_void, *const timespec) -> c_int;
    let f = real!(c"pthread_cond_timedwait", Some(c"GLIBC_2.3.2"), F);
    unsafe { f(cond, mutex, &later(until)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pthread_cond_clockwait(
    cond: *mut c_void,
    mutex: *mut c_void,
    clock: clockid_t,
    until: *const timespec,
) -> c_int {
    type F = unsafe extern "C" fn(*mut c_void, *mut c_void, clockid_t, *const timespec) -> c_int;
    let f = real!(c"pthread_cond_clockwait", None, F);
    unsafe { f(cond, mutex, clock, &later(until)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pthread_mutex_timedlock(m: *mut c_void, until: *const timespec) -> c_int {
    type F = unsafe extern "C" fn(*mut c_void, *const timespec) -> c_int;
    let f = real!(c"pthread_mutex_timedlock", None, F);
    unsafe { f(m, &later(until)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sem_timedwait(s: *mut c_void, until: *const timespec) -> c_int {
    type F = unsafe extern "C" fn(*mut c_void, *const timespec) -> c_int;
    let f = real!(c"sem_timedwait", None, F);
    unsafe { f(s, &later(until)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sem_clockwait(s: *mut c_void, clock: clockid_t, until: *const timespec) -> c_int {
    type F = unsafe extern "C" fn(*mut c_void, clockid_t, *const timespec) -> c_int;
    let f = real!(c"sem_clockwait", None, F);
    unsafe { f(s, clock, &later(until)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn timerfd_settime(
    fd: c_int,
    flags: c_int,
    new: *const itimerspec,
    old: *mut itimerspec,
) -> c_int {
    type F = unsafe extern "C" fn(c_int, c_int, *const itimerspec, *mut itimerspec) -> c_int;
    let f = real!(c"timerfd_settime", None, F);
    unsafe {
        // Zero means "switch the timer off", not a moment.
        if flags & libc::TFD_TIMER_ABSTIME != 0
            && !new.is_null()
            && ((*new).it_value.tv_sec != 0 || (*new).it_value.tv_nsec != 0)
        {
            let moved = itimerspec { it_interval: (*new).it_interval, it_value: later(&(*new).it_value) };
            return f(fd, flags, &moved, old);
        }
        f(fd, flags, new, old)
    }
}

/// Rust's standard library waits on a futex with a deadline through this function. It is variadic
/// in C; on x86-64 and arm64 whole-number arguments arrive the same way in a fixed list.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn syscall(
    n: c_long,
    a: c_long,
    b: c_long,
    c: c_long,
    d: c_long,
    e: c_long,
    f: c_long,
) -> c_long {
    type F = unsafe extern "C" fn(c_long, c_long, c_long, c_long, c_long, c_long, c_long) -> c_long;
    let real = real!(c"syscall", None, F);
    unsafe {
        let command = b as c_int & !(libc::FUTEX_PRIVATE_FLAG | libc::FUTEX_CLOCK_REALTIME);
        if n == libc::SYS_futex && command == libc::FUTEX_WAIT_BITSET && d != 0 {
            let until = later(d as *const timespec);
            return real(n, a, b, c, &until as *const timespec as c_long, e, f);
        }
        real(n, a, b, c, d, e, f)
    }
}
