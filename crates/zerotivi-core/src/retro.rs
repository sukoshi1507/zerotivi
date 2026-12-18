//! Retro TV: channels made of Internet Archive searches, played back to back from a fixed date, so that what is on
//! follows from the clock alone and every device shows the same programme at the same minute.

use std::collections::HashMap;

/// 2026-01-05 00:00:00 UTC: where every channel's first programme starts.
pub const EPOCH: i64 = 1_767_571_200;
/// Length used for a programme whose length is unknown.
pub const DEFAULT_SECS: u32 = 1800;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Channel {
    pub name: String,
    pub group: String,
    /// The Archive's own query language; the client adds `AND mediatype:movies`.
    pub query: String,
}

/// `Name | group | search`, one channel per line, `#` for comments. Malformed lines are skipped.
pub fn parse_channels(text: &str) -> Vec<Channel> {
    text.lines()
        .filter_map(|l| {
            let l = l.trim();
            if l.is_empty() || l.starts_with('#') {
                return None;
            }
            let mut p = l.splitn(3, '|').map(str::trim);
            let (name, group, query) = (p.next()?, p.next()?, p.next()?);
            (!name.is_empty() && !query.is_empty()).then(|| Channel { name: name.into(), group: group.into(), query: query.into() })
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Programme {
    /// Archive identifier.
    pub id: String,
    pub title: String,
    /// 0 when unknown.
    pub secs: u32,
}

/// The Archive's `runtime`: `6:00` (minutes:seconds), `1:02:03` (h:m:s), or plain seconds. None for 0 or garbage.
pub fn parse_runtime(s: &str) -> Option<u32> {
    let parts: Vec<u32> = s.trim().split(':').map(|p| p.trim().parse::<u32>().ok()).collect::<Option<_>>()?;
    let secs = match parts[..] {
        [s] => s,
        [m, s] => m.checked_mul(60)?.checked_add(s)?,
        [h, m, s] => h.checked_mul(3600)?.checked_add(m.checked_mul(60)?)?.checked_add(s)?,
        _ => return None,
    };
    (secs > 0).then_some(secs)
}

/// FNV-1a, then xorshift64*: tiny, fixed forever, the same on every device (unlike `std`'s random hashers).
fn seed_of(name: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in name.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h | 1
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }
}

/// The fixed order of a channel: duplicates removed, sorted by identifier, then shuffled by the channel's name.
pub fn arrange(channel: &str, mut progs: Vec<Programme>) -> Vec<Programme> {
    progs.sort_by(|a, b| a.id.cmp(&b.id));
    progs.dedup_by(|a, b| a.id == b.id);
    let mut rng = Rng(seed_of(channel));
    for i in (1..progs.len()).rev() {
        let j = (rng.next() % (i as u64 + 1)) as usize;
        progs.swap(i, j);
    }
    progs
}

/// Real lengths learned while watching replace the Archive's rounded ones.
pub fn apply_learned(progs: &mut [Programme], learned: &HashMap<String, u32>) {
    for p in progs {
        if let Some(&s) = learned.get(&p.id) {
            if s > 0 {
                p.secs = s;
            }
        }
    }
}

/// `id<TAB>seconds` lines.
pub fn learned_to_string(learned: &HashMap<String, u32>) -> String {
    let mut v: Vec<_> = learned.iter().collect();
    v.sort();
    v.iter().map(|(id, s)| format!("{id}\t{s}\n")).collect()
}

pub fn learned_from_str(text: &str) -> HashMap<String, u32> {
    text.lines()
        .filter_map(|l| {
            let (id, s) = l.split_once('\t')?;
            Some((id.to_string(), s.trim().parse().ok()?))
        })
        .collect()
}

/// The cached programme list: `id<TAB>seconds<TAB>title` lines.
pub fn programmes_to_string(progs: &[Programme]) -> String {
    progs.iter().map(|p| format!("{}\t{}\t{}\n", p.id, p.secs, p.title.replace(['\t', '\n', '\r'], " "))).collect()
}

pub fn programmes_from_str(text: &str) -> Vec<Programme> {
    text.lines()
        .filter_map(|l| {
            let mut p = l.splitn(3, '\t');
            Some(Programme { id: p.next()?.to_string(), secs: p.next()?.parse().ok()?, title: p.next().unwrap_or("").to_string() })
        })
        .filter(|p| !p.id.is_empty())
        .collect()
}

/// A programme on the clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot {
    pub index: usize,
    /// Unix time.
    pub start: i64,
    pub end: i64,
    /// Seconds already played at the time asked.
    pub offset: u32,
}

impl Slot {
    pub fn remaining(&self) -> u32 {
        (self.end - self.start) as u32 - self.offset
    }
}

pub struct Schedule {
    progs: Vec<Programme>,
    /// Cumulative end of each programme within one cycle.
    ends: Vec<u64>,
}

impl Schedule {
    /// None for an empty list. A programme of unknown length counts [`DEFAULT_SECS`].
    pub fn new(mut progs: Vec<Programme>) -> Option<Self> {
        if progs.is_empty() {
            return None;
        }
        let mut total = 0u64;
        let ends = progs
            .iter_mut()
            .map(|p| {
                if p.secs == 0 {
                    p.secs = DEFAULT_SECS;
                }
                total += u64::from(p.secs);
                total
            })
            .collect();
        Some(Self { progs, ends })
    }

    pub fn len(&self) -> usize {
        self.progs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.progs.is_empty()
    }

    pub fn programme(&self, index: usize) -> &Programme {
        &self.progs[index]
    }

    /// Length of one full cycle, in seconds.
    pub fn cycle_secs(&self) -> u64 {
        *self.ends.last().expect("never empty")
    }

    /// What is on at unix time `t`.
    pub fn at(&self, t: i64) -> Slot {
        let pos = (t - EPOCH).rem_euclid(self.cycle_secs() as i64) as u64;
        let index = self.ends.partition_point(|&e| e <= pos);
        let cycle_start = if index == 0 { 0 } else { self.ends[index - 1] };
        let offset = (pos - cycle_start) as u32;
        let start = t - i64::from(offset);
        Slot { index, start, end: start + i64::from(self.progs[index].secs), offset }
    }

    /// The programme that follows `slot`.
    pub fn next(&self, slot: &Slot) -> Slot {
        self.at(slot.end)
    }

    /// The programme on at `t` and those after it, until `horizon_secs` from `t`, at most `max` slots.
    pub fn upcoming(&self, t: i64, horizon_secs: i64, max: usize) -> Vec<Slot> {
        let mut out = vec![self.at(t)];
        while out.len() < max {
            let next = self.next(out.last().expect("not empty"));
            if next.start >= t + horizon_secs {
                break;
            }
            out.push(next);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(id: &str, secs: u32) -> Programme {
        Programme { id: id.into(), title: id.to_uppercase(), secs }
    }

    fn ids(v: &[Programme]) -> Vec<&str> {
        v.iter().map(|p| p.id.as_str()).collect()
    }

    #[test]
    fn the_epoch_is_5_january_2026() {
        // 2026-01-05T00:00:00Z
        assert_eq!(EPOCH, 1_767_571_200);
    }

    #[test]
    fn channels_are_read_and_bad_lines_skipped() {
        let v = parse_channels(
            "# comment\nCartoon Classics   | Cartoons    | collection:classic_cartoons\n\
             Christmas | Seasonal | subject:christmas AND collection:(a OR b)\n\
             no pipes here\nonly | two\n | empty name | q\nEmptyQuery | g |  \n",
        );
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].name, "Cartoon Classics");
        assert_eq!(v[0].group, "Cartoons");
        assert_eq!(v[1].query, "subject:christmas AND collection:(a OR b)");
    }

    #[test]
    fn a_query_may_itself_contain_a_pipe() {
        let v = parse_channels("A | g | title:(x|y)\n");
        assert_eq!(v[0].query, "title:(x|y)");
    }

    #[test]
    fn runtimes_are_read_as_the_archive_writes_them() {
        assert_eq!(parse_runtime("6:00"), Some(360));
        assert_eq!(parse_runtime("1:02:03"), Some(3723));
        assert_eq!(parse_runtime("90"), Some(90));
        assert_eq!(parse_runtime(" 0:30 "), Some(30));
        assert_eq!(parse_runtime("0:00"), None);
        assert_eq!(parse_runtime(""), None);
        assert_eq!(parse_runtime("six minutes"), None);
        assert_eq!(parse_runtime("1:2:3:4"), None);
    }

    #[test]
    fn the_order_is_fixed_by_the_channel_name_and_not_by_the_input_order() {
        let a = vec![p("c", 1), p("a", 1), p("d", 1), p("b", 1), p("e", 1), p("f", 1)];
        let mut b = a.clone();
        b.reverse();
        assert_eq!(arrange("Toon Vault", a.clone()), arrange("Toon Vault", b));
        assert_ne!(ids(&arrange("Toon Vault", a.clone())), ids(&arrange("Classic TV", a)), "another channel, another order");
    }

    #[test]
    fn the_shuffle_is_pinned_so_that_devices_stay_in_step_across_versions() {
        let progs: Vec<_> = ["a", "b", "c", "d", "e", "f", "g", "h"].iter().map(|i| p(i, 60)).collect();
        // If this changes, every device on another version sees a different programme: change it on purpose only.
        assert_eq!(ids(&arrange("Toon Vault", progs)).join(""), "afehgcbd");
    }

    #[test]
    fn duplicates_are_removed() {
        let v = arrange("x", vec![p("a", 1), p("b", 1), p("a", 2)]);
        assert_eq!(v.len(), 2);
    }

    #[test]
    fn what_is_on_follows_from_the_clock() {
        let s = Schedule::new(vec![p("a", 100), p("b", 200), p("c", 300)]).unwrap();
        assert_eq!(s.cycle_secs(), 600);
        let at = |t: i64| s.at(EPOCH + t);
        assert_eq!((at(0).index, at(0).offset), (0, 0));
        assert_eq!((at(99).index, at(99).offset), (0, 99));
        assert_eq!((at(100).index, at(100).offset), (1, 0), "a programme starts exactly at its boundary");
        assert_eq!((at(299).index, at(299).offset), (1, 199));
        assert_eq!((at(300).index, at(300).offset), (2, 0));
        assert_eq!((at(599).index, at(599).offset), (2, 299));
        assert_eq!((at(600).index, at(600).offset), (0, 0), "then it starts over");
        assert_eq!((at(1250).index, at(1250).offset), (0, 50), "1250 mod 600 = 50: a, 50 s in");
    }

    #[test]
    fn slots_know_when_they_start_and_end() {
        let s = Schedule::new(vec![p("a", 100), p("b", 200)]).unwrap();
        let slot = s.at(EPOCH + 130);
        assert_eq!(slot.index, 1);
        assert_eq!(slot.start, EPOCH + 100);
        assert_eq!(slot.end, EPOCH + 300);
        assert_eq!(slot.offset, 30);
        assert_eq!(slot.remaining(), 170);
        let next = s.next(&slot);
        assert_eq!((next.index, next.start, next.offset), (0, EPOCH + 300, 0));
    }

    #[test]
    fn times_before_the_epoch_work_too() {
        let s = Schedule::new(vec![p("a", 100), p("b", 200)]).unwrap();
        let slot = s.at(EPOCH - 1); // last second of the cycle: b, 199 s in
        assert_eq!((slot.index, slot.offset), (1, 199));
    }

    #[test]
    fn two_devices_agree() {
        let progs = arrange("Quiz Night", (0..50).map(|i| p(&format!("id{i}"), 300 + i)).collect());
        let (a, b) = (Schedule::new(progs.clone()).unwrap(), Schedule::new(progs).unwrap());
        for t in [0, 1, 86_400, 123_456_789] {
            assert_eq!(a.at(EPOCH + t), b.at(EPOCH + t));
        }
    }

    #[test]
    fn upcoming_lists_the_guide() {
        let s = Schedule::new(vec![p("a", 100), p("b", 200), p("c", 300)]).unwrap();
        let v = s.upcoming(EPOCH + 50, 400, 10);
        // now: a (50..100 left), then b at 100, c at 300 (start 300 < 450), a again at 600 (>= 450) stops
        assert_eq!(v.iter().map(|x| x.index).collect::<Vec<_>>(), [0, 1, 2]);
        assert_eq!(s.upcoming(EPOCH, 10_000, 4).len(), 4, "capped");
    }

    #[test]
    fn unknown_lengths_count_the_default_and_empty_lists_have_no_schedule() {
        let s = Schedule::new(vec![p("a", 0)]).unwrap();
        assert_eq!(s.cycle_secs(), u64::from(DEFAULT_SECS));
        assert!(Schedule::new(vec![]).is_none());
    }

    #[test]
    fn learned_lengths_replace_the_archives() {
        let mut v = vec![p("a", 360), p("b", 0)];
        let learned = learned_from_str("a\t363\nb\t0\nbad line\nc\tx\n");
        apply_learned(&mut v, &learned);
        assert_eq!((v[0].secs, v[1].secs), (363, 0), "a zero never overrides");
        assert_eq!(learned_from_str(&learned_to_string(&learned)), learned);
    }

    #[test]
    fn the_programme_cache_round_trips() {
        let v = vec![Programme { id: "x".into(), title: "Title\twith\ttabs".into(), secs: 5 }, p("y", 0)];
        let back = programmes_from_str(&programmes_to_string(&v));
        assert_eq!(back.len(), 2);
        assert_eq!(back[0].title, "Title with tabs");
        assert_eq!(back[1].secs, 0);
    }
}
