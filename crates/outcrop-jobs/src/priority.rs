//! How important the system takes the workers to be, next to the other threads of the game.
//!
//! A frame waits for more than the main thread: the graphics driver and the GPU's answer need a
//! core too, for a moment, right then. A burst of jobs that holds all cores makes them wait.

use std::io;
use std::sync::Once;

/// Puts the calling thread behind threads that were left as they are. Where the system refuses,
/// the thread goes on as it was, and the log says so once.
pub(crate) fn lower() {
    static LOGGED: Once = Once::new();
    if let Err(error) = system::lower() {
        LOGGED.call_once(|| {
            tracing::warn!("the workers cannot run behind the main thread: {error}");
        });
    }
}

#[cfg(target_os = "macos")]
mod system {
    use super::io;

    /// The class that threads have anyway, and a place in it behind those that say nothing. That
    /// kept bursts of jobs out of the frames as well as the next class down, "utility", did. But
    /// a whole class down the workers are behind every other program too: with all cores busy, a
    /// new world took 2.4 s instead of 0.9. A place of -1 did nothing.
    const CLASS: libc::qos_class_t = libc::qos_class_t::QOS_CLASS_DEFAULT;
    pub(super) const PLACE: i32 = -5;

    #[allow(unsafe_code)]
    pub(super) fn lower() -> io::Result<()> {
        // SAFETY: Takes two numbers and no pointer, and changes only the calling thread.
        match unsafe { libc::pthread_set_qos_class_self_np(CLASS, PLACE) } {
            0 => Ok(()),
            error => Err(io::Error::from_raw_os_error(error)),
        }
    }
}

#[cfg(target_os = "linux")]
mod system {
    use super::io;

    /// About a third of the share of a thread at 0 when both want the same core, so the workers
    /// are late on a busy machine but always get on.
    pub(super) const NICE: i32 = 5;

    /// Linux counts niceness per thread, and "this process" is the calling thread there.
    pub(super) fn lower() -> io::Result<()> {
        // Added to what the game was started with, which only the administrator may go below.
        rustix::process::nice(NICE)?;
        Ok(())
    }
}

#[cfg(windows)]
mod system {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
    };

    use super::io;

    #[allow(unsafe_code)]
    pub(super) fn lower() -> io::Result<()> {
        // SAFETY: `GetCurrentThread` gives a constant that stands for the calling thread, which is
        // valid as long as that runs and needs no closing. The other argument is a number.
        let done = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
        if done == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
mod system {
    use super::io;

    pub(super) fn lower() -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux", windows)))]
mod tests {
    use std::sync::mpsc::channel;
    use std::sync::{Arc, Barrier};
    use std::time::Duration;

    use crate::JobPool;

    /// Of the calling thread, as the system has it. Less is behind more.
    #[cfg(target_os = "macos")]
    #[allow(unsafe_code)]
    fn priority() -> i32 {
        let mut class = libc::qos_class_t::QOS_CLASS_UNSPECIFIED;
        let mut place = 0;
        // SAFETY: Both pointers are to variables that outlive the call, the thread is the one that
        // runs, and the enum has every class of the system's header.
        let error = unsafe {
            let this = libc::pthread_self();
            libc::pthread_get_qos_class_np(this, &raw mut class, &raw mut place)
        };
        assert_eq!(error, 0);
        place
    }

    #[cfg(target_os = "linux")]
    fn priority() -> i32 {
        -rustix::process::getpriority_process(None).unwrap()
    }

    #[cfg(windows)]
    #[allow(unsafe_code)]
    fn priority() -> i32 {
        use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadPriority};
        // SAFETY: As in `lower`.
        unsafe { GetThreadPriority(GetCurrentThread()) }
    }

    #[test]
    fn all_workers_but_the_first_run_behind_whoever_started_the_pool() {
        #[cfg(target_os = "macos")]
        let lower = super::system::PLACE;
        #[cfg(target_os = "linux")]
        let lower = -super::system::NICE;
        #[cfg(windows)]
        let lower = windows_sys::Win32::System::Threading::THREAD_PRIORITY_BELOW_NORMAL;

        let before = priority();
        let pool = JobPool::new(4).unwrap();
        let kind = pool.kind("test", 4);
        let (sender, results) = channel();
        // Each job keeps its worker until all four have one.
        let all = Arc::new(Barrier::new(4));
        for _ in 0..4 {
            let (sender, all) = (sender.clone(), Arc::clone(&all));
            pool.spawn(kind, 0, move |_| {
                all.wait();
                sender.send(priority() - before).unwrap();
            });
        }
        let long = Duration::from_secs(20);
        let mut found: Vec<_> = (0..4)
            .map(|_| results.recv_timeout(long).unwrap())
            .collect();
        found.sort_unstable();
        assert_eq!(found, [lower, lower, lower, 0]);
        assert_eq!(priority(), before, "only the workers");
    }
}
