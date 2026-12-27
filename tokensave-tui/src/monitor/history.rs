//! History chart and scrollable breakdowns for the Monitor.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use time::OffsetDateTime;

use super::input::MonitorAction;
use crate::display::format_token_count;
use crate::theme::Theme;

const SECONDS_PER_HOUR: u64 = 3_600;
const SECONDS_PER_DAY: u64 = 86_400;
const DETAIL_MIN_ROWS: u16 = 3;
/// Caption columns that line up both charts in the live view.
const TREND_CAPTION_WIDTH: usize = 21;
const TREND_ESTIMATED_USD: &str = "Est. USD";
const SPARKLINE_LEVELS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
const ASCII_LEVELS: [char; 8] = ['_', '-', '~', ':', '=', '+', '*', '#'];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HistoryRange {
    #[default]
    Today,
    Week,
    Month,
    Lifetime,
}

impl HistoryRange {
    fn next(self) -> Self {
        match self {
            Self::Today => Self::Week,
            Self::Week => Self::Month,
            Self::Month => Self::Lifetime,
            Self::Lifetime => Self::Today,
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Today => "Today UTC",
            Self::Week => "7 UTC days",
            Self::Month => "30 UTC days",
            Self::Lifetime => "Lifetime",
        }
    }
}

#[derive(Default)]
pub struct HistoricalUsage {
    pub recorded_tokens: Option<u64>,
    pub estimated_cost_usd: Option<f64>,
    pub reported_cost_usd: Option<f64>,
}

pub struct HistoricalProvider {
    pub name: String,
    pub usage: HistoricalUsage,
    pub cache_read_input_percent: Option<f64>,
}

pub struct HistoricalModel {
    pub provider: String,
    pub model: String,
    pub usage: HistoricalUsage,
}

pub struct HistoricalTool {
    pub name: String,
    pub calls: u64,
    pub estimated_tokens_saved: u64,
}

pub struct HistoricalPerformance {
    pub engine: String,
    pub operation: String,
    pub samples: u64,
    pub mean_ms: Option<f64>,
    pub p95_ms: Option<f64>,
}

/// A single plotted interval with the ledger's exclusive end.
pub struct HistoricalBucket {
    pub start_unix_seconds: u64,
    pub end_unix_seconds_exclusive: u64,
    pub usage: HistoricalUsage,
}

pub struct HistoryReport {
    pub start_unix_seconds: u64,
    pub end_unix_seconds_exclusive: u64,
    pub bucket_seconds: u64,
    pub buckets: Vec<HistoricalBucket>,
    pub providers: Vec<HistoricalProvider>,
    pub models: Vec<HistoricalModel>,
    pub model_count: usize,
    pub tools: Vec<HistoricalTool>,
    pub tool_count: usize,
    pub performance: Vec<HistoricalPerformance>,
}

#[derive(Default)]
enum Breakdown {
    #[default]
    Providers,
    Models,
    Tools,
    Performance,
}

#[derive(Default)]
pub(super) struct HistoryView {
    pub(super) open: bool,
    pub(super) range: HistoryRange,
    pub(super) report: Option<HistoryReport>,
    pub(super) unavailable: bool,
    pub(super) stale: bool,
    breakdown: Breakdown,
    offset: usize,
    visible_rows: usize,
}

impl HistoryView {
    pub(super) fn handle(&mut self, action: MonitorAction) {
        match action {
            MonitorAction::History | MonitorAction::Back => self.open = false,
            MonitorAction::Range => {
                self.range = self.range.next();
                self.report = None;
                self.unavailable = false;
                self.stale = false;
                self.offset = 0;
            }
            MonitorAction::FocusNext => {
                self.breakdown = match self.breakdown {
                    Breakdown::Providers => Breakdown::Models,
                    Breakdown::Models => Breakdown::Tools,
                    Breakdown::Tools => Breakdown::Performance,
                    Breakdown::Performance => Breakdown::Providers,
                };
                self.offset = 0;
            }
            MonitorAction::ScrollUp => self.offset = self.offset.saturating_sub(1),
            MonitorAction::ScrollDown => self.offset = self.offset.saturating_add(1),
            MonitorAction::PageUp => self.offset = self.offset.saturating_sub(self.visible_rows),
            MonitorAction::PageDown => self.offset = self.offset.saturating_add(self.visible_rows),
            MonitorAction::ScrollTop => self.offset = 0,
            MonitorAction::ScrollBottom => self.offset = usize::MAX,
            _ => {}
        }
    }

