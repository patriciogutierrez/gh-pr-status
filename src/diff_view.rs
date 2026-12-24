//! The diff window: a PR's changes for a quick look, one tab per PR when a
//! review request names several. The files are listed on the left with
//! their added and removed lines; the right side shows the unified diff,
//! each file foldable, drawn only where it is on screen so a large PR stays
//! smooth. j and k move between files and escape closes.

use std::collections::HashSet;
use std::rc::Rc;

use gpui::{
    App, Bounds, Context, FocusHandle, Focusable, KeyDownEvent, Render, ScrollStrategy,
    SharedString, TitlebarOptions, UniformListScrollHandle, Window, WindowBounds, WindowOptions,
    div, prelude::*, px, rgb, rgba, size, uniform_list,
};

use crate::diff::{self, Line, Pull};
use crate::{theme, ui};

const WIDTH: f32 = 1100.;
const HEIGHT: f32 = 760.;
const FILES_WIDTH: f32 = 280.;
const ROW_HEIGHT: f32 = 20.;
/// The room each line number takes in the gutter.
const NUMBER_WIDTH: f32 = 44.;

/// Opens the app's review form for the PR at the given link.
pub type RequestReview = Rc<dyn Fn(&str, &mut App)>;

/// What the window offers to do with its PRs besides opening them.
#[derive(Clone)]
pub enum Actions {
    /// Someone else's PR the user was asked to review: approve it.
    Review,
    /// The user's own PR: ask for its review with the app's form.
    Mine(RequestReview),
    /// Only look.
    View,
}

/// One row of the diff list: a file's heading, one of its lines, or the
/// note that GitHub sent no patch.
#[derive(Copy, Clone)]
enum Row {
    File(usize),
    Line(usize, usize),
    NoPatch,
}

/// One PR's tab: loading, failed, or loaded.
enum Tab {
    Loading,
    Failed(String),
    Loaded(Pull),
}

/// What the approve button is doing, per tab.
#[derive(Clone, PartialEq, Eq)]
enum Approval {
    Idle,
    Sending,
    Done,
    Failed(String),
}

pub struct DiffView {
    urls: Vec<String>,
    actions: Actions,
    tabs: Vec<Tab>,
    approvals: Vec<Approval>,
    shown: usize,
    /// Folded files, by tab and file index.
    folded: HashSet<(usize, usize)>,
    /// The shown tab's rows, and where each file's heading is among them.
    rows: Rc<Vec<Row>>,
    file_rows: Vec<usize>,
    scroll: UniformListScrollHandle,
    focus_handle: FocusHandle,
}

impl Focusable for DiffView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// Opens the diff of the PRs at `urls` in a window of its own, or brings
/// the one already showing them to the front.
pub fn open(urls: Vec<String>, actions: Actions, cx: &mut App) -> Result<(), String> {
    if urls.is_empty() {
        return Ok(());
    }
    let open = cx.windows().into_iter().find_map(|window| {
        let view = window.downcast::<DiffView>()?;
        view.read(cx).ok()?.urls.eq(&urls).then_some(view)
    });
    if let Some(open) = open {
        return open
            .update(cx, |_, window, _| window.activate_window())
            .map_err(|error| format!("No se pudo abrir la ventana: {error}"));
    }
    let bounds = Bounds::centered(None, size(px(WIDTH), px(HEIGHT)), cx);
    cx.open_window(
        WindowOptions {
            titlebar: Some(TitlebarOptions {
                title: Some(SharedString::from("Diff")),
                ..Default::default()
            }),
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        },
        |window, cx| {
            let view = cx.new(|cx| {
                let count = urls.len();
                let view = DiffView {
                    urls: urls.clone(),
                    actions,
                    tabs: (0..count).map(|_| Tab::Loading).collect(),
                    approvals: vec![Approval::Idle; count],
                    shown: 0,
                    folded: HashSet::new(),
                    rows: Rc::new(Vec::new()),
                    file_rows: Vec::new(),
                    scroll: UniformListScrollHandle::new(),
                    focus_handle: cx.focus_handle(),
                };
                for (index, url) in urls.iter().enumerate() {
                    view.load(index, url.clone(), cx);
                }
                view
            });
            window.focus(&view.read(cx).focus_handle);
            view
        },
    )
    .map(drop)
    .map_err(|error| format!("No se pudo abrir la ventana: {error}"))
}

