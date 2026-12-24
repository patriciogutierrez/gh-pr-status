//! The Slack review requests that involve the user, drawn in the main
//! window when one of the sidebar's "Revisiones" entries is picked: the
//! ones waiting on the user, the ones the user sent that nobody approved
//! yet, and every approved one by the day it was approved, like the merged
//! tab. A row opens its Slack message, where the "Aprobar" button is, and
//! each PR link opens the PR.

use gpui::{IntoElement, SharedString, div, prelude::*, px, rgb};

use crate::slack_reviews::{Request, Reviews};
use crate::slack_socket::{self, Status};
use crate::{diff_view, merged, status, theme, ui};

/// Which of the sidebar's review lists is shown.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum List {
    Waiting,
    Sent,
    Approved,
}

impl List {
    const ALL: [List; 3] = [List::Waiting, List::Sent, List::Approved];

    /// The name the list is remembered by.
    pub fn key(self) -> &'static str {
        match self {
            List::Waiting => "waiting",
            List::Sent => "sent",
            List::Approved => "approved",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|list| list.key() == key)
    }

    pub fn title(self) -> &'static str {
        match self {
            List::Waiting => "Esperan mi respuesta",
            List::Sent => "Enviadas sin aprobar",
            List::Approved => "Aprobadas",
        }
    }
}

/// The list `list` of `reviews` for Slack user `me`, under its title and
/// how the connection to Slack is doing.
pub fn body(list: List, reviews: Option<&Result<Reviews, String>>, me: &str) -> gpui::AnyElement {
    let (caption, color) = connection_caption();
    let content = match reviews {
        None => crate::message("Cargando…", theme::SUBTEXT).into_any_element(),
        Some(Err(error)) => crate::message(error.clone(), theme::RED).into_any_element(),
        Some(Ok(reviews)) => match list {
            List::Waiting => pending(reviews.waiting_on(me), true, |request| {
                format!("De {}", reviews.name(&request.requester))
            }),
            List::Sent => pending(reviews.sent_pending(me), false, |request| {
                format!("Para {}", reviews.name(&request.reviewer))
            }),
            List::Approved => approved(reviews, me),
        },
    };

    div()
        .flex()
        .flex_col()
        .gap_3()
        .flex_1()
        .min_h(px(0.))
        .child(
            div()
                .flex()
                .items_baseline()
                .gap_3()
                .child(div().text_lg().child(list.title()))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .text_xs()
                        .text_color(rgb(color))
                        .child(caption),
                ),
        )
        .child(content)
        .into_any_element()
}

/// Requests not yet approved, newest first; `who` names the other person.
/// `to_review` when they wait on the user, whose diff window can approve.
fn pending<'a>(
    requests: impl Iterator<Item = &'a Request>,
    to_review: bool,
    who: impl Fn(&Request) -> String,
) -> gpui::AnyElement {
    let rows: Vec<_> = requests
        .map(|request| {
            row(
                request,
                who(request),
                status::ago(crate::now() - request.asked_at()),
                to_review,
            )
        })
        .collect();
    if rows.is_empty() {
        return crate::message("No hay revisiones pendientes.", theme::SUBTEXT).into_any_element();
    }
    crate::list("reviews-pending-list")
        .gap_2()
        .children(rows)
        .into_any_element()
}

fn approved(reviews: &Reviews, me: &str) -> gpui::AnyElement {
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
        let row = row(request, who, merged::time_of(at), false);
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
fn row(request: &Request, who: String, when: String, to_review: bool) -> gpui::AnyElement {
    let urls = request.pulls.clone();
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
            this.child(
                div().flex().flex_wrap().gap_1().children(
                    request
                        .pulls
                        .iter()
                        .enumerate()
                        .map(|(index, url)| {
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
                            .into_any_element()
                        })
                        .chain(std::iter::once(
                            ui::button(
                                SharedString::from(format!("diff-{}", request.ts)),
                                "Ver diff",
                                true,
                                move |_event, _window, cx| {
                                    cx.stop_propagation();
                                    let actions = if to_review {
                                        diff_view::Actions::Review
                                    } else {
                                        diff_view::Actions::View
                                    };
                                    if let Err(error) = diff_view::open(urls.clone(), actions, cx) {
                                        eprintln!("{error}");
                                    }
                                },
                            )
                            .into_any_element(),
                        )),
                ),
            )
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
