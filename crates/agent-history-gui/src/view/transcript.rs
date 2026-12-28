//! The open Session's Transcript: a centered column of blocks in a
//! virtualised growth stack. Each row is memoised on its block's revision and
//! expansion, so a live append rebuilds only the rows that changed and only
//! new rows animate in.

use agent_history_lib::{EditChange, FileEdit, Part, ToolCall, ToolKind, ToolStatus, Transcript};
use rune::{
    col, el, icon, memo, row, text, Cursor, El, GrowthSpec, ScrollSpec, Spring, Transition,
};
use rune_kit::{Kit, Markdown, Spinner};
use rune_theme_opencode::icons;

use crate::blocks::{self, Block, BlockKind};
use crate::state::{App, ChildState, OpenSession};

pub const COLUMN_WIDTH: f32 = 760.0;
const OUTPUT_LINES: usize = 60;
const DIFF_LINES: usize = 400;

pub fn view(s: &App, k: &'static Kit, second: bool) -> El {
    let Some(open) = s.pane(second) else {
        return empty(
            k,
            if s.catalog.is_loaded() {
                "Select a session"
            } else {
                "Loading sessions…"
            },
        );
    };
    if let Some(error) = &open.error {
        if open.transcript.is_none() {
            return empty(k, &format!("Couldn't read this session: {error}"));
        }
    }
    if open.transcript.is_none() {
        return col()
            .key("transcript-loading")
            .w_full()
            .grow(1.0)
            .center()
            .child(Spinner::new().build(k));
    }
    let rows = open.blocks.len();
    col()
        .key(format!("transcript-scroll/{}", open.key.row_key()))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: true })
        .child(
            col()
                .key("transcript-rows")
                .w_full()
                .pt(24.0)
                .pb(48.0)
                .growth(GrowthSpec {
                    spring: Spring::new(0.28, 0.0),
                    ..GrowthSpec::default()
                })
                .virtual_rows(
                    rows,
                    64.0,
                    move |s: &App, i| {
                        s.pane(second)
                            .and_then(|open| {
                                let block = open.blocks.get(i)?;
                                Some(s.row_target(open, &block.key).into())
                            })
                            .unwrap_or_else(|| format!("missing/{i}").into())
                    },
                    move |s: &App, i| block_row(s, i, k, second),
                ),
        )
}

fn empty(k: &Kit, message: &str) -> El {
    col()
        .key("transcript-empty")
        .w_full()
        .grow(1.0)
        .center()
        .child(
            text(message.to_string())
                .font(k.ty.body)
                .color(k.c.text_faint),
        )
}