impl DiffView {
    fn load(&self, index: usize, url: String, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move { diff::load(&url) })
                .await;
            this.update(cx, |this, cx| {
                this.tabs[index] = match loaded {
                    Ok(pull) => Tab::Loaded(pull),
                    Err(error) => Tab::Failed(error),
                };
                if index == this.shown {
                    this.rebuild_rows();
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Lays out the shown tab's rows, leaving out folded files' lines.
    fn rebuild_rows(&mut self) {
        let mut rows = Vec::new();
        let mut file_rows = Vec::new();
        if let Tab::Loaded(pull) = &self.tabs[self.shown] {
            for (index, file) in pull.files.iter().enumerate() {
                file_rows.push(rows.len());
                rows.push(Row::File(index));
                if self.folded.contains(&(self.shown, index)) {
                    continue;
                }
                match &file.lines {
                    Some(lines) => rows.extend((0..lines.len()).map(|line| Row::Line(index, line))),
                    None => rows.push(Row::NoPatch),
                }
            }
        }
        self.rows = Rc::new(rows);
        self.file_rows = file_rows;
    }

    fn show(&mut self, tab: usize, cx: &mut Context<Self>) {
        self.shown = tab;
        self.rebuild_rows();
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    fn toggle_fold(&mut self, file: usize, cx: &mut Context<Self>) {
        if !self.folded.remove(&(self.shown, file)) {
            self.folded.insert((self.shown, file));
        }
        self.rebuild_rows();
        cx.notify();
    }

    fn go_to_file(&mut self, file: usize, cx: &mut Context<Self>) {
        if let Some(row) = self.file_rows.get(file) {
            self.scroll.scroll_to_item(*row, ScrollStrategy::Top);
            cx.notify();
        }
    }

    /// The file whose heading is at or above the top of the list.
    fn current_file(&self) -> usize {
        let top = self.scroll.0.borrow().base_handle.offset().y;
        let row = (-f32::from(top) / ROW_HEIGHT).max(0.) as usize;
        self.file_rows
            .iter()
            .rposition(|start| *start <= row)
            .unwrap_or(0)
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.file_rows.len();
        match event.keystroke.key.as_str() {
            "escape" => window.remove_window(),
            "j" if count > 0 => {
                let next = (self.current_file() + 1).min(count - 1);
                self.go_to_file(next, cx);
            }
            "k" if count > 0 => {
                let current = self.current_file();
                let row = (-f32::from(self.scroll.0.borrow().base_handle.offset().y) / ROW_HEIGHT)
                    as usize;
                // Back to this file's heading first, then to the one before.
                let target = if self.file_rows[current] < row {
                    current
                } else {
                    current.saturating_sub(1)
                };
                self.go_to_file(target, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn approve(&mut self, cx: &mut Context<Self>) {
        let index = self.shown;
        if matches!(self.approvals[index], Approval::Sending | Approval::Done) {
            return;
        }
        self.approvals[index] = Approval::Sending;
        cx.notify();
        let url = self.urls[index].clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { diff::approve(&url) })
                .await;
            this.update(cx, |this, cx| {
                this.approvals[index] = match result {
                    Ok(()) => Approval::Done,
                    Err(error) => Approval::Failed(error),
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn tabs_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .gap_0p5()
            .p(px(3.))
            .rounded_lg()
            .bg(rgb(theme::MANTLE))
            .children(self.urls.iter().enumerate().map(|(index, url)| {
                ui::toggle_button(
                    SharedString::from(format!("diff-tab-{index}")),
                    pull_label(url),
                    index == self.shown,
                    cx.listener(move |this, _event, _window, cx| this.show(index, cx)),
                )
            }))
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let url = self.urls[self.shown].clone();
        let (title, detail) = match &self.tabs[self.shown] {
            Tab::Loaded(pull) => (
                pull.title.clone(),
                format!(
                    "{} #{} · {} · {} ← {}",
                    pull.repo.rsplit('/').next().unwrap_or(&pull.repo),
                    pull.number,
                    pull.author,
                    pull.base,
                    pull.head
                ),
            ),
            _ => (pull_label(&url), String::new()),
        };
        let approval = &self.approvals[self.shown];

        div()
            .flex()
            .items_center()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.))
                    .child(div().text_lg().truncate().child(title))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::MUTED))
                            .truncate()
                            .child(detail),
                    ),
            )
            .when_some(
                match approval {
                    Approval::Failed(error) => Some(error.clone()),
                    _ => None,
                },
                |this, error| {
                    this.child(
                        div()
                            .max_w(px(320.))
                            .text_xs()
                            .text_color(rgb(theme::RED))
                            .truncate()
                            .child(error),
                    )
                },
            )
            .when(matches!(self.actions, Actions::Review), |this| {
                let label = match approval {
                    Approval::Sending => "Aprobando…",
                    Approval::Done => "Aprobado",
                    _ => "Aprobar",
                };
                let enabled = matches!(approval, Approval::Idle | Approval::Failed(_));
                this.child(ui::button(
                    "diff-approve",
                    label,
                    enabled,
                    cx.listener(|this, _event, _window, cx| this.approve(cx)),
                ))
            })
            .when_some(
                match &self.actions {
                    Actions::Mine(request) => Some(request.clone()),
                    _ => None,
                },
                |this, request| {
                    let target = url.clone();
                    this.child(ui::button(
                        "diff-request",
                        "Solicitar review",
                        true,
                        move |_event, _window, cx| request(&target, cx),
                    ))
                },
            )
            .child(ui::button(
                "diff-github",
                "Abrir en GitHub",
                true,
                move |_event, _window, cx| cx.open_url(&format!("{url}/files")),
            ))
    }

    fn file_list(&self, pull: &Pull, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("diff-files")
            .flex()
            .flex_col()
            .gap_0p5()
            .w(px(FILES_WIDTH))
            .flex_shrink_0()
            .overflow_y_scroll()
            .children(pull.files.iter().enumerate().map(|(index, file)| {
                let name = file
                    .path
                    .rsplit('/')
                    .next()
                    .unwrap_or(&file.path)
                    .to_string();
                let folder = file
                    .path
                    .rsplit_once('/')
                    .map(|(folder, _)| folder.to_string())
                    .unwrap_or_default();
                div()
                    .id(SharedString::from(format!("diff-file-{index}")))
                    .flex()
                    .flex_col()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(theme::SURFACE_HOVER)))
                    .on_click(
                        cx.listener(move |this, _event, _window, cx| this.go_to_file(index, cx)),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .text_sm()
                            .child(div().flex_1().min_w(px(0.)).truncate().child(name))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(theme::GREEN))
                                    .child(format!("+{}", file.additions)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(theme::RED))
                                    .child(format!("−{}", file.deletions)),
                            ),
                    )
                    .when(!folder.is_empty(), |this| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(rgb(theme::MUTED))
                                .truncate()
                                .child(folder),
                        )
                    })
            }))
    }

    fn diff_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        uniform_list(
            "diff-lines",
            self.rows.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _window, cx| {
                let rows = this.rows.clone();
                range
                    .filter_map(|index| rows.get(index).copied())
                    .map(|row| this.row(row, cx))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(self.scroll.clone())
        .flex_1()
        .min_w(px(0.))
        .h_full()
    }

    fn row(&self, row: Row, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Tab::Loaded(pull) = &self.tabs[self.shown] else {
            return div().into_any_element();
        };
        let line = |content: gpui::Div| {
            content
                .h(px(ROW_HEIGHT))
                .flex()
                .items_center()
                .font_family("Menlo")
                .text_xs()
                .whitespace_nowrap()
                .overflow_hidden()
        };
        match row {
            Row::File(index) => {
                let file = &pull.files[index];
                let folded = self.folded.contains(&(self.shown, index));
                let path = match &file.previous {
                    Some(previous) => format!("{previous} → {}", file.path),
                    None => file.path.clone(),
                };
                div()
                    .id(SharedString::from(format!("diff-heading-{index}")))
                    .h(px(ROW_HEIGHT))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .bg(rgb(theme::SURFACE))
                    .text_xs()
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(theme::SURFACE_HOVER)))
                    .on_click(
                        cx.listener(move |this, _event, _window, cx| this.toggle_fold(index, cx)),
                    )
                    .child(div().text_color(rgb(theme::MUTED)).child(if folded {
                        "▸"
                    } else {
                        "▾"
                    }))
                    .child(div().flex_1().min_w(px(0.)).truncate().child(path))
                    .child(
                        div()
                            .text_color(rgb(theme::GREEN))
                            .child(format!("+{}", file.additions)),
                    )
                    .child(
                        div()
                            .text_color(rgb(theme::RED))
                            .child(format!("−{}", file.deletions)),
                    )
                    .into_any_element()
            }
            Row::NoPatch => line(div())
                .px_3()
                .text_color(rgb(theme::MUTED))
                .child("Sin diff: archivo binario o demasiado grande. Ábrelo en GitHub.")
                .into_any_element(),
            Row::Line(file, index) => {
                let Some(lines) = &pull.files[file].lines else {
                    return div().into_any_element();
                };
                let (old, new, sign, text, background, color) = match &lines[index] {
                    Line::Hunk(text) => {
                        return line(div())
                            .px_3()
                            .bg(rgb(theme::MANTLE))
                            .text_color(rgb(theme::ACCENT))
                            .child(text.clone())
                            .into_any_element();
                    }
                    Line::Context { old, new, text } => {
                        (Some(*old), Some(*new), " ", text, None, theme::SUBTEXT)
                    }
                    Line::Added { new, text } => {
                        (None, Some(*new), "+", text, Some(theme::GREEN), theme::TEXT)
                    }
                    Line::Removed { old, text } => {
                        (Some(*old), None, "-", text, Some(theme::RED), theme::TEXT)
                    }
                };
                line(div())
                    .when_some(background, |this, tint| this.bg(rgba((tint << 8) | 0x1f)))
                    .text_color(rgb(color))
                    .child(number(old))
                    .child(number(new))
                    .child(
                        div()
                            .w(px(16.))
                            .flex_shrink_0()
                            .text_color(rgb(background.unwrap_or(theme::MUTED)))
                            .child(sign),
                    )
                    .child(div().child(text.replace('\t', "    ")))
                    .into_any_element()
            }
        }
    }
}

