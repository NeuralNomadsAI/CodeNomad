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

    pub fn color(color: Color) -> Self {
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

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn status_dot_is_round_and_uses_semantic_tokens() {
        for dark in [false, true] {
            let t = tokens(dark);
            let mut rt = Runtime::new(
                (),
                |_, cx| {
                    layout::render(cx, |_| {
                        rune::row()
                            .child(
                                StatusDot::service(ServiceDot::Ready)
                                    .key("svc-ready")
                                    .build(),
                            )
                            .child(
                                StatusDot::connection(ServiceDot::Error)
                                    .key("conn-err")
                                    .build(),
                            )
                            .child(
                                StatusDot::new(DotTone::Success)
                                    .compact()
                                    .key("compact")
                                    .label("Running")
                                    .build(),
                            )
                    })
                },
                (120.0, 40.0),
                Env::new(dark, 1.0),
            );
            rt.frame(0.0);
            let els = rt.elements();
            let svc = els
                .iter()
                .find(|n| n.key.as_deref() == Some("svc-ready"))
                .expect("service dot");
            assert_eq!(svc.fill, t.color("status-ready-fg"));
            assert_eq!(svc.rect[2], 8.0);
            assert_eq!(svc.rect[3], 8.0);
            assert_eq!(svc.radius, 4.0);

            let conn = els
                .iter()
                .find(|n| n.key.as_deref() == Some("conn-err"))
                .expect("connection dot");
            assert_eq!(conn.fill, t.color("status-error"));

            let compact = els
                .iter()
                .find(|n| n.key.as_deref() == Some("compact"))
                .expect("compact dot");
            assert_eq!(compact.rect[2], 6.0);
            assert_eq!(compact.radius, 3.0);
            assert_eq!(compact.role, "status");
        }
    }
}
