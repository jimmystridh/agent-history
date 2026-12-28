use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use pulldown_cmark::{CodeBlockKind, Event, Parser, Tag};
use rune::{col, el, row, text, El, Pixels};
use rune_kit::{Kit, Markdown};
use serde::Deserialize;

use crate::state::{App, OpenSession};
use crate::workers::Message;

pub struct Bitmap {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}
type Picture = (Pixels, f32);
#[derive(Default)]
pub struct Pictures {
    pub revision: u64,
    requests: OnceCell<std::sync::mpsc::Sender<(PathBuf, PathBuf)>>,
    active: std::sync::Arc<()>,
    cache: RefCell<HashMap<PathBuf, Option<Picture>>>,
}

fn read(root: &Path, path: &Path) -> Option<Bitmap> {
    const MAX: u64 = 12 * 1024 * 1024;
    let root = root.canonicalize().ok()?;
    root.parent()?;
    let path = path.canonicalize().ok()?;
    if !path.starts_with(&root) || !path.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX {
        return None;
    }
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let loaded = reader.decode().ok()?;
    let pixels = if loaded.width() > 1200 || loaded.height() > 720 {
        loaded.thumbnail(1200, 720)
    } else {
        loaded
    }
    .into_rgba8();
    Some(Bitmap {
        width: pixels.width(),
        height: pixels.height(),
        rgba: pixels.into_raw(),
    })
}

impl Pictures {
    pub fn finish(&mut self, path: PathBuf, image: Option<Bitmap>) {
        if let Some(slot) = self.cache.get_mut().get_mut(&path) {
            *slot = image.map(|p| {
                (
                    Pixels::from_rgba(p.width, p.height, p.rgba),
                    p.width as f32 / p.height as f32,
                )
            });
            self.revision += 1;
        }
    }

    fn image(&self, s: &App, open: &OpenSession, url: &str, k: &Kit) -> Option<El> {
        if url.contains("://") || url.starts_with("data:") || url.starts_with("//") {
            return None;
        }
        let root = PathBuf::from(open.meta.path.as_deref()?);
        if !root.is_absolute() || s.demo.as_ref().is_some_and(|d| !root.starts_with(d.path())) {
            return None;
        }
        let path = root.join(url.replace("%20", " "));
        if !path.starts_with(&root)
            || path
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return None;
        }
        if !matches!(
            path.extension()?.to_str()?.to_ascii_lowercase().as_str(),
            "png" | "jpg" | "jpeg" | "gif" | "webp"
        ) {
            return None;
        }
        let mut cache = self.cache.borrow_mut();
        if let Some(entry) = cache.get(&path) {
            let (pixels, ratio) = entry.as_ref()?;
            return Some(
                col()
                    .w_full()
                    .max_w((ratio * 310.).min(690.))
                    .gap(4.)
                    .child(
                        el().w_full()
                            .key("reply-picture")
                            .aspect_ratio(*ratio)
                            .pixels(pixels)
                            .clip_rounded(6.),
                    )
                    .child(
                        text(path.file_name()?.to_string_lossy().to_string())
                            .font(k.ty.small)
                            .color(k.c.text_muted),
                    ),
            );
        }
        if cache.len() < 12 {
            cache.insert(path.clone(), None);
            let requests = self.requests.get_or_init(|| {
                let (tx, rx) = std::sync::mpsc::channel::<(PathBuf, PathBuf)>();
                let generation = open.generation;
                let active = std::sync::Arc::downgrade(&self.active);
                let out = s.workers.outbox();
                let demo = s.demo.as_ref().map(|d| d.path().to_owned());
                std::thread::spawn(move || {
                    for (root, path) in rx {
                        if active.upgrade().is_none() {
                            break;
                        }
                        let allowed = demo.as_ref().is_none_or(|d| {
                            root.canonicalize()
                                .ok()
                                .zip(d.canonicalize().ok())
                                .is_some_and(|(p, r)| p.starts_with(r))
                        });
                        let result = if allowed { read(&root, &path) } else { None };
                        if !out.send(Message::Picture(generation, path, result)) {
                            break;
                        }
                    }
                });
                tx
            });
            let _ = requests.send((root, path));
        }
        None
    }
}

#[derive(Deserialize)]
struct Chart {
    title: String,
    bars: Vec<(String, f64)>,
}