/// A line number in the gutter, blank when the line isn't on that side.
fn number(value: Option<u32>) -> impl IntoElement {
    div()
        .w(px(NUMBER_WIDTH))
        .flex_shrink_0()
        .pr_2()
        .flex()
        .justify_end()
        .text_color(rgb(theme::MUTED))
        .child(value.map(|value| value.to_string()).unwrap_or_default())
}

/// `repo #N` for a PR's link.
fn pull_label(url: &str) -> String {
    let mut parts = url.rsplit('/');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(number), Some("pull"), Some(repo)) => format!("{repo} #{number}"),
        _ => url.to_string(),
    }
}

impl Render for DiffView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match &self.tabs[self.shown] {
            Tab::Loading => div()
                .p_4()
                .text_sm()
                .text_color(rgb(theme::SUBTEXT))
                .child("Cargando el diff…")
                .into_any_element(),
            Tab::Failed(error) => div()
                .p_4()
                .text_sm()
                .text_color(rgb(theme::RED))
                .child(error.clone())
                .into_any_element(),
            Tab::Loaded(pull) if pull.files.is_empty() => div()
                .p_4()
                .text_sm()
                .text_color(rgb(theme::SUBTEXT))
                .child("Este PR no cambia archivos.")
                .into_any_element(),
            Tab::Loaded(pull) => div()
                .flex()
                .gap_3()
                .flex_1()
                .min_h(px(0.))
                .child(self.file_list(pull, cx))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w(px(0.))
                        .rounded_lg()
                        .border_1()
                        .border_color(rgb(theme::BORDER))
                        .overflow_hidden()
                        .child(self.diff_list(cx)),
                )
                .into_any_element(),
        };

        div()
            .key_context("DiffView")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::key))
            .size_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .bg(rgb(theme::BASE))
            .text_color(rgb(theme::TEXT))
            .when(self.urls.len() > 1, |this| this.child(self.tabs_bar(cx)))
            .child(self.header(cx))
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pull_link_reads_as_its_repo_and_number() {
        assert_eq!(
            pull_label("https://github.com/Toku-IA/demo/pull/7"),
            "demo #7"
        );
    }
}