    pub(super) fn render(&mut self, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
        let chart = self.report.as_ref().map_or_else(
            || {
                let status = if self.unavailable {
                    "History unavailable"
                } else {
                    "Loading history"
                };
                vec![Line::raw(status)]
            },
            |report| chart_lines(report, area.width, self.stale, theme),
        );
        let chart_height = u16::try_from(chart.len()).unwrap_or(u16::MAX);
        let body_height = area.height.saturating_sub(2);
        // Keep a scrollable breakdown when there is room for the entire chart.
        let detail_height = if body_height.saturating_sub(chart_height) >= DETAIL_MIN_ROWS {
            body_height - chart_height
        } else {
            0
        };
        let [header, chart_area, detail, footer] = Layout::vertical([
            Constraint::Length(u16::from(area.height > 1)),
            Constraint::Min(0),
            Constraint::Length(detail_height),
            Constraint::Length(1),
        ])
        .areas(area);
        let title = format!("History | {} | Machine-wide", self.range.label());
        frame.render_widget(Paragraph::new(title).style(theme.accent()), header);
        let shortcuts = [
            "T Range | Esc Live | Tab Breakdown | Up/Down",
            "T Range | Esc Live | Tab View",
            "T Range | Esc Live",
            "T | Esc",
        ]
        .into_iter()
        .find(|label| label.len() <= usize::from(footer.width))
        .unwrap_or("Esc");
        frame.render_widget(Paragraph::new(shortcuts).style(theme.accent()), footer);
        frame.render_widget(Paragraph::new(chart), chart_area);

        let Some(report) = &self.report else {
            return;
        };
        if detail.is_empty() {
            return;
        }
        let (heading, mut lines, total) = match self.breakdown {
            Breakdown::Providers => {
                let rows: Vec<_> = report
                    .providers
                    .iter()
                    .map(|row| {
                        let cache = row
                            .cache_read_input_percent
                            .map_or_else(String::new, |p| format!(" | {p:.1}% cached input"));
                        format!(
                            "{} | {}{cache}",
                            sanitize(&row.name),
                            usage_summary(&row.usage)
                        )
                    })
                    .collect();
                ("Providers", rows, report.providers.len())
            }
            Breakdown::Models => {
                let rows = report
                    .models
                    .iter()
                    .map(|row| {
                        format!(
                            "{} / {} | {}",
                            sanitize(&row.provider),
                            sanitize(&row.model),
                            usage_summary(&row.usage)
                        )
                    })
                    .collect();
                ("Models", rows, report.model_count)
            }
            Breakdown::Tools => {
                let rows = report
                    .tools
                    .iter()
                    .map(|row| {
                        format!(
                            "{} | {} recorded calls | {} est. saved",
                            sanitize(&row.name),
                            row.calls,
                            format_token_count(row.estimated_tokens_saved)
                        )
                    })
                    .collect();
                ("Tools", rows, report.tool_count)
            }
            Breakdown::Performance => {
                let rows = report
                    .performance
                    .iter()
                    .map(|row| {
                        let mean = row
                            .mean_ms
                            .map_or_else(|| "--".to_owned(), |ms| format!("{ms:.2}"));
                        let p95 = row
                            .p95_ms
                            .map_or_else(|| "--".to_owned(), |ms| format!("{ms:.2}"));
                        format!(
                            "{} | {} | {} samples | mean {mean} ms | p95 {p95} ms",
                            sanitize(&row.engine),
                            sanitize(&row.operation),
                            row.samples
                        )
                    })
                    .collect();
                (
                    "Performance | global profile",
                    rows,
                    report.performance.len(),
                )
            }
        };
        let shown = lines.len();
        if lines.is_empty() {
            lines.push(if matches!(self.breakdown, Breakdown::Performance) {
                "No global profile samples in this range".to_owned()
            } else {
                "No records in this range".to_owned()
            });
        }
        self.visible_rows = usize::from(detail.height.saturating_sub(2));
        self.offset = self
            .offset
            .min(lines.len().saturating_sub(self.visible_rows.max(1)));
        let visible = lines
            .into_iter()
            .skip(self.offset)
            .take(self.visible_rows)
            .collect::<Vec<_>>();
        let heading = if total > shown {
            format!(" {heading} | top {shown} of {total} ")
        } else {
            format!(" {heading} ")
        };
        let block = theme.panel().title(heading);
        frame.render_widget(Paragraph::new(visible.join("\n")).block(block), detail);
    }
}