pub(crate) fn chart(source: &str, k: &Kit) -> Option<El> {
    let chart: Chart = serde_json::from_str(source).ok()?;
    if chart.title.len() > 180
        || chart.bars.is_empty()
        || chart.bars.len() > 20
        || chart
            .bars
            .iter()
            .any(|(label, v)| label.len() > 90 || !v.is_finite() || *v < 0.)
    {
        return None;
    }
    let max = chart
        .bars
        .iter()
        .map(|(_, v)| *v)
        .fold(0., f64::max)
        .max(f64::MIN_POSITIVE);
    let mut card = col()
        .w_full()
        .padding(15.)
        .radius(k.radius.lg)
        .border(1., k.c.border_weak)
        .gap(10.)
        .child(
            text(chart.title)
                .font(k.ty.ui_medium)
                .color(k.c.text_base)
                .wrap_anywhere(),
        );
    for (name, value) in chart.bars {
        card = card.child(
            row()
                .w_full()
                .gap(10.)
                .center_y()
                .child(
                    text(name)
                        .font(k.ty.small)
                        .color(k.c.text_muted)
                        .w_frac(0.25)
                        .truncate(),
                )
                .child(
                    row()
                        .grow(1.)
                        .h(12.)
                        .fill(k.c.surface_raised_base)
                        .radius(4.)
                        .child(
                            el().h_full()
                                .w_frac((value / max) as f32)
                                .fill(k.c.border_focus)
                                .radius(4.),
                        ),
                )
                .child(
                    text(value.to_string())
                        .font(k.ty.small_medium)
                        .color(k.c.text_base),
                ),
        );
    }
    Some(card.key("reply-chart"))
}

