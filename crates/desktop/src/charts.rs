//! GPU-accelerated `iced::widget::canvas` telemetry charts for MasterMint:
//! - Live EIP-1559 Gas History Chart (base fee + max fee curves on hairline grid)
//! - RPC Latency comparison bar widget

use iced::mouse;
use iced::widget::canvas::{self, Frame, Geometry, Path, Stroke, Text};
use iced::widget::{Space, column, container, progress_bar, row, text};
use iced::{Alignment, Color, Element, Length, Point, Rectangle, Renderer, Size, Theme};

use crate::theme::{
    ACCENT_MINT_BRIGHT, BG_INPUT, BORDER_HAIRLINE, SEMANTIC_AMBER, SEMANTIC_RED, TEXT_MUTED,
    TEXT_PRIMARY, TEXT_SECONDARY,
};

#[derive(Debug, Clone)]
pub struct GasSample {
    pub label: String,
    pub base_fee_gwei: f64,
    pub max_fee_gwei: f64,
}

#[derive(Debug, Clone)]
pub struct GasHistoryChart {
    pub samples: Vec<GasSample>,
}

impl<Message> canvas::Program<Message> for GasHistoryChart {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());

        let pad_left = 12.0;
        let pad_right = 62.0;
        let pad_top = 18.0;
        let pad_bottom = 26.0;
        let plot_w = (bounds.width - pad_left - pad_right).max(10.0);
        let plot_h = (bounds.height - pad_top - pad_bottom).max(10.0);

        // Background fill
        frame.fill_rectangle(Point::ORIGIN, bounds.size(), BG_INPUT);

        if self.samples.len() < 2 {
            frame.fill_text(Text {
                content: "Waiting for EIP-1559 fee samples — click Quote Gas or wait for auto-tick"
                    .to_string(),
                position: Point::new(bounds.width * 0.5, bounds.height * 0.5),
                color: TEXT_MUTED,
                size: 13.0.into(),
                align_x: iced::alignment::Horizontal::Center.into(),
                align_y: iced::alignment::Vertical::Center,
                ..Text::default()
            });
            return vec![frame.into_geometry()];
        }

        let max_val = self
            .samples
            .iter()
            .map(|s| s.max_fee_gwei.max(s.base_fee_gwei))
            .fold(0.1_f64, f64::max);
        let min_val = self
            .samples
            .iter()
            .map(|s| s.base_fee_gwei.min(s.max_fee_gwei))
            .fold(max_val, f64::min)
            * 0.85;
        let span = (max_val - min_val).max(0.5);

        // 4 horizontal hairline gridlines + right-aligned gwei scale
        for step in 0..=3 {
            let ratio = step as f32 / 3.0;
            let y = pad_top + plot_h * ratio;
            let grid_line = Path::line(Point::new(pad_left, y), Point::new(pad_left + plot_w, y));
            frame.stroke(
                &grid_line,
                Stroke::default()
                    .with_width(1.0)
                    .with_color(BORDER_HAIRLINE),
            );
            let val = max_val - (span * ratio as f64);
            frame.fill_text(Text {
                content: format!("{val:.2} g"),
                position: Point::new(pad_left + plot_w + 8.0, y),
                color: TEXT_MUTED,
                size: 11.0.into(),
                align_y: iced::alignment::Vertical::Center,
                ..Text::default()
            });
        }

        let n = self.samples.len();
        let x_for =
            |idx: usize| -> f32 { pad_left + (idx as f32 / (n - 1).max(1) as f32) * plot_w };
        let y_for = |val: f64| -> f32 {
            let norm = ((val - min_val) / span).clamp(0.0, 1.0) as f32;
            pad_top + plot_h * (1.0 - norm)
        };

        // Soft mint area under max_fee curve
        let area_path = Path::new(|b| {
            b.move_to(Point::new(x_for(0), pad_top + plot_h));
            for (i, s) in self.samples.iter().enumerate() {
                b.line_to(Point::new(x_for(i), y_for(s.max_fee_gwei)));
            }
            b.line_to(Point::new(x_for(n - 1), pad_top + plot_h));
            b.close();
        });
        frame.fill(
            &area_path,
            Color {
                a: 0.11,
                ..ACCENT_MINT_BRIGHT
            },
        );

        // Base fee curve (muted slate)
        let base_path = Path::new(|b| {
            for (i, s) in self.samples.iter().enumerate() {
                let pt = Point::new(x_for(i), y_for(s.base_fee_gwei));
                if i == 0 {
                    b.move_to(pt);
                } else {
                    b.line_to(pt);
                }
            }
        });
        frame.stroke(
            &base_path,
            Stroke::default().with_width(1.5).with_color(TEXT_SECONDARY),
        );

        // Max fee curve (brand emerald/mint)
        let max_path = Path::new(|b| {
            for (i, s) in self.samples.iter().enumerate() {
                let pt = Point::new(x_for(i), y_for(s.max_fee_gwei));
                if i == 0 {
                    b.move_to(pt);
                } else {
                    b.line_to(pt);
                }
            }
        });
        frame.stroke(
            &max_path,
            Stroke::default()
                .with_width(2.2)
                .with_color(ACCENT_MINT_BRIGHT),
        );

        // Highlight latest point
        if let Some(last) = self.samples.last() {
            let pt = Point::new(x_for(n - 1), y_for(last.max_fee_gwei));
            let dot = Path::circle(pt, 4.0);
            frame.fill(&dot, ACCENT_MINT_BRIGHT);
        }

        // First and last timestamp labels along bottom
        if let (Some(first), Some(last)) = (self.samples.first(), self.samples.last()) {
            frame.fill_text(Text {
                content: first.label.clone(),
                position: Point::new(pad_left, bounds.height - 10.0),
                color: TEXT_MUTED,
                size: 10.0.into(),
                align_y: iced::alignment::Vertical::Center,
                ..Text::default()
            });
            frame.fill_text(Text {
                content: last.label.clone(),
                position: Point::new(pad_left + plot_w, bounds.height - 10.0),
                color: TEXT_MUTED,
                size: 10.0.into(),
                align_x: iced::alignment::Horizontal::Right.into(),
                align_y: iced::alignment::Vertical::Center,
                ..Text::default()
            });
        }

        // Legend top-left
        frame.fill_rectangle(
            Point::new(pad_left, 4.0),
            Size::new(8.0, 8.0),
            ACCENT_MINT_BRIGHT,
        );
        frame.fill_text(Text {
            content: "Max Fee".to_string(),
            position: Point::new(pad_left + 13.0, 8.0),
            color: TEXT_SECONDARY,
            size: 11.0.into(),
            align_y: iced::alignment::Vertical::Center,
            ..Text::default()
        });
        frame.fill_rectangle(
            Point::new(pad_left + 72.0, 4.0),
            Size::new(8.0, 8.0),
            TEXT_SECONDARY,
        );
        frame.fill_text(Text {
            content: "Base Fee".to_string(),
            position: Point::new(pad_left + 85.0, 8.0),
            color: TEXT_MUTED,
            size: 11.0.into(),
            align_y: iced::alignment::Vertical::Center,
            ..Text::default()
        });

        vec![frame.into_geometry()]
    }
}