fn block_row(s: &App, i: usize, k: &'static Kit, second: bool) -> El {
    let Some(open) = s.pane(second) else {
        return el();
    };
    let (Some(block), Some(transcript)) = (open.blocks.get(i), open.transcript.as_ref()) else {
        return el();
    };
    let expanded = open.is_expanded(block);
    let found = s.split.second == second && s.current_find_match() == Some(block.key.as_str());
    let child_version = child_version(open, transcript, block);
    let turn = &transcript.turns[block.turn];
    let starts_turn = i == 0
        || open.blocks[i - 1].turn != block.turn
        || matches!(open.blocks[i - 1].kind, BlockKind::Notice(_));
    let version = (
        (
            block.revision,
            starts_turn,
            turn.timestamp_ms,
            turn.model.as_deref(),
        ),
        expanded,
        found,
        k.dark,
        child_version,
        (open.generation, open.pictures.revision),
        open.toggled.len(),
    );
    memo(
        format!("row/{}/{}", open.key.row_key(), block.key),
        version,
        || {
            let ctx = Ctx {
                app: s,
                open,
                transcript,
                prefix: "",
                depth: 0,
                k,
                cwd: open.meta.path.as_deref(),
            };
            let content = ctx.block(block, expanded);
            let content = if matches!(block.kind, BlockKind::User | BlockKind::Prose(_)) {
                let message = crate::state::block_text(open, block);
                content.on_secondary_press(move |_: &mut App, press, tx: &mut rune::Tx| {
                    let menu =
                        rune::PopupMenu::new().item(rune::PopupItem::new("copy", "Copy message"));
                    let message = message.clone();
                    tx.popup_menu(menu, press, move |_: &mut App, picked, tx| {
                        if picked == Some("copy") {
                            tx.copy(message.clone());
                        }
                    });
                })
            } else {
                content
            };
            let content = if starts_turn && !matches!(block.kind, BlockKind::Notice(_)) {
                let time = turn
                    .timestamp_ms
                    .and_then(chrono::DateTime::from_timestamp_millis)
                    .map(|t| t.with_timezone(&chrono::Local).format("%H:%M").to_string());
                let mut author = row().w_full().gap(8.).center_y();
                if turn.role == agent_history_lib::Role::User {
                    author = author.justify_end();
                } else {
                    author = author.child(
                        text(
                            turn.model
                                .clone()
                                .unwrap_or_else(|| open.meta.harness.label().to_string()),
                        )
                        .font(k.ty.small_medium)
                        .color(k.c.text_muted)
                        .truncate(),
                    );
                }
                col()
                    .w_full()
                    .gap(4.)
                    .child(
                        author
                            .children(time.map(|t| text(t).font(k.ty.small).color(k.c.text_faint))),
                    )
                    .child(content)
            } else {
                content
            };
            let framed = if found {
                content
                    .padding(6.0)
                    .radius(k.radius.md)
                    .outline(1.5, 2.0, k.c.border_focus)
            } else {
                content
            };
            row()
                .w_full()
                .justify_center()
                .px(28.0)
                .child(col().w_full().max_w(COLUMN_WIDTH).child(framed))
                .transition(Transition::asymmetric(
                    Transition::opacity().combined(Transition::offset(0.0, 6.0)),
                    Transition::identity(),
                ))
        },
    )
}

fn child_version(open: &OpenSession, transcript: &Transcript, block: &Block) -> u8 {
    let BlockKind::SubAgent(index) = block.kind else {
        return 0;
    };
    let Some(call) = transcript.turns[block.turn].parts[index].as_tool_call() else {
        return 0;
    };
    match open.children.get(&call.key) {
        None => 0,
        Some(ChildState::Loading) => 1,
        Some(ChildState::Loaded(_)) => 2,
        Some(ChildState::Failed(_)) => 3,
    }
}

/// What a block is drawn from: the Transcript it belongs to (the open one,
/// or a Child Session's), and the prefix its toggle keys carry.
struct Ctx<'a> {
    app: &'a App,
    open: &'a OpenSession,
    transcript: &'a Transcript,
    prefix: &'a str,
    depth: u8,
    k: &'static Kit,
    /// Paths under the Working directory are shown relative to it.
    cwd: Option<&'a str>,
}