fn diagram(source: &str, k: &Kit) -> Option<El> {
    let mut lines = source
        .split(['\n', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let header = lines.next()?;
    if !matches!(
        header,
        "flowchart LR" | "graph LR" | "flowchart TD" | "graph TD" | "flowchart TB" | "graph TB"
    ) {
        return None;
    }
    let vertical = !header.ends_with("LR");
    let mut group = col().w_full().gap(6.);
    let mut count = 0;
    for line in lines {
        let nodes: Vec<_> = line.split("-->").map(str::trim).collect();
        if nodes.len() < 2
            || nodes.len() > 8
            || count > 15
            || nodes
                .iter()
                .any(|n| n.is_empty() || n.len() > 120 || n.contains(['{', '|', '<', '>']))
        {
            return None;
        }
        let mut chain = if vertical {
            col().center()
        } else {
            row().center_y()
        }
        .w_full()
        .gap(6.);
        for (i, node) in nodes.iter().enumerate() {
            if i > 0 {
                chain = chain.child(
                    text(if vertical { "↓" } else { "→" })
                        .font(k.ty.ui_medium)
                        .color(k.c.text_muted),
                );
            }
            let label = node
                .split_once('[')
                .and_then(|(_, s)| s.strip_suffix(']'))
                .unwrap_or(node)
                .trim_matches('"');
            chain = chain.child(
                col()
                    .grow(1.)
                    .min_w(0.)
                    .padding(10.)
                    .center()
                    .radius(k.radius.md)
                    .border(1., k.c.border_focus)
                    .child(
                        text(label.to_owned())
                            .wrap_anywhere()
                            .color(k.c.text_base)
                            .font(k.ty.ui_medium),
                    ),
            );
        }
        group = group.child(chain);
        count += 1;
    }
    (count > 0).then(|| group.key("reply-diagram"))
}

fn markdown(open: &OpenSession, source: &str, k: &'static Kit) -> El {
    let key = open.key.clone();
    Markdown::new(source.to_owned())
        .wrap_anywhere(true)
        .selectable(true)
        .on_link_tx(move |s: &mut App, link: &str, tx: &mut rune::Tx| {
            s.select(key.clone());
            s.follow_link(link, tx)
        })
        .build(k)
        .w_full()
}

pub fn reply(s: &App, open: &OpenSession, source: &str, k: &'static Kit) -> El {
    if source.len() > 512 * 1024
        || !(source.contains("![") || source.contains("visual") || source.contains("mermaid"))
    {
        return markdown(open, source, k);
    }
    let mut parts = col().w_full().gap(12.);
    let mut from = 0;
    let mut count = 0;
    for (event, span) in Parser::new(source).into_offset_iter() {
        if span.start < from || count >= 24 {
            continue;
        }
        let visual = match event {
            Event::Start(Tag::Image { dest_url, .. }) => open.pictures.image(s, open, &dest_url, k),
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(lang)))
                if matches!(lang.as_ref(), "visual" | "mermaid") =>
            {
                let Some((header, body)) = source[span.clone()].split_once('\n') else {
                    continue;
                };
                let fence = header.trim().trim_end_matches(lang.as_ref()).trim();
                let Some(body) = body.trim_end().strip_suffix(fence) else {
                    continue;
                };
                if lang.as_ref() == "visual" {
                    chart(body.trim(), k)
                } else {
                    diagram(body.trim(), k)
                }
            }
            _ => None,
        };
        if let Some(view) = visual {
            let before = source[from..span.start].trim();
            if !before.is_empty() {
                parts = parts.child(markdown(open, before, k));
            }
            parts = parts.child(view);
            from = span.end;
            count += 1;
        }
    }
    if count == 0 {
        return markdown(open, source, k);
    }
    let after = source[from..].trim();
    if !after.is_empty() {
        parts = parts.child(markdown(open, after, k));
    }
    parts
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{demo_app, spec};
    #[test]
    fn recorded_replies_render_charts_and_diagrams() {
        let mut rt = rune::App::new(spec(|| demo_app(false)))
            .headless_runtime((1280., 820.), rune::Env::new(true, 1.));
        let scene = crate::scenes::SCENES
            .iter()
            .find(|(name, _)| *name == "visual-reply")
            .unwrap()
            .1;
        rt.update(move |s, _| scene(s));
        for _ in 0..8 {
            rt.frame(1. / 60.);
        }
        for key in ["reply-chart", "reply-diagram"] {
            assert!(rt.presented(key).is_some(), "{key}");
        }
    }
    #[test]
    fn a_markdown_image_arrives_from_the_worker_and_is_painted() {
        let mut rt = rune::App::new(spec(|| demo_app(false)))
            .headless_runtime((1180., 820.), rune::Env::new(true, 1.));
        rt.update(|s, _| {
            crate::scenes::open(s, "Fix flaky webhook");
            let dir = s.demo.as_ref().unwrap().path();
            std::fs::write(
                dir.join("sample.png"),
                include_bytes!("../tests/golden/codex-dark.png"),
            )
            .unwrap();
            let open = s.open.as_mut().unwrap();
            open.meta.path = Some(dir.display().to_string());
            open.generation = 0;
            let mut transcript = agent_history_lib::Transcript::default();
            transcript.turns.push(agent_history_lib::Turn {
                key: "image".into(),
                role: agent_history_lib::Role::Assistant,
                timestamp_ms: None,
                model: None,
                parts: vec![agent_history_lib::Part::Text {
                    key: "photo".into(),
                    text: "![Sample](sample.png)".into(),
                }],
            });
            open.blocks = crate::blocks::blocks(&transcript);
            open.transcript = Some(std::sync::Arc::new(transcript));
        });
        // The first frame starts the image worker and can include cold font loading.
        rt.frame(1. / 60.);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(8);
        while rt.presented("reply-picture").is_none() {
            rt.update(|s, _| {
                s.drain();
            });
            rt.frame(1. / 60.);
            if rt.presented("reply-picture").is_some() {
                break;
            }
            assert!(std::time::Instant::now() < until, "image did not render");
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
    }

    #[test]
    fn local_images_are_decoded_within_the_working_directory() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let path = root.join("sample.png");
        std::fs::write(&path, include_bytes!("../tests/golden/codex-dark.png")).unwrap();
        let pic = read(&root, &path).unwrap();
        assert!(pic.width <= 1200 && pic.height <= 720);
        std::fs::rename(&path, d.path().join("outside.png")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(d.path().join("outside.png"), &path).unwrap();
        assert!(read(&root, &path).is_none());
        let k = rune_theme_opencode::kit(false);
        assert!(chart(r#"{"title":"bad","bars":[["x",-1]]}"#, k).is_none());
        assert!(diagram("flowchart LR\nA-->B", k).is_some());
        assert!(diagram("graph TD\n<script>", k).is_none());
    }
}