/// Horizontal ranked latency indicator bar for an RPC endpoint.
pub fn latency_bar<'a, M: 'a>(
    label: String,
    latency_ms: Option<u64>,
    healthy: bool,
    block: Option<u64>,
) -> Element<'a, M> {
    let dot_color = if !healthy {
        SEMANTIC_RED
    } else if latency_ms.unwrap_or(999) < 150 {
        ACCENT_MINT_BRIGHT
    } else if latency_ms.unwrap_or(999) < 400 {
        SEMANTIC_AMBER
    } else {
        SEMANTIC_RED
    };

    let ms_text = latency_ms
        .map(|ms| format!("{ms} ms"))
        .unwrap_or_else(|| "offline".to_string());
    let blk_text = block
        .map(|b| format!("#{b}"))
        .unwrap_or_else(|| "--".to_string());
    let ratio = latency_ms
        .map(|ms| (ms as f32 / 600.0).clamp(0.05, 1.0))
        .unwrap_or(0.0);

    let bar_color = dot_color;
    let bar = progress_bar(0.0..=1.0, ratio)
        .girth(Length::Fixed(5.0))
        .style(move |_t: &Theme| progress_bar::Style {
            background: iced::Background::Color(BG_INPUT),
            bar: iced::Background::Color(bar_color),
            border: iced::Border {
                radius: 3.0.into(),
                ..Default::default()
            },
        });

    let dot =
        container(Space::new().width(8).height(8)).style(move |_t: &Theme| container::Style {
            background: Some(iced::Background::Color(dot_color)),
            border: iced::Border {
                radius: 4.0.into(),
                ..Default::default()
            },
            ..Default::default()
        });

    column![
        row![
            dot,
            text(label).size(13).color(TEXT_PRIMARY),
            Space::new().width(Length::Fill),
            text(blk_text).size(11).color(TEXT_MUTED),
            text(ms_text).size(12).color(dot_color),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
        bar,
    ]
    .spacing(5)
    .into()
}
