//! Crash supervisor: the first process only starts the bar as a child and
//! waits. If the bar ends any other way than a clean quit it is started
//! again, unless it keeps failing, in which case the supervisor gives up
//! rather than loop.

use std::process::Command;
use std::time::{Duration, Instant};

/// More restarts than this inside [`WINDOW`] means something is wrong that
/// restarting will not fix.
const MAX_RESTARTS: usize = 5;
const WINDOW: Duration = Duration::from_secs(120);
/// Pause before a restart, so a bar that dies at once does not spin.
const PAUSE: Duration = Duration::from_millis(800);

/// The argument that marks the supervised bar process.
pub const CHILD_FLAG: &str = "--child";

/// Whether to restart after a failure at `now`, given when the earlier
/// restarts happened. Old entries are dropped; a restart is recorded.
pub fn allow_restart(history: &mut Vec<Instant>, now: Instant) -> bool {
    history.retain(|at| now.duration_since(*at) < WINDOW);
    if history.len() >= MAX_RESTARTS {
        return false;
    }
    history.push(now);
    true
}

/// Run the bar under supervision. Returns the exit code to end with.
pub fn run(args: &[String]) -> Result<i32, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut history = Vec::new();
    loop {
        let mut child = Command::new(&exe)
            .arg(CHILD_FLAG)
            .args(args)
            .spawn()
            .map_err(|e| e.to_string())?;
        // From here the supervisor only waits: what it used to start the
        // bar goes back to Windows.
        crate::bar::give_back_idle_memory();
        let status = child.wait().map_err(|e| e.to_string())?;
        // A clean quit (the quit command, or the session ending) ends both.
        if status.success() {
            return Ok(0);
        }
        if !allow_restart(&mut history, Instant::now()) {
            eprintln!("crest-island: the bar keeps failing; not restarting it again");
            return Ok(status.code().unwrap_or(1));
        }
        std::thread::sleep(PAUSE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restarts_are_capped_within_the_window_and_allowed_again_later() {
        let start = Instant::now();
        let mut history = Vec::new();
        for i in 0..MAX_RESTARTS {
            assert!(allow_restart(
                &mut history,
                start + Duration::from_secs(i as u64)
            ));
        }
        assert!(!allow_restart(
            &mut history,
            start + Duration::from_secs(10)
        ));
        // Once the early failures are old, restarting is allowed again.
        assert!(allow_restart(
            &mut history,
            start + WINDOW + Duration::from_secs(3)
        ));
    }
}
