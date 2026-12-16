//! Shared round status dots for services, connections, project tabs, launcher rows and status chips.
use crate::{Space, layout, tokens};
use rune::{Color, El, el};

const COMPACT_SIZE: f32 = 6.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceDot {
    Ready,
    Pending,
    Error,
    Stopped,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DotTone {
    /// Service-state ready ink (`status-ready-fg`).
    Ready,
    /// Service-state starting/pending ink (`status-starting-fg`).
    Pending,
    /// Service-state error ink (`status-error-fg`).
    Error,
    /// Inactive/stopped ink (`text-muted`).
    Stopped,
    /// Connection/availability success ink (`status-success`).
    Success,
    /// Connection/attention warning ink (`status-warning`).
    Warning,
    /// Connection/error danger ink (`status-error`).
    Danger,
    /// Pre-resolved semantic foreground token (session/tab badges).
    Color(Color),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DotSize {
    /// 6 px compact dot inside list status pills.
    Compact,
    /// Standard 8 px (`Space::Sm`) status dot.
    Standard,
}

pub struct StatusDot {
    tone: DotTone,
    size: DotSize,
    key: Option<String>,
    label: Option<String>,
}

impl StatusDot {
    pub fn new(tone: DotTone) -> Self {
        Self {
            tone,
            size: DotSize::Standard,
            key: None,
            label: None,
        }
    }

    pub fn service(state: ServiceDot) -> Self {
        Self::new(match state {
            ServiceDot::Ready => DotTone::Ready,
            ServiceDot::Pending => DotTone::Pending,
            ServiceDot::Error => DotTone::Error,
            ServiceDot::Stopped => DotTone::Stopped,
        })
    }

    pub fn connection(state: ServiceDot) -> Self {
        Self::new(match state {
            ServiceDot::Ready => DotTone::Success,
            ServiceDot::Pending => DotTone::Warning,
            ServiceDot::Error => DotTone::Danger,
            ServiceDot::Stopped => DotTone::Stopped,
        })
    }

    pub(crate) fn color(color: Color) -> Self {
        Self::new(DotTone::Color(color))
    }

    pub fn compact(mut self) -> Self {
        self.size = DotSize::Compact;
        self
    }

    pub fn size(mut self, size: DotSize) -> Self {
        self.size = size;
        self
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn build(self) -> El {
        self.build_for(layout::dark())
    }

    pub fn build_for(self, dark: bool) -> El {
        let t = tokens(dark);
        let side = match self.size {
            DotSize::Compact => COMPACT_SIZE,
            DotSize::Standard => t.space(Space::Sm).px(),
        };
        let fill = match self.tone {
            DotTone::Ready => t.color("status-ready-fg"),
            DotTone::Pending => t.color("status-starting-fg"),
            DotTone::Error => t.color("status-error-fg"),
            DotTone::Stopped => t.color("text-muted"),
            DotTone::Success => t.color("status-success"),
            DotTone::Warning => t.color("status-warning"),
            DotTone::Danger => t.color("status-error"),
            DotTone::Color(color) => color,
        };
        let mut dot = el().size(side, side).radius(side * 0.5).fill(fill);
        if let Some(key) = self.key {
            dot = dot.key(key);
        }
        if let Some(label) = self.label {
            dot.role("status").label(label)
        } else {
            dot.a11y_hidden()
        }
    }
}

/// Standard 8 px service status dot (MCP, plugins, services).
pub fn service(state: ServiceDot) -> El {
    StatusDot::service(state).build()
}
