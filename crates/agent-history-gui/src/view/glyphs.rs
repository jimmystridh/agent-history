//! Icons the OpenCode theme lacks, drawn on its 16 pt grid with the same
//! rounded 1 pt strokes so they sit beside its own.

use rune::Icon;

pub static STAR: Icon = Icon {
    name: "agent-history-star",
    view: 16.0,
    body: r#"<path d="M8 2L9.62 6.38L14.28 6.56L10.62 9.45L11.88 13.94L8 11.35L4.12 13.94L5.38 9.45L1.72 6.56L6.38 6.38Z" stroke-linejoin="round" stroke="currentColor"/>"#,
};

pub static STAR_FILLED: Icon = Icon {
    name: "agent-history-star-filled",
    view: 16.0,
    body: r#"<path d="M8 2L9.62 6.38L14.28 6.56L10.62 9.45L11.88 13.94L8 11.35L4.12 13.94L5.38 9.45L1.72 6.56L6.38 6.38Z" stroke-linejoin="round" stroke="currentColor" fill="currentColor"/>"#,
};

/// The theme's archive box with an arrow out of it.
pub static RESTORE: Icon = Icon {
    name: "agent-history-restore",
    view: 16.0,
    body: r#"<path d="M2.5 5.5V13.5H13.5V5.5M2.5 5.5H1.5V2.5H14.5V5.5H13.5M2.5 5.5H13.5M8 12V7.5M6 9.5L8 7.5L10 9.5" stroke-linecap="round" stroke-linejoin="round" stroke="currentColor"/>"#,
};

/// A price tag, for Labels.
pub static TAG: Icon = Icon {
    name: "agent-history-tag",
    view: 16.0,
    body: r#"<path d="M2.5 2.5H7.9L13.5 8.1L8.1 13.5L2.5 7.9Z" stroke-linejoin="round" stroke="currentColor"/><circle cx="5.5" cy="5.5" r="1" fill="currentColor"/>"#,
};

pub static SPLIT: Icon = Icon {
    name: "agent-history-split",
    view: 16.0,
    body: r#"<rect x="1.5" y="2.5" width="13" height="11" rx="2" stroke="currentColor"/><path d="M8 3V13" stroke="currentColor"/>"#,
};
pub static STACK: Icon = Icon {
    name: "agent-history-stack",
    view: 16.0,
    body: r#"<rect x="1.5" y="2.5" width="13" height="11" rx="2" stroke="currentColor"/><path d="M2 8H14" stroke="currentColor"/>"#,
};
