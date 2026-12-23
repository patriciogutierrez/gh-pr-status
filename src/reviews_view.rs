//! The reviews window: the Slack review requests that involve the user.
//! "Pendientes" lists the ones waiting on the user and the ones the user
//! sent that nobody approved yet; "Aprobadas" keeps every approved one by
//! the day it was approved, like the merged tab. A row opens its Slack
//! message, where the "Aprobar" button is, and each PR link opens the PR.

use std::time::Duration;

use gpui::{
    App, Bounds, Context, Render, SharedString, TitlebarOptions, Window, WindowBounds,
    WindowOptions, div, prelude::*, px, rgb, size,
};

use crate::slack_reviews::{Request, Reviews};
use crate::slack_socket::{self, Status};
use crate::{merged, settings, status, theme, ui};

const WIDTH: f32 = 640.;
const HEIGHT: f32 = 720.;
/// How often the window checks for new requests and repaints its times.
const TICK: Duration = Duration::from_secs(2);

#[derive(Copy, Clone, PartialEq, Eq)]
enum Tab {
    Pending,
    Approved,
}

pub struct ReviewsView {
    tab: Tab,
    /// `None` until the local file has been read once.
    reviews: Option<Result<Reviews, String>>,
    /// The [`slack_socket::version`] last read.
    version: Option<u64>,
}

/// Opens the reviews in a window of their own, or brings the one already
/// open to the front.
pub fn open(cx: &mut App) -> Result<(), String> {
    if let Some(open) = cx
        .windows()
        .into_iter()
        .find_map(|window| window.downcast::<ReviewsView>())
    {
        return open
            .update(cx, |_, window, _| window.activate_window())
            .map_err(|error| format!("No se pudo abrir la ventana: {error}"));
    }
    let bounds = Bounds::centered(None, size(px(WIDTH), px(HEIGHT)), cx);
    cx.open_window(
        WindowOptions {
            titlebar: Some(TitlebarOptions {
                title: Some(SharedString::from("Revisiones")),
                ..Default::default()
            }),
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        },
        |_window, cx| {
            cx.new(|cx| {
                start_clock(cx);
                ReviewsView {
                    tab: Tab::Pending,
                    reviews: None,
                    version: None,
                }
            })
        },
    )
    .map(drop)
    .map_err(|error| format!("No se pudo abrir la ventana: {error}"))
}

/// Reloads whenever the listening thread stored something, and repaints so
/// the times and the connection's state stay current.
fn start_clock(cx: &mut Context<ReviewsView>) {
    cx.spawn(async move |this, cx| {
        loop {
            let due = this.update(cx, |this, cx| {
                cx.notify();
                let version = slack_socket::version();
                (this.version != Some(version)).then(|| {
                    this.version = Some(version);
                })
            });
            match due {
                Err(_) => break,
                Ok(Some(())) => {
                    let reviews = cx
                        .background_executor()
                        .spawn(async { crate::slack_reviews::load() })
                        .await;
                    if this
                        .update(cx, |this, cx| {
                            this.reviews = Some(reviews);
                            cx.notify();
                        })
                        .is_err()
                    {
                        break;
                    }
                }
                Ok(None) => {}
            }
            cx.background_executor().timer(TICK).await;
        }
    })
    .detach();
}