impl Ctx<'_> {
    fn part(&self, block: &Block, index: usize) -> Option<&Part> {
        self.transcript.turns.get(block.turn)?.parts.get(index)
    }

    fn toggle_key(&self, key: &str) -> String {
        format!("{}{key}", self.prefix)
    }

    fn is_open(&self, key: &str, default: bool) -> bool {
        default != self.open.toggled.contains(&self.toggle_key(key))
    }

    fn block(&self, block: &Block, expanded: bool) -> El {
        let k = self.k;
        match &block.kind {
            BlockKind::User => self.user(block),
            BlockKind::Prose(index) => match self.part(block, *index) {
                Some(Part::Text { text, .. }) => crate::visual::reply(self.app, self.open, text, k)
                    .key(format!("md/{}", block.key))
                    .w_full()
                    .pb(14.0),
                _ => el(),
            },
            BlockKind::Thinking(index) => match self.part(block, *index) {
                Some(Part::Thinking { text, .. }) => self.thinking(block, text, expanded),
                _ => el(),
            },
            BlockKind::Notice(index) => match self.part(block, *index) {
                Some(Part::Notice { text: notice, .. }) => row()
                    .w_full()
                    .justify_center()
                    .py(10.0)
                    .child(text(notice.clone()).font(k.ty.small).color(k.c.text_faint)),
                _ => el(),
            },
            BlockKind::Steps(indices) => {
                let calls: Vec<&ToolCall> = indices
                    .iter()
                    .filter_map(|index| self.part(block, *index).and_then(Part::as_tool_call))
                    .collect();
                self.steps(block, &calls, expanded)
            }
            BlockKind::Edit(index) => match self.part(block, *index).and_then(Part::as_tool_call) {
                Some(call) => self.edit(block, call, expanded),
                None => el(),
            },
            BlockKind::SubAgent(index) => {
                match self.part(block, *index).and_then(Part::as_tool_call) {
                    Some(call) => self.sub_agent(block, call, expanded),
                    None => el(),
                }
            }
        }
    }

    fn user(&self, block: &Block) -> El {
        let k = self.k;
        let turn = &self.transcript.turns[block.turn];
        let mut body = col().gap(8.).shrink();
        for part in &turn.parts {
            let value = match part {
                Part::Answer {
                    question, answer, ..
                } => {
                    body = body.child(
                        text(question.clone())
                            .font(k.ty.ui)
                            .color(k.c.text_muted)
                            .wrap_anywhere()
                            .selectable(true),
                    );
                    answer
                }
                Part::Text { text, .. } => text,
                _ => continue,
            };
            body = body.child(
                text(value.clone())
                    .font(k.ty.body)
                    .color(k.c.text_base)
                    .wrap_anywhere()
                    .selectable(true),
            );
        }
        row().w_full().justify_end().pt(6.0).pb(18.0).child(
            col()
                .max_w(COLUMN_WIDTH * 0.8)
                .shrink()
                .px(14.0)
                .py(10.0)
                .radius(k.radius.lg)
                .fill(k.c.surface_raised_base)
                .border(1.0, k.c.border_weak)
                .child(body),
        )
    }

    fn disclosure(&self, key: &str, expanded: bool, lead: El, label: El) -> El {
        let k = self.k;
        let session = self.open.key.clone();
        let toggle = self.toggle_key(key);
        let chevron = icon(&icons::CHEVRON_RIGHT, 12.0)
            .color(k.c.icon_faint)
            .rotate(if expanded { 90.0 } else { 0.0 });
        row()
            .key(format!("toggle/{toggle}"))
            .w_full()
            .h(28.0)
            .gap(8.0)
            .center_y()
            .radius(k.radius.sm)
            .cursor(Cursor::Pointer)
            .hover_fill(k.c.surface_hover)
            .role("button")
            .expanded(expanded)
            .on_press(move |s: &mut App| {
                s.select(session.clone());
                s.toggle_block(&toggle);
            })
            .child(lead)
            .child(label.shrink())
            .child(chevron)
    }

    fn thinking(&self, block: &Block, body: &str, expanded: bool) -> El {
        let k = self.k;
        let lead = icon(&icons::BRAIN, 14.0).color(k.c.icon_muted);
        let label = text("Thinking").font(k.ty.ui).color(k.c.text_muted);
        let mut column = col()
            .w_full()
            .pb(10.0)
            .child(self.disclosure(&block.key, expanded, lead, label));
        if expanded {
            column = column.child(
                col().w_full().pl(22.0).pt(4.0).child(
                    text(body.to_string())
                        .font(k.ty.ui)
                        .color(k.c.text_muted)
                        .wrap_anywhere()
                        .selectable(true),
                ),
            );
        }
        column
    }

    fn steps(&self, block: &Block, calls: &[&ToolCall], expanded: bool) -> El {
        let k = self.k;
        let lead = status_glyph(blocks::steps_status(calls), k)
            .unwrap_or_else(|| icon(&icons::TERMINAL, 14.0).color(k.c.icon_muted));
        let label = text(blocks::steps_summary(calls))
            .font(k.ty.ui)
            .color(k.c.text_muted)
            .truncate();
        let mut column = col()
            .w_full()
            .pb(10.0)
            .child(self.disclosure(&block.key, expanded, lead, label));
        if expanded {
            let rows = calls.iter().map(|call| self.call_row(call));
            column = column.child(
                col()
                    .w_full()
                    .ml(6.0)
                    .pl(14.0)
                    .border_sides([0.0, 0.0, 0.0, 1.0], k.c.border_weak)
                    .gap(2.0)
                    .children(rows),
            );
        }
        column
    }

    fn call_row(&self, call: &ToolCall) -> El {
        let k = self.k;
        let key = format!("call/{}", call.key);
        let open = self.is_open(&key, false);
        let kind_icon = match call.kind {
            ToolKind::Read => &icons::OPEN_FILE,
            ToolKind::Search => &icons::MAGNIFYING_GLASS,
            ToolKind::Command => &icons::TERMINAL,
            ToolKind::Edit => &icons::EDIT,
            ToolKind::SubAgent => &icons::TASK,
            ToolKind::Other => &icons::DOT_GRID,
        };
        let lead = status_glyph(call.status, k)
            .unwrap_or_else(|| icon(kind_icon, 13.0).color(k.c.icon_faint));
        let target = if call.target.is_empty() {
            call.name.clone()
        } else {
            call.target.clone()
        };
        let mut label = row()
            .gap(6.0)
            .center_y()
            .child(
                text(blocks::tool_verb(call))
                    .font(k.ty.ui)
                    .color(k.c.text_muted),
            )
            .child(
                text(first_line(&target))
                    .font(k.ty.mono)
                    .color(k.c.text_base)
                    .truncate(),
            );
        if let Some(ms) = call.duration_ms {
            label = label.child(text(duration(ms)).font(k.ty.small).color(k.c.text_faint));
        }
        let mut column = col()
            .w_full()
            .child(self.disclosure(&key, open, lead, label));
        if open {
            column = column.child(self.output(call));
        }
        column
    }

    fn output(&self, call: &ToolCall) -> El {
        let k = self.k;
        let body = match call.output.as_deref().map(str::trim_end) {
            Some("") | None => "No output".to_string(),
            Some(output) => clip_lines(output, OUTPUT_LINES),
        };
        let mut column = col().w_full().pl(22.0).pt(2.0).pb(8.0);
        if let Some(code) = call.exit_code {
            column = column.child(
                text(format!("Exit code {code}"))
                    .font(k.ty.small_medium)
                    .color(if code == 0 {
                        k.c.text_muted
                    } else {
                        k.c.warning.icon
                    })
                    .pb(4.),
            );
        }
        if call.kind == ToolKind::Command && !call.target.is_empty() {
            column = column.child(
                text(format!("$ {}", call.target))
                    .font(k.ty.mono)
                    .color(k.c.text_muted)
                    .wrap_anywhere()
                    .pb(4.0),
            );
        }
        column.child(
            col()
                .w_full()
                .px(12.0)
                .py(10.0)
                .radius(k.radius.md)
                .fill(k.c.surface_weak)
                .child(
                    text(body)
                        .font(k.ty.mono)
                        .color(k.c.text_base)
                        .wrap_anywhere()
                        .selectable(true),
                ),
        )
    }

    fn edit(&self, block: &Block, call: &ToolCall, expanded: bool) -> El {
        let k = self.k;
        let (added, removed) = call.diff_stats();
        let lead = status_glyph(call.status, k)
            .unwrap_or_else(|| icon(&icons::EDIT, 14.0).color(k.c.icon_muted));
        let verb = edit_verb(call);
        let path = edit_target(call, self.cwd);
        let label = row()
            .gap(6.0)
            .center_y()
            .child(text(verb).font(k.ty.ui).color(k.c.text_muted))
            .child(
                text(path)
                    .font(k.ty.mono)
                    .color(k.c.text_base)
                    .truncate_head(),
            )
            .child(
                text(format!("+{added}"))
                    .font(k.ty.small_medium)
                    .color(k.c.success.fg),
            )
            .child(
                text(format!("−{removed}"))
                    .font(k.ty.small_medium)
                    .color(k.c.danger.fg),
            );
        let mut column = col()
            .w_full()
            .pb(10.0)
            .child(self.disclosure(&block.key, expanded, lead, label));
        if expanded {
            let diffs = call.edits.iter().enumerate().map(|(i, edit)| {
                let source = diff_markdown(edit, call.edits.len() > 1, self.cwd);
                Markdown::new(source)
                    .wrap_anywhere(true)
                    .build(k)
                    .key(format!("diff/{}/{i}", block.key))
                    .w_full()
            });
            column = column.child(col().w_full().pl(22.0).pt(4.0).gap(8.0).children(diffs));
            if call.status == ToolStatus::Failed {
                column = column.child(self.output(call));
            }
        }
        column
    }

    fn sub_agent(&self, block: &Block, call: &ToolCall, expanded: bool) -> El {
        let k = self.k;
        let lead = status_glyph(call.status, k)
            .unwrap_or_else(|| icon(&icons::TASK, 14.0).color(k.c.icon_muted));
        let target = if call.target.is_empty() {
            "Sub-agent".to_string()
        } else {
            first_line(&call.target)
        };
        let label = row()
            .gap(6.0)
            .center_y()
            .child(
                text(blocks::tool_verb(call))
                    .font(k.ty.ui)
                    .color(k.c.text_muted),
            )
            .child(
                text(target)
                    .font(k.ty.ui_medium)
                    .color(k.c.text_base)
                    .truncate(),
            );
        let turn = block.turn;
        let index = match block.kind {
            BlockKind::SubAgent(index) => index,
            _ => 0,
        };
        let session = self.open.key.clone();
        let toggle = self.toggle_key(&block.key);
        let header = self.disclosure(&block.key, expanded, lead, label);
        let header = if self.depth == 0 {
            header.on_press(move |s: &mut App| {
                s.select(session.clone());
                s.toggle_child(&toggle, turn, index);
            })
        } else {
            header
        };
        let mut column = col().w_full().pb(10.0).child(header);
        if !expanded {
            return column;
        }
        let body = match self.open.children.get(&call.key) {
            _ if self.depth > 0 || call.child.is_none() => self.output(call),
            None | Some(ChildState::Loading) => row().py(8.0).child(Spinner::new().build(k)),
            Some(ChildState::Failed(error)) => {
                text(error.clone()).font(k.ty.small).color(k.c.text_faint)
            }
            Some(ChildState::Loaded(child)) => {
                let prefix = format!("{}child/{}/", self.prefix, call.key);
                let ctx = Ctx {
                    app: self.app,
                    open: self.open,
                    transcript: child,
                    prefix: &prefix,
                    depth: self.depth + 1,
                    k,
                    cwd: self.cwd,
                };
                let child_blocks = blocks::blocks(child);
                let rows: Vec<El> = child_blocks
                    .iter()
                    .map(|child_block| {
                        let expanded = ctx.is_open(&child_block.key, false);
                        ctx.block(child_block, expanded)
                            .key(format!("{prefix}{}", child_block.key))
                    })
                    .collect();
                col().w_full().children(rows)
            }
        };
        column = column.child(
            col()
                .w_full()
                .ml(6.0)
                .pl(16.0)
                .pt(6.0)
                .border_sides([0.0, 0.0, 0.0, 1.0], k.c.border_weak)
                .child(body),
        );
        column
    }
}

