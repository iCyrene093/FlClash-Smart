// SPDX-License-Identifier: GPL-3.0-or-later
//! Training rows use the unscaled input and weight before priority and EMA.
use super::{
    features::Sample,
    model::{FEATURES, Features},
};
use concord_common::sync::lock;
use concord_platform::HomeDir;
use std::{
    collections::HashMap,
    fs::File,
    io::{self, BufWriter, Read, Seek, SeekFrom, Write},
    path::PathBuf,
    sync::{Arc, LazyLock, Mutex, Weak},
};
pub const CSV: &str = "smart_weight_data.csv";
pub fn header() -> String {
    format!(
        "{},group_name,node_name,asn_raw,host_raw,ip_raw,port_raw,geoip_raw,weight,weight_source,timestamp\n",
        FEATURES.replace(' ', ",")
    )
}
fn unknown(v: &str) -> &str {
    if v.is_empty() { "unknown" } else { v }
}
pub fn row(
    f: &Features,
    group: &str,
    node: &str,
    s: &Sample,
    w: f64,
    model: bool,
    now: u64,
) -> String {
    use std::fmt::Write as _;
    let mut line = String::with_capacity(448);
    for x in f {
        let _ = write!(line, "{x:.6},");
    }
    let geo = if s.raw_geo.is_empty() {
        unknown(&s.country)
    } else {
        &s.raw_geo
    };
    for field in [
        group,
        node,
        unknown(&s.asn),
        unknown(&s.raw_host),
        unknown(&s.ip),
        &s.port.to_string(),
        geo,
    ] {
        if field.contains([',', '"', '\n', '\r'])
            || field.starts_with(char::is_whitespace)
            || field == "\\."
        {
            let _ = write!(line, "\"{}\",", field.replace('"', "\"\""));
        } else {
            line.push_str(field);
            line.push(',');
        }
    }
    let source = if model { "LightGBM" } else { "Traditional" };
    let stamp = time::OffsetDateTime::from_unix_timestamp(now as i64)
        .ok()
        .and_then(|t| {
            t.format(&time::format_description::well_known::Rfc3339)
                .ok()
        })
        .unwrap_or_default();
    let _ = writeln!(line, "{w:.6},{source},{stamp}");
    line
}

type Writers = HashMap<PathBuf, Weak<Mutex<Collector>>>;
static WRITERS: LazyLock<Mutex<Writers>> = LazyLock::new(Mutex::default);
#[derive(Default)]
pub struct Collector {
    file: Option<BufWriter<File>>,
    bytes: u64,
    lines: usize,
    checked: u64,
}
impl Collector {
    pub fn shared(home: &HomeDir) -> Arc<Mutex<Self>> {
        let mut registry = lock(&WRITERS);
        registry.retain(|_, w| w.strong_count() != 0);
        let key = home.root().to_owned();
        if let Some(c) = registry.get(&key).and_then(Weak::upgrade) {
            return c;
        }
        let c = Arc::new(Mutex::new(Self::default()));
        registry.insert(key, Arc::downgrade(&c));
        c
    }
    pub fn flush(&mut self) -> io::Result<()> {
        if let Some(file) = &mut self.file {
            file.flush()?;
        }
        Ok(())
    }
    fn open(&mut self, home: &HomeDir, limit: u64, now: u64) -> io::Result<()> {
        let header = header();
        let mut old = match home.open_read(CSV) {
            Ok(f) => Some(f),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        let mut size = 0;
        if let Some(f) = &mut old {
            size = f.metadata()?.len();
            if size > limit {
                return Ok(());
            }
            let mut start = vec![0; header.len()];
            if size > 0 && (f.read_exact(&mut start).is_err() || start != header.as_bytes()) {
                f.rewind()?;
                home.write_private_with(format!("{CSV}.bak.{now}"), |dst| {
                    io::copy(f, dst).map(|_| ())
                })?;
                size = 0;
            }
            if size > 0 {
                let from = size.saturating_sub(65536);
                f.seek(SeekFrom::Start(from))?;
                let mut tail = Vec::new();
                f.take(65536).read_to_end(&mut tail)?;
                size = tail
                    .iter()
                    .rposition(|b| *b == b'\n')
                    .map_or(0, |i| from + i as u64 + 1);
                f.rewind()?;
            }
        }
        if size == 0 && header.len() as u64 > limit {
            return Ok(());
        }
        let mut handle = None;
        home.write_private_with(CSV, |dst| {
            if let Some(f) = old
                && size > 0
            {
                io::copy(&mut f.take(size), dst)?;
            } else {
                dst.write_all(header.as_bytes())?;
                size = header.len() as u64;
            }
            handle = Some(dst.try_clone()?);
            Ok(())
        })?;
        self.file = handle.map(BufWriter::new);
        self.bytes = size;
        self.checked = now;
        Ok(())
    }
    pub fn append(&mut self, home: &HomeDir, limit: u64, now: u64, line: &str) -> io::Result<()> {
        if now.saturating_sub(self.checked) >= 5 {
            self.checked = now;
            if !home.is_regular_file(CSV)? {
                self.file = None;
            }
        }
        if self.file.is_none() {
            self.open(home, limit, now)?;
        }
        if self.bytes.saturating_add(line.len() as u64) > limit {
            return Ok(());
        }
        if let Some(file) = &mut self.file {
            file.write_all(line.as_bytes())?;
            self.bytes += line.len() as u64;
            self.lines += 1;
            if self.lines.is_multiple_of(100) {
                file.flush()?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restart_capacity_corrupt_tail_and_deleted_csv() {
        let tmp = tempfile::tempdir().unwrap();
        let home = HomeDir::new(tmp.path());
        let limit = header().len() as u64 + 4;
        home.write_private(CSV, b"incompatible").unwrap();
        {
            let mut writer = Collector::default();
            for line in ["a\n", "b\n", "c\n"] {
                writer.append(&home, limit, 10, line).unwrap();
            }
            writer.flush().unwrap();
        }
        assert_eq!(
            home.read_bounded(CSV, limit).unwrap(),
            format!("{}a\nb\n", header()).as_bytes()
        );
        assert_eq!(
            home.read_bounded(format!("{CSV}.bak.10"), limit).unwrap(),
            b"incompatible"
        );
        home.write_private(CSV, format!("{}a\nb", header()).as_bytes())
            .unwrap();
        let mut writer = Collector::default();
        writer.append(&home, limit, 15, "d\n").unwrap();
        writer.flush().unwrap();
        assert_eq!(
            home.read_bounded(CSV, limit).unwrap(),
            format!("{}a\nd\n", header()).as_bytes()
        );
        std::fs::remove_file(tmp.path().join(CSV)).unwrap();
        writer.append(&home, limit, 21, "e\n").unwrap();
        writer.flush().unwrap();
        assert_eq!(
            home.read_bounded(CSV, limit).unwrap(),
            format!("{}e\n", header()).as_bytes()
        );
    }
}