impl ReviewsView {
    fn header(&self, me: &str, cx: &mut Context<Self>) -> impl IntoElement {
        let reviews = match &self.reviews {
            Some(Ok(reviews)) => Some(reviews),
            _ => None,
        };
        let pending = reviews.map_or(0, |reviews| {
            reviews.waiting_on(me).count() + reviews.sent_pending(me).count()
        });
        let approved = reviews.map_or(0, |reviews| reviews.approved().len());
        let (caption, color) = connection_caption();

        div()
            .flex()
            .items_center()
            .gap_3()
            .child(
                div()
                    .flex()
                    .gap_0p5()
                    .p(px(3.))
                    .rounded_lg()
                    .bg(rgb(theme::MANTLE))
                    .child(ui::toggle_button(
                        "reviews-pending",
                        format!("Pendientes ({pending})"),
                        self.tab == Tab::Pending,
                        cx.listener(|this, _event, _window, cx| {
                            this.tab = Tab::Pending;
                            cx.notify();
                        }),
                    ))
                    .child(ui::toggle_button(
                        "reviews-approved",
                        format!("Aprobadas ({approved})"),
                        self.tab == Tab::Approved,
                        cx.listener(|this, _event, _window, cx| {
                            this.tab = Tab::Approved;
                            cx.notify();
                        }),
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .truncate()
                    .text_xs()
                    .text_color(rgb(color))
                    .child(caption),
            )
    }

    fn pending(&self, reviews: &Reviews, me: &str) -> gpui::AnyElement {
        let waiting: Vec<_> = reviews
            .waiting_on(me)
            .map(|request| {
                let who = format!("De {}", reviews.name(&request.requester));
                row(request, who, status::ago(crate::now() - request.asked_at()))
            })
            .collect();
        let sent: Vec<_> = reviews
            .sent_pending(me)
            .map(|request| {
                let who = format!("Para {}", reviews.name(&request.reviewer));
                row(request, who, status::ago(crate::now() - request.asked_at()))
            })
            .collect();
        if waiting.is_empty() && sent.is_empty() {
            return crate::message("No hay revisiones pendientes.", theme::SUBTEXT)
                .into_any_element();
        }
        crate::list("reviews-pending-list")
            .child(crate::section(
                "Esperan mi respuesta",
                theme::ACCENT,
                waiting.len(),
                waiting,
            ))
            .child(crate::section(
                "Enviadas por mí",
                theme::TEAL,
                sent.len(),
                sent,
            ))
            .into_any_element()
    }

    fn approved(&self, reviews: &Reviews, me: &str) -> gpui::AnyElement {
        let today = merged::day_of(crate::now());
        let mut days: Vec<(chrono::NaiveDate, Vec<gpui::AnyElement>)> = Vec::new();
        for request in reviews.approved() {
            let at = request.approved_at.unwrap_or_else(|| request.asked_at());
            let approver = request.approved_by.as_deref().unwrap_or_default();
            let who = if request.requester == me {
                format!(
                    "Para {} · aprobó {}",
                    reviews.name(&request.reviewer),
                    reviews.name(approver)
                )
            } else {
                let approver = if approver == me {
                    "aprobaste".to_string()
                } else {
                    format!("aprobó {}", reviews.name(approver))
                };
                format!("De {} · {approver}", reviews.name(&request.requester))
            };
            let day = merged::day_of(at);
            let row = row(request, who, merged::time_of(at));
            match days.last_mut() {
                Some((last, rows)) if *last == day => rows.push(row),
                _ => days.push((day, vec![row])),
            }
        }
        if days.is_empty() {
            return crate::message("Todavía no hay revisiones aprobadas.", theme::SUBTEXT)
                .into_any_element();
        }
        crate::list("reviews-approved-list")
            .children(days.into_iter().map(|(day, rows)| {
                let color = if day == today {
                    theme::ACCENT
                } else {
                    theme::SUBTEXT
                };
                crate::section(&merged::day_label(day, today), color, rows.len(), rows)
            }))
            .into_any_element()
    }
}

/// How the connection is doing, in words and their color.
fn connection_caption() -> (String, u32) {
    match slack_socket::status() {
        Status::Starting => ("Conectando a Slack…".to_string(), theme::MUTED),
        Status::Unconfigured => (
            "Falta configurar en Ajustes: tu ID de Slack, los canales de review y los tokens de la app y del bot".to_string(),
            theme::YELLOW,
        ),
        Status::CatchingUp => ("Poniéndose al día con Slack…".to_string(), theme::MUTED),
        Status::Live { outside } if outside.is_empty() => ("En vivo".to_string(), theme::GREEN),
        Status::Live { outside } => (
            format!(
                "En vivo · sin acceso a {}: invita a la app con /invite",
                outside
                    .iter()
                    .map(|name| format!("#{name}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            theme::YELLOW,
        ),
        Status::Failed(error) => (format!("{error} · reintentando"), theme::RED),
    }
}

/// One request: who, its urgency and when, what was written, and its PRs.
/// Clicking it opens the Slack message; a PR link opens the PR.
fn row(request: &Request, who: String, when: String) -> gpui::AnyElement {
    let permalink = request.permalink.clone();
    let summary = if request.comment.is_empty() {
        request
            .pulls
            .first()
            .map_or_else(String::new, |url| pull_label(url))
    } else {
        request.comment.replace('\n', " · ")
    };

    div()
        .id(SharedString::from(format!(
            "review-{}-{}",
            request.channel, request.ts
        )))
        .flex()
        .flex_col()
        .gap_1()
        .px_3()
        .py_2()
        .rounded_lg()
        .bg(rgb(theme::SURFACE))
        .when_some(permalink, |this, link| {
            this.cursor_pointer()
                .hover(|style| style.bg(rgb(theme::SURFACE_HOVER)))
                .on_click(move |_event, _window, cx| cx.open_url(&link))
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_xs()
                .text_color(rgb(theme::MUTED))
                .when(!request.urgency.is_empty(), |this| {
                    this.child(ui::pill(
                        request.urgency.clone(),
                        urgency_color(&request.urgency),
                    ))
                })
                .child(div().flex_1().min_w(px(0.)).truncate().child(who))
                .child(div().flex_shrink_0().font_family("Menlo").child(when)),
        )
        .child(div().text_sm().truncate().child(summary))
        .when(!request.pulls.is_empty(), |this| {
            this.child(div().flex().flex_wrap().gap_1().children(
                request.pulls.iter().enumerate().map(|(index, url)| {
                    let link = url.clone();
                    ui::button(
                        SharedString::from(format!("pull-{}-{index}", request.ts)),
                        pull_label(url),
                        true,
                        move |_event, _window, cx| {
                            cx.stop_propagation();
                            cx.open_url(&link);
                        },
                    )
                }),
            ))
        })
        .into_any_element()
}

/// `repo #N` for a PR's URL.
fn pull_label(url: &str) -> String {
    let mut parts = url.rsplit('/');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(number), Some("pull"), Some(repo)) => format!("{repo} #{number}"),
        _ => url.to_string(),
    }
}

fn urgency_color(urgency: &str) -> u32 {
    match urgency {
        "highest" => theme::RED,
        "high" => theme::YELLOW,
        "medium" => theme::ACCENT,
        _ => theme::SUBTEXT,
    }
}

impl Render for ReviewsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let me = settings::get(settings::SLACK_USER).unwrap_or_default();
        let body = match &self.reviews {
            None => crate::message("Cargando…", theme::SUBTEXT).into_any_element(),
            Some(Err(error)) => crate::message(error.clone(), theme::RED).into_any_element(),
            Some(Ok(reviews)) => match self.tab {
                Tab::Pending => self.pending(reviews, &me),
                Tab::Approved => self.approved(reviews, &me),
            },
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_4()
            .p_4()
            .bg(rgb(theme::BASE))
            .text_color(rgb(theme::TEXT))
            .child(self.header(&me, cx))
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pull_reads_as_its_repo_and_number() {
        assert_eq!(
            pull_label("https://github.com/Toku-IA/demo/pull/7"),
            "demo #7"
        );
        assert_eq!(pull_label("https://example.com"), "https://example.com");
    }
}