fn status_glyph(status: ToolStatus, k: &Kit) -> Option<El> {
    match status {
        ToolStatus::Running => Some(Spinner::new().build(k).size(14.0, 14.0)),
        ToolStatus::Failed => Some(icon(&icons::CIRCLE_X, 14.0).color(k.c.danger.icon)),
        ToolStatus::Succeeded => None,
    }
}

fn edit_verb(call: &ToolCall) -> &'static str {
    match call.edits.first().map(|edit| &edit.change) {
        _ if call.status == ToolStatus::Running => "Editing",
        Some(EditChange::Write { .. }) => "Wrote",
        Some(EditChange::Delete) => "Deleted",
        _ => "Edited",
    }
}

fn edit_target(call: &ToolCall, cwd: Option<&str>) -> String {
    match call.edits.as_slice() {
        [] => relative(&call.target, cwd).to_string(),
        [edit] => relative(&edit.path, cwd).to_string(),
        [first, rest @ ..] => format!("{} and {} more", relative(&first.path, cwd), rest.len()),
    }
}

/// `path` without the Working directory in front of it.
pub fn relative<'a>(path: &'a str, cwd: Option<&str>) -> &'a str {
    let Some(cwd) = cwd
        .map(|cwd| cwd.trim_end_matches('/'))
        .filter(|cwd| !cwd.is_empty())
    else {
        return path;
    };
    path.strip_prefix(cwd)
        .and_then(|rest| rest.strip_prefix('/'))
        .unwrap_or(path)
}