/// Usage over time for the panel beside provider coverage.
pub(super) fn trend_lines(history: &HistoryView, width: u16, theme: Theme) -> Vec<Line<'static>> {
    let Some(report) = &history.report else {
        return vec![if history.unavailable {
            Line::styled("History unavailable", theme.error())
        } else {
            Line::styled("Loading history", theme.muted())
        }];
    };
    let width = usize::from(width).max(1);
    let mut lines = Vec::new();
    let costs: Vec<_> = report
        .buckets
        .iter()
        .map(|bucket| bucket.usage.estimated_cost_usd)
        .collect();
    let tokens: Vec<_> = report
        .buckets
        .iter()
        .map(|bucket| bucket.usage.recorded_tokens.map(|count| count as f64))
        .collect();
    let caption_width = TREND_CAPTION_WIDTH;
    plot(
        &mut lines,
        TREND_ESTIMATED_USD,
        &costs,
        |cost| {
            let amount = usd(cost);
            let room =
                width.saturating_sub(costs.len() + TREND_ESTIMATED_USD.len() + " peak   ".len());
            if amount.len() > room {
                format!("${cost:.1e}")
            } else {
                amount
            }
        },
        (caption_width, width),
        theme,
    );
    plot(
        &mut lines,
        "Tokens",
        &tokens,
        |count| format_token_count(count as u64),
        (caption_width, width),
        theme,
    );
    let end = report.end_unix_seconds_exclusive;
    lines.push(Line::styled(
        format!(
            "{}, {} to {} UTC",
            cadence(report.bucket_seconds),
            utc_stamp(report.start_unix_seconds),
            utc_stamp(end - end % 60)
        ),
        theme.muted(),
    ));
    let last = if has_partial_bucket(report) {
        " | last bin partial"
    } else {
        ""
    };
    lines.push(Line::styled(
        format!(". none, 0 zero{last} | coverage unmeasured"),
        theme.muted(),
    ));
    lines
}

fn has_partial_bucket(report: &HistoryReport) -> bool {
    report.buckets.last().is_some_and(|bucket| {
        bucket
            .end_unix_seconds_exclusive
            .saturating_sub(bucket.start_unix_seconds)
            < report.bucket_seconds
    })
}

fn cadence(bucket_seconds: u64) -> String {
    match bucket_seconds {
        SECONDS_PER_HOUR => "1h bins".to_owned(),
        seconds => format!("{}d bins", seconds / SECONDS_PER_DAY),
    }
}

fn usd(value: f64) -> String {
    if value > 0.0 && value < 0.01 {
        "<$0.01".to_owned()
    } else {
        format!("${value:.2}")
    }
}

fn sanitize(label: &str) -> String {
    label.chars().filter(|ch| !ch.is_control()).collect()
}

