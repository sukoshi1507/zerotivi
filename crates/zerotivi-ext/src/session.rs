//! What the service does with each message of one client. Hardware sits behind traits so all of it is tested
//! without a screen.

use std::io;

use zerotivi_proto::{swap_to_big_endian, test_pattern, ErrCode, Msg, H, VERSION, W};

pub trait Display {
    /// `be` is whole rows in RGB565 big endian.
    fn write_rows(&mut self, y0: usize, be: &[u8]) -> io::Result<()>;
}

#[derive(Debug)]
pub enum HwError {
    /// Somebody else owns the panel.
    Busy(String),
    Failed(String),
}

pub trait Hardware {
    type D: Display;
    /// Power the rail, open SPI/GPIO, initialise the panel.
    fn acquire(&mut self) -> Result<Self::D, HwError>;
    /// Put the panel to sleep, free the lines, cut the 5 V.
    fn release(&mut self, d: Self::D);
}

pub struct Session<H: Hardware> {
    hw: H,
    display: Option<H::D>,
    hello: bool,
}

fn err(code: ErrCode, text: impl Into<String>) -> Msg {
    Msg::Err { code, text: text.into() }
}

impl<Hw: Hardware> Session<Hw> {
    pub fn new(hw: Hw) -> Self {
        Self { hw, display: None, hello: false }
    }

    pub fn is_powered(&self) -> bool {
        self.display.is_some()
    }

    /// Frees the hardware if it is held. Called on BYE, on disconnect, on shutdown.
    pub fn close(&mut self) {
        if let Some(d) = self.display.take() {
            self.hw.release(d);
        }
        self.hello = false;
    }

    fn display(&mut self) -> Result<&mut Hw::D, Msg> {
        if self.display.is_none() {
            match self.hw.acquire() {
                Ok(d) => self.display = Some(d),
                Err(HwError::Busy(t)) => return Err(err(ErrCode::Busy, t)),
                Err(HwError::Failed(t)) => return Err(err(ErrCode::Hardware, t)),
            }
        }
        Ok(self.display.as_mut().expect("just acquired"))
    }

    fn draw(&mut self, y0: usize, be: &[u8]) -> Msg {
        let result = match self.display() {
            Ok(d) => d.write_rows(y0, be),
            Err(reply) => return reply,
        };
        match result {
            Ok(()) => Msg::Ok,
            Err(e) => {
                // A failed write leaves the panel in an unknown state: give everything back.
                if let Some(d) = self.display.take() {
                    self.hw.release(d);
                }
                err(ErrCode::Hardware, format!("write failed: {e}"))
            }
        }
    }

