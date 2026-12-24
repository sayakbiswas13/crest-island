//! Battery state.
//! <https://learn.microsoft.com/windows/win32/api/winbase/ns-winbase-system_power_status>

use std::sync::mpsc::{channel, Sender};

use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

use crate::{Event, Out};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Battery {
    /// False on a machine without a battery.
    pub present: bool,
    /// 0..=100, `None` when Windows does not know.
    pub percent: Option<u8>,
    pub charging: bool,
    pub on_ac: bool,
    /// Seconds of battery left; `None` on mains power or while Windows has
    /// no estimate (`BatteryLifeTime` is then -1).
    pub seconds_left: Option<u32>,
}

/// Turn the raw status into [`Battery`]. Flag 128 = no system battery,
/// 8 = charging, 255 = unknown; percent 255 = unknown.
pub(crate) fn interpret(ac: u8, flag: u8, percent: u8, left: u32) -> Battery {
    let known = flag != 255;
    Battery {
        present: !(known && flag & 128 != 0),
        percent: (percent <= 100).then_some(percent),
        charging: known && flag & 8 != 0,
        on_ac: ac == 1,
        seconds_left: (left != u32::MAX && ac != 1).then_some(left),
    }
}

fn read() -> Option<Battery> {
    let mut s = SYSTEM_POWER_STATUS::default();
    // SAFETY: valid out pointer to a correctly sized struct.
    unsafe { GetSystemPowerStatus(&mut s) }.ok()?;
    Some(interpret(
        s.ACLineStatus,
        s.BatteryFlag,
        s.BatteryLifePercent,
        s.BatteryLifeTime,
    ))
}

pub(crate) fn start(out: Out) -> Sender<()> {
    let (tx, rx) = channel::<()>();
    std::thread::spawn(move || {
        let mut last = None;
        loop {
            let now = read();
            if now != last {
                if let Some(b) = now {
                    out.send(Event::Battery(b));
                }
                last = now;
            }
            if rx.recv().is_err() {
                return;
            }
        }
    });
    tx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_documented_flag_values() {
        let b = interpret(1, 8, 57, u32::MAX);
        assert_eq!(
            (b.present, b.percent, b.charging, b.on_ac),
            (true, Some(57), true, true)
        );
        let none = interpret(1, 128, 255, u32::MAX);
        assert_eq!(
            (none.present, none.percent, none.charging),
            (false, None, false)
        );
        let unknown = interpret(255, 255, 255, u32::MAX);
        assert_eq!(
            (
                unknown.present,
                unknown.percent,
                unknown.charging,
                unknown.on_ac
            ),
            (true, None, false, false)
        );
        assert_eq!(interpret(0, 0, 100, u32::MAX).percent, Some(100));
        // Time left only counts on battery, and only when Windows knows it.
        assert_eq!(interpret(0, 0, 80, 5400).seconds_left, Some(5400));
        assert_eq!(interpret(1, 8, 80, 5400).seconds_left, None);
        assert_eq!(interpret(0, 0, 80, u32::MAX).seconds_left, None);
    }
}