fn first_line(text: &str) -> String {
    let line = text.lines().next().unwrap_or_default();
    if text.lines().nth(1).is_some() {
        format!("{line} …")
    } else {
        line.to_string()
    }
}

fn duration(ms: i64) -> String {
    if ms < 1000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{:.1}s", ms as f64 / 1000.0)
    } else {
        format!("{}m {}s", ms / 60_000, (ms % 60_000) / 1000)
    }
}

pub fn clip_lines(text: &str, max: usize) -> String {
    let total = text.lines().count();
    if total <= max {
        return text.to_string();
    }
    let kept: Vec<&str> = text.lines().take(max).collect();
    format!("{}\n… {} more lines", kept.join("\n"), total - max)
}

/// A ```diff fence for one file edit, headed by its path when a call edits several.
pub fn diff_markdown(edit: &FileEdit, with_path: bool, cwd: Option<&str>) -> String {
    let body = match &edit.change {
        EditChange::Replace { old, new } => similar::TextDiff::from_lines(old, new)
            .unified_diff()
            .context_radius(3)
            .missing_newline_hint(false)
            .to_string()
            .trim_end_matches('\n')
            .to_string(),
        EditChange::Write { content } => content
            .lines()
            .map(|line| format!("+{line}"))
            .collect::<Vec<_>>()
            .join("\n"),
        EditChange::Diff { unified } => unified.trim_end().to_string(),
        EditChange::Delete => "- (file deleted)".to_string(),
    };
    let body = clip_lines(&body, DIFF_LINES);
    let longest_run = body.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest_run.max(2) + 1);
    let heading = if with_path {
        format!("`{}`\n\n", relative(&edit.path, cwd))
    } else {
        String::new()
    };
    format!("{heading}{fence}diff\n{body}\n{fence}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diffs_show_changed_lines_that_look_like_file_headers() {
        let edit = FileEdit {
            path: "schema.sql".into(),
            change: EditChange::Replace {
                old: "-- users\nselect 1;\n".into(),
                new: "++ people\nselect 1;\n".into(),
            },
        };
        assert_eq!(
            diff_markdown(&edit, false, None),
            "```diff\n@@ -1,2 +1,2 @@\n--- users\n+++ people\n select 1;\n```"
        );
    }

    #[test]
    fn diff_fences_outrun_backticks_in_the_content() {
        let edit = FileEdit {
            path: "README.md".into(),
            change: EditChange::Replace {
                old: "a\n".into(),
                new: "```rust\nb\n```\n".into(),
            },
        };
        let source = diff_markdown(&edit, false, None);
        assert!(source.starts_with("````diff\n"), "{source}");
        assert!(source.contains("-a"));
        assert!(source.contains("+```rust"));
        assert!(source.ends_with("\n````"));
    }

    #[test]
    fn paths_under_the_working_directory_read_relative() {
        assert_eq!(relative("/repo/src/a.rs", Some("/repo")), "src/a.rs");
        assert_eq!(relative("/repo/src/a.rs", Some("/repo/")), "src/a.rs");
        assert_eq!(
            relative("/repository/a.rs", Some("/repo")),
            "/repository/a.rs"
        );
        assert_eq!(relative("src/a.rs", None), "src/a.rs");
    }

    #[test]
    fn long_output_is_clipped_with_a_count() {
        let output: String = (0..100).map(|i| format!("line {i}\n")).collect();
        let clipped = clip_lines(&output, 60);
        assert!(clipped.ends_with("… 40 more lines"));
        assert_eq!(duration(2_100), "2.1s");
    }
}