fn usage_summary(usage: &HistoricalUsage) -> String {
    let tokens = usage
        .recorded_tokens
        .map_or_else(|| "--".to_owned(), format_token_count);
    let estimated = usage
        .estimated_cost_usd
        .map_or_else(|| "--".to_owned(), usd);
    let reported = usage.reported_cost_usd.map_or_else(|| "--".to_owned(), usd);
    format!("{tokens} tokens | {estimated} est. | {reported} reported")
}

fn chart_lines(
    report: &HistoryReport,
    width: u16,
    stale: bool,
    theme: Theme,
) -> Vec<Line<'static>> {
    let width = usize::from(width).max(1);
    let mut lines = vec![Line::styled("Recorded ledger observations", theme.accent())];

    let last = report.buckets.last();
    let partial = has_partial_bucket(report);
    let legend = if partial {
        ". missing | 0 zero | * partial last bin"
    } else {
        ". missing | 0 zero"
    };

    for (label, values, format_peak) in [
        (
            "Est. USD",
            report
                .buckets
                .iter()
                .map(|b| b.usage.estimated_cost_usd)
                .collect::<Vec<_>>(),
            usd as fn(f64) -> String,
        ),
        (
            "Reported USD",
            report
                .buckets
                .iter()
                .map(|b| b.usage.reported_cost_usd)
                .collect(),
            usd,
        ),
        (
            "Tokens",
            report
                .buckets
                .iter()
                .map(|b| b.usage.recorded_tokens.map(|n| n as f64))
                .collect(),
            |n| format_token_count(n as u64),
        ),
    ] {
        plot(&mut lines, label, &values, format_peak, (0, width), theme);
    }

    lines.push(Line::raw(legend));
    if let Some((first, last)) = report.buckets.first().zip(last) {
        interval(
            &mut lines,
            "First UTC",
            first.start_unix_seconds,
            first.end_unix_seconds_exclusive,
            width,
        );
        let label = if partial { "Last UTC*" } else { "Last UTC" };
        interval(
            &mut lines,
            label,
            last.start_unix_seconds,
            last.end_unix_seconds_exclusive,
            width,
        );
    } else {
        interval(
            &mut lines,
            "Range UTC",
            report.start_unix_seconds,
            report.end_unix_seconds_exclusive,
            width,
        );
    }

    lines.extend([
        Line::raw("Historical coverage: unmeasured"),
        Line::raw("May include cumulative snapshots"),
    ]);
    let cadence = cadence(report.bucket_seconds);
    let freshness = if stale { "Stale since" } else { "Updated" };
    let updated = utc_stamp(report.end_unix_seconds_exclusive.saturating_sub(1));
    lines.push(Line::raw(format!("{cadence} | {freshness} {updated} UTC")));
    lines
}

fn interval(lines: &mut Vec<Line<'static>>, label: &str, start: u64, end: u64, width: usize) {
    let start = utc_stamp(start);
    let end = utc_stamp(end);
    let interval = format!("{label} {start} ..< {end}");
    if interval.len() <= width {
        lines.push(Line::raw(interval));
    } else {
        lines.push(Line::raw(format!("{label} {start}")));
        lines.push(Line::raw(format!("  ..< {end}")));
    }
}

fn utc_stamp(seconds: u64) -> String {
    let Some(utc) = i64::try_from(seconds)
        .ok()
        .and_then(|seconds| OffsetDateTime::from_unix_timestamp(seconds).ok())
    else {
        return format!("{seconds}s Unix");
    };
    let mut stamp = format!("{} {:02}:{:02}", utc.date(), utc.hour(), utc.minute());
    if utc.second() != 0 {
        use std::fmt::Write as _;
        let _ = write!(stamp, ":{:02}", utc.second());
    }
    stamp
}

