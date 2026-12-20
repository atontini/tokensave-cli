//! History chart and scrollable breakdowns for the Monitor.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};

use super::input::MonitorAction;
use crate::display::format_token_count;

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

    fn label(self) -> &'static str {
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

pub struct HistoryReport {
    pub as_of_unix_seconds: u64,
    pub bucket_seconds: u64,
    pub buckets: Vec<HistoricalUsage>,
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

    pub(super) fn render(&mut self, frame: &mut Frame<'_>, area: Rect) {
        let [header, chart, detail, footer] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(area.height.saturating_sub(4).min(6)),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .areas(area);
        let title = format!("Monitor History · {}", self.range.label());
        frame.render_widget(Paragraph::new(title), header);
        frame.render_widget(
            Paragraph::new("T Range · Tab Breakdown · ↑↓ Scroll · Esc Live"),
            footer,
        );

        let Some(report) = &self.report else {
            let status = if self.unavailable {
                "History unavailable"
            } else {
                "Loading history"
            };
            frame.render_widget(Paragraph::new(status), chart);
            return;
        };
        let hours = (report.as_of_unix_seconds / 3_600) % 24;
        let minutes = (report.as_of_unix_seconds / 60) % 60;
        let cadence = match report.bucket_seconds {
            3_600 => "1h bins".to_owned(),
            seconds => format!("{}d bins", seconds / 86_400),
        };
        let freshness = if self.stale { "Stale since" } else { "Updated" };
        let mut lines = vec![format!(
            "{cadence} · older → newer · {freshness} {hours:02}:{minutes:02} UTC"
        )];
        for (label, values, format_peak) in [
            (
                "Est. USD",
                report
                    .buckets
                    .iter()
                    .map(|b| b.estimated_cost_usd)
                    .collect(),
                usd as fn(f64) -> String,
            ),
            (
                "Reported USD",
                report.buckets.iter().map(|b| b.reported_cost_usd).collect(),
                usd,
            ),
            (
                "Tokens",
                report
                    .buckets
                    .iter()
                    .map(|b| b.recorded_tokens.map(|n| n as f64))
                    .collect(),
                |n| format_token_count(n as u64),
            ),
        ] {
            lines.push(chart_line(label, values, format_peak, chart.width));
        }
        frame.render_widget(
            Paragraph::new(lines.join("\n"))
                .block(
                    Block::default()
                        .borders(Borders::TOP)
                        .title(" . missing · 0 zero "),
                )
                .wrap(Wrap { trim: false }),
            chart,
        );

        let (heading, mut lines, total) = match self.breakdown {
            Breakdown::Providers => {
                let rows: Vec<_> = report
                    .providers
                    .iter()
                    .map(|row| {
                        let cache = row
                            .cache_read_input_percent
                            .map_or_else(String::new, |p| format!(" · {p:.1}% cached input"));
                        format!(
                            "{} · {}{cache}",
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
                            "{} / {} · {}",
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
                            "{} · {} recorded calls · {} est. saved",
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
                            .map_or_else(|| "—".to_owned(), |ms| format!("{ms:.2}"));
                        let p95 = row
                            .p95_ms
                            .map_or_else(|| "—".to_owned(), |ms| format!("{ms:.2}"));
                        format!(
                            "{} · {} · {} samples · mean {mean} ms · p95 {p95} ms",
                            sanitize(&row.engine),
                            sanitize(&row.operation),
                            row.samples
                        )
                    })
                    .collect();
                (
                    "Performance · global profile",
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
            format!(" {heading} · top {shown} of {total} ")
        } else {
            format!(" {heading} ")
        };
        frame.render_widget(
            Paragraph::new(visible.join("\n")).block(Block::bordered().title(heading)),
            detail,
        );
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
        .map_or_else(|| "—".to_owned(), format_token_count);
    let estimated = usage.estimated_cost_usd.map_or_else(|| "—".to_owned(), usd);
    let reported = usage.reported_cost_usd.map_or_else(|| "—".to_owned(), usd);
    format!("{tokens} tokens · {estimated} est. · {reported} reported")
}

fn chart_line(
    label: &str,
    values: Vec<Option<f64>>,
    format_peak: impl Fn(f64) -> String,
    width: u16,
) -> String {
    const LEVELS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let Some(peak) = values.iter().flatten().copied().reduce(f64::max) else {
        return format!("{label:<13} No recorded data");
    };
    let peak_text = format!("peak {}", format_peak(peak));
    if 16 + values.len() + peak_text.len() > usize::from(width) {
        return format!("{label:<13} {peak_text}");
    }
    let scale = peak.max(f64::EPSILON);
    let chart: String = values
        .into_iter()
        .map(|value| match value {
            None => '.',
            Some(value) if value <= 0.0 => '0',
            Some(value) => LEVELS[((value / scale) * 7.0).round().clamp(0.0, 7.0) as usize],
        })
        .collect();
    format!("{label:<13} {chart}  {peak_text}")
}
