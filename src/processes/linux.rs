use super::{Process, display, display_path};
use std::{fs, io};

pub(super) fn pids() -> io::Result<Vec<u32>> {
    Ok(fs::read_dir("/proc")?
        .filter_map(|item| item.ok()?.file_name().to_str()?.parse().ok())
        .collect())
}

pub(super) fn sample(pid: u32) -> Option<Process> {
    let data = fs::read(format!("/proc/{pid}/stat")).ok()?;
    parse(pid, &data)
}

fn parse(pid: u32, data: &[u8]) -> Option<Process> {
    // comm can contain spaces, line breaks and closing parentheses. Only
    // the final ')' delimits it. The remaining fields start at stat field 3.
    let open = data.iter().position(|&b| b == b'(')?;
    let close = data.iter().rposition(|&b| b == b')')?;
    let name = display(data.get(open + 1..close)?);
    let fields: Vec<_> = std::str::from_utf8(&data[close + 1..])
        .ok()?
        .split_ascii_whitespace()
        .collect();
    if matches!(*fields.first()?, "Z" | "X" | "x") {
        return None;
    }
    let number = |field: usize| fields.get(field - 3)?.parse::<u64>().ok();
    let ticks = rustix::param::clock_ticks_per_second();
    let cpu = number(14)?.checked_add(number(15)?)?;
    Some(Process {
        pid,
        name,
        parent: u32::try_from(number(4)?).ok()?,
        start: number(22)?,
        cpu_ms: cpu.saturating_mul(1000) / ticks,
        threads: number(20)?,
        rss: number(24)?.saturating_mul(rustix::param::page_size() as u64),
    })
}

pub(super) fn details(p: &Process) -> Option<(u32, Option<String>, u64)> {
    let status = fs::read(format!("/proc/{}/status", p.pid)).ok()?;
    let ids = status
        .split(|&b| b == b'\n')
        .find_map(|line| line.strip_prefix(b"Uid:"))?;
    let uid = std::str::from_utf8(ids)
        .ok()?
        .split_ascii_whitespace()
        .nth(1)?
        .parse()
        .ok()?;
    let path = fs::read_link(format!("/proc/{}/exe", p.pid))
        .ok()
        .map(|path| display_path(&path));
    let uptime = fs::read_to_string("/proc/uptime").ok()?;
    let (seconds, fraction) = uptime.split_ascii_whitespace().next()?.split_once('.')?;
    let ticks = rustix::param::clock_ticks_per_second();
    let now = seconds.parse::<u64>().ok()? * ticks + fraction.parse::<u64>().ok()? * ticks / 100;
    Some((uid, path, now.saturating_sub(p.start) / ticks))
}

#[cfg(test)]
mod tests {
    #[test]
    fn process_name_cannot_shift_stat_fields() {
        let stat = b"42 (bad) name\n(x) S 7 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24";
        let p = super::parse(42, stat).unwrap();
        assert_eq!(p.name, "bad) name\\n(x");
        assert_eq!((p.parent, p.threads, p.start), (7, 20, 22));
        assert_eq!(p.rss, 24 * rustix::param::page_size() as u64);
        assert!(super::parse(42, b"42 (short) S").is_none());
    }
}