fn plot(
    lines: &mut Vec<Line<'static>>,
    label: &str,
    values: &[Option<f64>],
    format_peak: impl Fn(f64) -> String,
    (caption_width, width): (usize, usize),
    theme: Theme,
) {
    let Some(peak) = values.iter().flatten().copied().reduce(f64::max) else {
        lines.push(Line::raw(format!("{label}: No recorded data")));
        return;
    };
    let levels = if matches!(theme, Theme::Monochrome) {
        ASCII_LEVELS
    } else {
        SPARKLINE_LEVELS
    };
    let scale = peak.max(f64::EPSILON);
    let chart: Vec<char> = values
        .iter()
        .map(|value| match value {
            None => '.',
            Some(value) if *value <= 0.0 => '0',
            Some(value) => {
                let top = (levels.len() - 1) as f64;
                levels[((value / scale) * top).round().clamp(0.0, top) as usize]
            }
        })
        .collect();
    let caption = format!("{label} peak {}", format_peak(peak));
    let caption = format!("{caption:<caption_width$}");
    if caption.len() + 2 + chart.len() <= width {
        let chart: String = chart.into_iter().collect();
        lines.push(Line::from(vec![
            Span::raw(format!("{caption}  ")),
            Span::styled(chart, theme.chart()),
        ]));
    } else {
        lines.push(Line::raw(caption));
        lines.extend(
            chart
                .chunks(width)
                .map(|row| Line::styled(row.iter().collect::<String>(), theme.chart())),
        );
    }
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::style::Color;

    use super::*;

    #[test]
    fn the_live_trend_fits_every_range_and_lines_up_its_charts() {
        let mut history = HistoryView::default();
        assert_eq!(
            trend_lines(&history, 55, Theme::Monochrome)[0].to_string(),
            "Loading history"
        );
        history.unavailable = true;
        assert_eq!(
            trend_lines(&history, 55, Theme::Monochrome)[0].to_string(),
            "History unavailable"
        );
        let bucket = |index: u64| HistoricalBucket {
            start_unix_seconds: index * SECONDS_PER_DAY,
            end_unix_seconds_exclusive: (index + 1) * SECONDS_PER_DAY,
            usage: HistoricalUsage {
                recorded_tokens: Some(index),
                estimated_cost_usd: (index > 0).then_some(index as f64 * 50.0),
                reported_cost_usd: None,
            },
        };
        history.report = Some(HistoryReport {
            start_unix_seconds: 0,
            end_unix_seconds_exclusive: 30 * SECONDS_PER_DAY,
            bucket_seconds: SECONDS_PER_DAY,
            buckets: (0..30).map(bucket).collect(),
            providers: Vec::new(),
            models: Vec::new(),
            model_count: 0,
            tools: Vec::new(),
            tool_count: 0,
            performance: Vec::new(),
        });
        let lines: Vec<_> = trend_lines(&history, 55, Theme::Monochrome)
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(lines.len(), 4, "{lines:?}");
        assert!(lines.iter().all(|line| line.len() <= 55), "{lines:?}");
        assert!(
            lines[0].starts_with("Est. USD peak $1450.00  ."),
            "{lines:?}"
        );
        assert!(lines[1].starts_with("Tokens peak 29"), "{lines:?}");
        assert_eq!(
            lines[2],
            "1d bins, 1970-01-01 00:00 to 1970-01-31 00:00 UTC"
        );
        assert_eq!(lines[3], ". none, 0 zero | coverage unmeasured");
        let last = history.report.as_mut().unwrap().buckets.last_mut().unwrap();
        last.end_unix_seconds_exclusive -= SECONDS_PER_HOUR;
        last.usage.estimated_cost_usd = Some(12_000_000_000.0);
        let lines: Vec<_> = trend_lines(&history, 55, Theme::Monochrome)
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(lines.len(), 4, "{lines:?}");
        assert!(lines.iter().all(|line| line.len() <= 55), "{lines:?}");
        let chart = lines[0]
            .strip_prefix("Est. USD peak $1.2e10")
            .unwrap()
            .trim();
        assert_eq!(chart.len(), 30);
        assert!(chart.ends_with('#'));
        assert!(lines[3].contains("last bin partial | coverage unmeasured"));

        history.report.as_mut().unwrap().buckets.truncate(10);
        let lines = trend_lines(&history, 55, Theme::Monochrome);
        assert_eq!(lines[0].to_string().len(), lines[1].to_string().len());

        // Recorded nothing: say so instead of drawing zeros.
        history.report.as_mut().unwrap().buckets.clear();
        assert_eq!(
            trend_lines(&history, 55, Theme::Monochrome)[0].to_string(),
            "Est. USD: No recorded data"
        );
    }

    #[test]
    fn lifetime_history_keeps_bounds_scope_and_all_points_in_a_compact_view() {
        const START: u64 = 1_742_342_400; // 2025-03-19 00:00 UTC
        const END: u64 = 1_760_087_554; // 2025-10-10 09:12:34 UTC (exclusive)
        const BUCKET_SECONDS: u64 = 7 * SECONDS_PER_DAY;
        let buckets = (0..30)
            .map(|index| {
                let start = START + index * BUCKET_SECONDS;
                let estimated = match index % 3 {
                    0 => Some(12.34),
                    1 => None,
                    _ => Some(0.0),
                };
                HistoricalBucket {
                    start_unix_seconds: start,
                    end_unix_seconds_exclusive: (start + BUCKET_SECONDS).min(END),
                    usage: HistoricalUsage {
                        recorded_tokens: Some(5_000),
                        estimated_cost_usd: estimated,
                        reported_cost_usd: Some(4.0),
                    },
                }
            })
            .collect();
        let mut view = HistoryView {
            range: HistoryRange::Lifetime,
            report: Some(HistoryReport {
                start_unix_seconds: START,
                end_unix_seconds_exclusive: END,
                bucket_seconds: BUCKET_SECONDS,
                buckets,
                providers: vec![
                    HistoricalProvider {
                        name: "claude".into(),
                        usage: HistoricalUsage {
                            estimated_cost_usd: Some(12.34),
                            ..Default::default()
                        },
                        cache_read_input_percent: Some(20.0),
                    },
                    HistoricalProvider {
                        name: "pi".into(),
                        usage: HistoricalUsage {
                            reported_cost_usd: Some(4.0),
                            ..Default::default()
                        },
                        cache_read_input_percent: None,
                    },
                ],
                models: vec![],
                model_count: 0,
                tools: vec![],
                tool_count: 0,
                performance: vec![],
            }),
            ..HistoryView::default()
        };

        // These are the content sizes available below the shell in 48×24 and 80×24.
        for (width, theme, peak) in [(48, Theme::Monochrome, '#'), (80, Theme::TrueColor, '█')] {
            let mut terminal = Terminal::new(TestBackend::new(width, 20)).unwrap();
            terminal
                .draw(|frame| view.render(frame, frame.area(), theme))
                .unwrap();
            let buffer = terminal.backend().buffer();
            let screen = buffer
                .content()
                .chunks(usize::from(width))
                .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n");

            let plot = format!("{peak}.0").repeat(10);
            for expected in [
                "Machine-wide",
                "Recorded ledger observations",
                "Historical coverage: unmeasured",
                "May include cumulative snapshots",
                "First UTC 2025-03-19 00:00 ..< 2025-03-26 00:00",
                "Last UTC* 2025-10-08 00:00",
                "..< 2025-10-10 09:12:34",
                "* partial last bin",
                "Est. USD peak $12.34",
                "Reported USD peak $4.00",
                plot.as_str(),
                "T Range | Esc Live",
                "claude",
                "pi |",
            ] {
                assert!(
                    screen.contains(expected),
                    "missing {expected} at {width}\n{screen}"
                );
            }
            let plot_cell = buffer
                .content()
                .iter()
                .find(|cell| cell.symbol().starts_with(peak))
                .unwrap();
            let foreground = if width == 48 {
                Color::Reset
            } else {
                Color::Rgb(67, 158, 174)
            };
            assert_eq!(plot_cell.fg, foreground);
        }
    }
}
