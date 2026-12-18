//! The real hardware behind the [`Hardware`] trait: 5 V rail, SPI panel, GPIO.

use std::{io, process::Command, thread::sleep, time::Duration};

use crate::{
    panel::Panel,
    power,
    session::{Display, Hardware, HwError},
};

/// ScreenExpansionKit's mirror owns the same SPI device, GPIO lines and 5 V rail.
const SEK_UNIT: &str = "screenexpansion.service";

pub struct Real {
    pub speed_hz: u32,
}

/// True when ScreenExpansionKit's user service is running.
pub fn sek_is_active() -> bool {
    Command::new("systemctl")
        .args(["--user", "is-active", SEK_UNIT])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "active")
        .unwrap_or(false)
}

pub struct RealDisplay {
    panel: Panel,
}

impl Display for RealDisplay {
    fn write_rows(&mut self, y0: usize, be: &[u8]) -> io::Result<()> {
        self.panel.write_rows(y0, be)
    }
}

impl Hardware for Real {
    type D = RealDisplay;

    fn acquire(&mut self) -> Result<RealDisplay, HwError> {
        if sek_is_active() {
            return Err(HwError::Busy(
                "ScreenExpansionKit is running: stop it with `systemctl --user stop screenexpansion.service`".into(),
            ));
        }
        power::set_ext_5v(true).map_err(|e| HwError::Failed(format!("5 V rail: {e}")))?;
        sleep(Duration::from_millis(500)); // let the module start
        let result = Panel::open(self.speed_hz).and_then(|mut p| p.init().map(|()| p));
        match result {
            Ok(panel) => Ok(RealDisplay { panel }),
            Err(e) => {
                let _ = power::set_ext_5v(false);
                Err(HwError::Failed(format!("panel: {e}")))
            }
        }
    }

    fn release(&mut self, mut d: RealDisplay) {
        // Best effort, in this order: every step is tried even if one fails.
        let _ = d.panel.sleep_display();
        let _ = d.panel.release_lines();
        drop(d);
        let _ = power::set_ext_5v(false);
    }
}