    /// Answers one message. The flag is false when the client is done and the connection should close.
    pub fn handle(&mut self, msg: Msg) -> (Msg, bool) {
        if let Msg::Hello { version, .. } = &msg {
            if *version != VERSION {
                return (err(ErrCode::Version, format!("protocol {VERSION} expected, got {version}")), false);
            }
            self.hello = true;
            return (Msg::Ok, true);
        }
        if !self.hello {
            return (err(ErrCode::BadRequest, "say hello first"), false);
        }
        match msg {
            Msg::Probe => (self.draw(0, &swap_to_big_endian(&test_pattern())), true),
            Msg::Frame { y0, data, .. } => (self.draw(y0 as usize, &swap_to_big_endian(&data)), true),
            Msg::Blank => {
                if self.display.is_none() {
                    return (Msg::Ok, true); // already dark and unpowered
                }
                (self.draw(0, &vec![0u8; W * H * 2]), true)
            }
            Msg::Bye => {
                self.close();
                (Msg::Ok, false)
            }
            _ => (err(ErrCode::BadRequest, "not a request"), true),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use super::*;

    #[derive(Default)]
    struct Log {
        events: Vec<String>,
    }

    struct FakeDisplay(Rc<RefCell<Log>>, bool);

    impl Display for FakeDisplay {
        fn write_rows(&mut self, y0: usize, be: &[u8]) -> io::Result<()> {
            if self.1 {
                return Err(io::Error::other("spi died"));
            }
            self.0.borrow_mut().events.push(format!("write y0={y0} bytes={} first={:02x}{:02x}", be.len(), be[0], be[1]));
            Ok(())
        }
    }

    struct FakeHw {
        log: Rc<RefCell<Log>>,
        busy: bool,
        break_writes: bool,
    }

    impl Hardware for FakeHw {
        type D = FakeDisplay;
        fn acquire(&mut self) -> Result<FakeDisplay, HwError> {
            if self.busy {
                return Err(HwError::Busy("sek".into()));
            }
            self.log.borrow_mut().events.push("acquire".into());
            Ok(FakeDisplay(self.log.clone(), self.break_writes))
        }
        fn release(&mut self, _d: FakeDisplay) {
            self.log.borrow_mut().events.push("release".into());
        }
    }

    fn session(busy: bool, break_writes: bool) -> (Session<FakeHw>, Rc<RefCell<Log>>) {
        let log = Rc::new(RefCell::new(Log::default()));
        let s = Session::new(FakeHw { log: log.clone(), busy, break_writes });
        (s, log)
    }

    fn hello() -> Msg {
        Msg::Hello { version: VERSION, name: "t".into() }
    }

    #[test]
    fn nothing_is_powered_until_something_is_drawn() {
        let (mut s, log) = session(false, false);
        assert_eq!(s.handle(hello()), (Msg::Ok, true));
        assert!(!s.is_powered());
        assert!(log.borrow().events.is_empty());
        assert_eq!(s.handle(Msg::Blank), (Msg::Ok, true));
        assert!(log.borrow().events.is_empty(), "blank on a dark panel powers nothing");
    }

    #[test]
    fn requests_before_hello_are_refused() {
        let (mut s, _) = session(false, false);
        let (reply, keep) = s.handle(Msg::Probe);
        assert!(matches!(reply, Msg::Err { code: ErrCode::BadRequest, .. }));
        assert!(!keep);
    }

    #[test]
    fn a_wrong_protocol_version_is_refused() {
        let (mut s, _) = session(false, false);
        let (reply, keep) = s.handle(Msg::Hello { version: 99, name: "t".into() });
        assert!(matches!(reply, Msg::Err { code: ErrCode::Version, .. }));
        assert!(!keep);
    }

    #[test]
    fn probe_powers_once_and_draws_big_endian() {
        let (mut s, log) = session(false, false);
        s.handle(hello());
        assert_eq!(s.handle(Msg::Probe).0, Msg::Ok);
        assert_eq!(s.handle(Msg::Probe).0, Msg::Ok);
        let log = log.borrow();
        assert_eq!(log.events[0], "acquire");
        assert_eq!(log.events.iter().filter(|e| *e == "acquire").count(), 1);
        // red 0xF800 little endian f8 00 -> wire f8 00 (swap of 00 f8)
        assert_eq!(log.events[1], format!("write y0=0 bytes={} first=f800", W * H * 2));
    }

    #[test]
    fn frames_are_swapped_and_placed() {
        let (mut s, log) = session(false, false);
        s.handle(hello());
        let data = 0x001Fu16.to_le_bytes().repeat(W * 2); // blue, 2 rows
        s.handle(Msg::Frame { y0: 100, rows: 2, data });
        assert_eq!(log.borrow().events[1], format!("write y0=100 bytes={} first=001f", W * 4));
    }

    #[test]
    fn bye_frees_the_hardware_and_closes() {
        let (mut s, log) = session(false, false);
        s.handle(hello());
        s.handle(Msg::Probe);
        assert_eq!(s.handle(Msg::Bye), (Msg::Ok, false));
        assert!(!s.is_powered());
        assert_eq!(log.borrow().events.last().unwrap(), "release");
    }

    #[test]
    fn a_disconnect_without_bye_frees_the_hardware_too() {
        let (mut s, log) = session(false, false);
        s.handle(hello());
        s.handle(Msg::Probe);
        s.close();
        assert_eq!(log.borrow().events.last().unwrap(), "release");
        s.close(); // idempotent
        assert_eq!(log.borrow().events.iter().filter(|e| *e == "release").count(), 1);
    }

    #[test]
    fn a_busy_panel_is_reported_and_nothing_is_powered() {
        let (mut s, log) = session(true, false);
        s.handle(hello());
        let (reply, keep) = s.handle(Msg::Probe);
        assert!(matches!(reply, Msg::Err { code: ErrCode::Busy, .. }));
        assert!(keep, "the client may retry once the other program is stopped");
        assert!(log.borrow().events.is_empty());
    }

    #[test]
    fn a_failed_write_gives_everything_back() {
        let (mut s, log) = session(false, true);
        s.handle(hello());
        let (reply, _) = s.handle(Msg::Probe);
        assert!(matches!(reply, Msg::Err { code: ErrCode::Hardware, .. }));
        assert!(!s.is_powered());
        assert_eq!(log.borrow().events.last().unwrap(), "release");
    }
}
