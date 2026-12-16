use std::io;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Metric {
    Latency,
    Accuracy,
    Throughput,
}

impl Metric {
    const ALL: [Self; 3] = [Self::Latency, Self::Accuracy, Self::Throughput];

    fn label(self) -> &'static str {
        match self {
            Self::Latency => "latency",
            Self::Accuracy => "accuracy",
            Self::Throughput => "throughput",
        }
    }

    fn allows(self, unit: &str) -> bool {
        match self {
            Self::Latency => matches!(unit, "ms" | "s"),
            Self::Accuracy => unit == "%",
            Self::Throughput => unit == "req/s",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Report {
    pub source: String,
    date: (u16, u8, u8),
    values: [Option<(String, String)>; 3],
}

pub(crate) fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid or ambiguous report data",
    )
}

impl Report {
    pub(crate) fn parse(source: String, text: &str) -> io::Result<Self> {
        let mut date = None;
        let mut values = [None, None, None];
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            let (key, value) = line.split_once(':').ok_or_else(invalid)?;
            let value = value.trim();
            if key == "date" {
                if date.is_some() || value.len() != 10 {
                    return Err(invalid());
                }
                let parts = value.split('-').collect::<Vec<_>>();
                let [y, m, d] = parts.as_slice() else {
                    return Err(invalid());
                };
                if (y.len(), m.len(), d.len()) != (4, 2, 2)
                    || !value
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || byte == b'-')
                {
                    return Err(invalid());
                }
                let (y, m, d) = (
                    y.parse::<u16>().map_err(|_| invalid())?,
                    m.parse::<u8>().map_err(|_| invalid())?,
                    d.parse::<u8>().map_err(|_| invalid())?,
                );
                let days = match m {
                    2 if y.is_multiple_of(4)
                        && (!y.is_multiple_of(100) || y.is_multiple_of(400)) =>
                    {
                        29
                    }
                    2 => 28,
                    4 | 6 | 9 | 11 => 30,
                    1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
                    _ => return Err(invalid()),
                };
                if y == 0 || d == 0 || d > days {
                    return Err(invalid());
                }
                date = Some((y, m, d));
            } else if let Some((i, metric)) = Metric::ALL
                .into_iter()
                .enumerate()
                .find(|(_, m)| m.label() == key)
            {
                let (number, unit) = value.split_once(' ').ok_or_else(invalid)?;
                if values[i].is_some()
                    || number.len() > 16
                    || !metric.allows(unit)
                    || !number
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || byte == b'.')
                    || !number
                        .parse::<f64>()
                        .is_ok_and(|n| n.is_finite() && (metric != Metric::Accuracy || n <= 100.0))
                {
                    return Err(invalid());
                }
                values[i] = Some((number.into(), unit.into()));
            } else {
                return Err(invalid());
            }
        }
        Ok(Self {
            source,
            date: date.ok_or_else(invalid)?,
            values,
        })
    }

    fn date(&self) -> String {
        let (y, m, d) = self.date;
        format!("{y:04}-{m:02}-{d:02}")
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Comparison {
    pub previous: Report,
    pub latest: Report,
    focused: bool,
    table: bool,
    pub(crate) candidates: Vec<String>,
}

impl Comparison {
    pub(crate) fn latest(mut reports: Vec<Report>) -> io::Result<Self> {
        reports.sort_by_key(|r| r.date);
        if reports.windows(2).any(|pair| pair[0].date == pair[1].date) {
            return Err(invalid());
        }
        let mut candidates: Vec<_> = reports.iter().map(|report| report.source.clone()).collect();
        candidates.sort_unstable();
        let latest = reports.pop().ok_or_else(invalid)?;
        let previous = reports.pop().ok_or_else(invalid)?;
        Ok(Self {
            previous,
            latest,
            focused: false,
            table: false,
            candidates,
        })
    }

    pub fn focus_metrics(&mut self) {
        self.focused = true;
    }
    pub fn make_table(&mut self) {
        self.table = true;
    }

    pub(crate) fn render_with_sources(&self, source: &std::path::Path) -> String {
        let previous = self.previous.date();
        let latest = self.latest.date();
        let link = |name: &str| {
            let path = source.join(name);
            let mut escaped = String::from("file://");
            for byte in path.as_os_str().as_encoded_bytes() {
                if byte.is_ascii_alphanumeric() || b"/._-~".contains(byte) {
                    escaped.push(char::from(*byte));
                } else {
                    use std::fmt::Write as _;
                    let _ = write!(escaped, "%{byte:02X}");
                }
            }
            escaped
        };
        let mut lines = vec![format!(
            "# Monthly report comparison\n\nSources: [{previous}](<{}>), [{latest}](<{}>)\n",
            link(&self.previous.source),
            link(&self.latest.source)
        )];
        if self.table {
            lines.push(format!(
                "| Metric | {previous} | {latest} |\n| --- | --- | --- |"
            ));
        }
        for (i, metric) in Metric::ALL.into_iter().enumerate() {
            if self.focused && metric == Metric::Throughput {
                continue;
            }
            let cell = |report: &Report| {
                report.values[i]
                    .as_ref()
                    .map_or_else(|| "Missing".into(), |(n, unit)| format!("{n} {unit}"))
            };
            let (before, after) = (cell(&self.previous), cell(&self.latest));
            lines.push(if self.table {
                format!("| {} | {before} | {after} |", metric.label())
            } else {
                format!("- {}: {before} → {after}", metric.label())
            });
        }
        lines.join("\n") + "\n"
    }
}
