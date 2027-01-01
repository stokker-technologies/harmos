/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The Private Page: Weekly Figures per App, Written as Plain HTML.

/* === Imports === */

// Standard Library Imports
use std::fmt::Write;
use std::sync::Arc;

// Third Party Imports
use axum::Router;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use harmos_usage::{ActiveTime, App};

// Local Imports
use crate::error::Result;
use crate::service::{Shared, blocking};
use crate::store::{Arrivals, KEPT_DAYS, Store, date};
use crate::totals::{Figures, Measure, RETURNS, SMALLEST_GROUP, monday};

/* === Constants === */

const STYLE: &str = include_str!("page/page.css");
const SCRIPT: &str = include_str!("page/page.js");
/// Downloads Come Straight From GitHub to the Browser, So the Server Calls No One.
const POLICY: &str = "default-src 'none'; style-src 'self'; script-src 'self'; connect-src https://api.github.com; \
    base-uri 'none'; form-action 'none'; frame-ancestors 'none'";
const CHART_WEEKS: usize = 26;
const CHART_HEIGHT: f64 = 140.0;
/// A Day With More New Installations Than This, and Than Three Times the Usual Number, Is Flagged.
const USUAL_ARRIVALS: u32 = 20;

/* === Public Functions === */

pub(crate) fn routes(password: String) -> Router<Arc<Shared>> {
    Router::new()
        .route("/", get(overview))
        .route("/page.css", get(|| async { ([(header::CONTENT_TYPE, "text/css")], STYLE) }))
        .route("/page.js", get(|| async { ([(header::CONTENT_TYPE, "text/javascript")], SCRIPT) }))
        .layer(middleware::from_fn_with_state(Arc::<str>::from(password), guard))
}

/* === Private Functions === */

/// Ask for the Password on Every Path, and Keep the Answers out of Caches and Search Engines.
async fn guard(State(password): State<Arc<str>>, request: Request, next: Next) -> Response {
    let mut response = if is_owner(request.headers(), &password) {
        next.run(request).await
    } else {
        (StatusCode::UNAUTHORIZED, [(header::WWW_AUTHENTICATE, "Basic realm=\"Usage statistics\", charset=\"UTF-8\"")]).into_response()
    };
    for (name, value) in [
        (header::CACHE_CONTROL, "no-store"),
        (header::CONTENT_SECURITY_POLICY, POLICY),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::HeaderName::from_static("x-robots-tag"), "noindex"),
    ] {
        response.headers_mut().insert(name, HeaderValue::from_static(value));
    }
    response
}

/// Any User Name With the Right Password; the Comparison Takes the Same Time Wherever They Differ.
fn is_owner(headers: &HeaderMap, password: &str) -> bool {
    let given = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok()?.strip_prefix("Basic "))
        .and_then(|value| STANDARD.decode(value).ok())
        .and_then(|value| value.iter().position(|byte| *byte == b':').map(|colon| value[colon + 1..].to_vec()));
    given.is_some_and(|given| {
        given.len() == password.len() && given.iter().zip(password.as_bytes()).fold(0, |difference, (a, b)| difference | (a ^ b)) == 0
    })
}

async fn overview(State(shared): State<Arc<Shared>>) -> Result<Html<String>, StatusCode> {
    blocking(&shared, |shared| render(shared, &shared.store(), shared.today())).await.map(Html)
}

fn render(shared: &Shared, store: &Store, today: i32) -> Result<String> {
    let mut page = String::from(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\">\
        <title>Usage statistics</title><link rel=\"stylesheet\" href=\"/page.css\"><script src=\"/page.js\" defer></script></head>\
        <body><header><h1>Usage statistics</h1>",
    );
    push(
        &mut page,
        format_args!(
            "<p>Participating installations only: those whose user turned sharing on. They are not downloads, and not all users. \
            Days and weeks are in UTC; today is {}. A number about fewer than {SMALLEST_GROUP} installations is left out.</p></header>",
            date(today)
        ),
    );
    for alert in alerts(shared, store, today)? {
        push(&mut page, format_args!("<p class=\"alert\"><span aria-hidden=\"true\">⚠</span> <strong>Check:</strong> {alert}</p>"));
    }
    for app in App::ALL {
        section(&mut page, shared, store, app, today)?;
    }
    push(
        &mut page,
        format_args!(
            "<footer><p>A return counts when an installation is used again 1 day, 7 to 13 days or 30 to 36 days after its first day; \
            the percentage is of that week's new installations. An installation that comes back after {KEPT_DAYS} days without use \
            counts as new.</p><p>Entries are cleared {KEPT_DAYS} days after their day. A week becomes final about ten weeks after it \
            ends; until then its numbers change with late reports and deletions.</p></footer><div id=\"tip\" hidden></div></body></html>"
        ),
    );
    Ok(page)
}

fn alerts(shared: &Shared, store: &Store, today: i32) -> Result<Vec<String>> {
    let mut alerts = Vec::new();
    if shared.settings.closed {
        alerts.push("Collection is closed. New reports are refused; deletions still work.".into());
    }
    let arrivals = store.arrivals()?;
    for day in arrivals.iter().filter(|arrivals| today - arrivals.day < 7) {
        if day.refused > 0 {
            alerts.push(format!("{}: new installations reached the daily limit, and some reports were refused.", date(day.day)));
        } else if is_jump(*day, &arrivals) {
            alerts.push(format!("{}: {} new installations arrived, far more than usual.", date(day.day), day.installations));
        }
    }
    let (used, limit) = (store.used_bytes()?, shared.settings.limits.storage_bytes);
    if used >= limit / 10 * 8 {
        alerts.push("The storage limit is nearly reached; at the limit new reports are refused.".into());
    }
    Ok(alerts)
}

/// Compare One Day With the Average of the Two Weeks Before It.
fn is_jump(day: Arrivals, arrivals: &[Arrivals]) -> bool {
    let before: u32 = arrivals.iter().filter(|other| (1..=14).contains(&(day.day - other.day))).map(|other| other.installations).sum();
    day.installations > USUAL_ARRIVALS && day.installations * 14 > before * 3
}

fn section(page: &mut String, shared: &Shared, store: &Store, app: App, today: i32) -> Result<()> {
    let weeks = store.weeks(app, today)?;
    let id = app.id();
    push(page, format_args!("<section aria-labelledby=\"{id}\"><h2 id=\"{id}\">{}</h2>", name(app)));
    if weeks.is_empty() {
        page.push_str("<p>No reports yet.</p>");
    } else {
        let complete = weeks.iter().find(|(week, ..)| week + 7 <= today);
        let last = |measure| complete.and_then(|(_, figures, _)| figures.get(&measure).copied());
        page.push_str("<dl class=\"tiles\">");
        for (label, value) in [
            ("Active yesterday", store.active(app, today - 1, today - 1)?.map(u64::from)),
            ("Active in the last 7 days", store.active(app, today - 7, today - 1)?.map(u64::from)),
            ("New last week", last(Measure::New)),
            (counts(app), last(Measure::Count)),
        ] {
            push(page, format_args!("<div><dt>{label}</dt><dd>{}</dd></div>", shown(value)));
        }
        page.push_str("</dl>");
        chart(page, &weeks);
        if let Some((week, figures, _)) = complete {
            active_time(page, *week, figures);
        }
        versions(page, &store.versions(app, today - 7, today - 1)?);
        table(page, app, &weeks, today);
    }
    for (_, repository) in shared.settings.downloads.iter().filter(|(other, _)| *other == app) {
        push(
            page,
            format_args!(
                "<h3>GitHub downloads</h3><p data-repository=\"{repository}\">Loading from GitHub…</p>\
                <p class=\"note\">Release files fetched from {repository}, without checksums and signatures. \
                Updates and repeated downloads count too, so this is not a number of users.</p>"
            ),
        );
    }
    page.push_str("</section>");
    Ok(())
}

/// Active Installations per Complete or Running Week, Oldest First.
fn chart(page: &mut String, weeks: &[(i32, Figures, bool)]) {
    let weeks: Vec<_> = weeks.iter().take(CHART_WEEKS).rev().collect();
    let value = |figures: &Figures| figures.get(&Measure::Active).copied();
    let top = scale(weeks.iter().filter_map(|(_, figures, _)| value(figures)).max().unwrap_or(0));
    let band = 28.0;
    let width = 48.0 + band * weeks.len().max(8) as f64;
    // The Last Date May Reach Beyond Its Column.
    let room = width + 48.0;
    push(
        page,
        format_args!(
            "<h3>Active installations per week</h3><div class=\"scroll\"><svg width=\"{room}\" height=\"{}\" role=\"group\" \
            aria-label=\"Active installations per week; the table below has every number\">",
            CHART_HEIGHT + 40.0
        ),
    );
    let y = |value: u64| 10.0 + CHART_HEIGHT * (1.0 - value as f64 / top as f64);
    for tick in [0, top / 2, top] {
        push(
            page,
            format_args!(
                "<line x1=\"44\" x2=\"{width}\" y1=\"{0}\" y2=\"{0}\" class=\"{1}\"/><text x=\"38\" y=\"{2}\" class=\"tick end\">{tick}</text>",
                y(tick),
                if tick == 0 { "base" } else { "grid" },
                y(tick) + 4.0
            ),
        );
    }
    for (index, (week, figures, _)) in weeks.iter().enumerate() {
        let x = 48.0 + band * index as f64;
        let value = value(figures);
        let tip = format!("Week of {}: {}", date(*week), shown(value));
        push(page, format_args!("<g tabindex=\"0\" role=\"img\" aria-label=\"{tip}\" data-tip=\"{tip}\">"));
        push(page, format_args!("<rect x=\"{x}\" y=\"10\" width=\"{band}\" height=\"{CHART_HEIGHT}\" class=\"hit\"/>"));
        if let Some(value) = value {
            let (top, bottom, left, right) = (y(value), y(0), x + 4.0, x + 24.0);
            let round = 4.0_f64.min(bottom - top);
            push(
                page,
                format_args!(
                    "<path class=\"bar\" d=\"M{left} {bottom}V{}Q{left} {top} {} {top}H{}Q{right} {top} {right} {}V{bottom}Z\"/>",
                    top + round,
                    left + round,
                    right - round,
                    top + round
                ),
            );
        }
        page.push_str("</g>");
        // One Date Label Every Four Weeks Leaves Room for Each.
        if index % 4 == 0 {
            push(page, format_args!("<text x=\"{}\" y=\"{}\" class=\"tick\">{}</text>", x + 4.0, CHART_HEIGHT + 30.0, date(*week)));
        }
    }
    page.push_str("</svg></div>");
}

fn active_time(page: &mut String, week: i32, figures: &Figures) {
    push(
        page,
        format_args!(
            "<h3>Active time, week of {}</h3><p class=\"note\">Each installation once, by its longest day of the week.</p><ul class=\"bars\">",
            date(week)
        ),
    );
    let largest = ActiveTime::ALL.iter().filter_map(|range| figures.get(&Measure::Longest(*range))).max().copied().unwrap_or(1);
    for range in ActiveTime::ALL {
        let value = figures.get(&Measure::Longest(range)).copied();
        push(
            page,
            format_args!(
                "<li><span>{}</span><svg width=\"100%\" height=\"16\" aria-hidden=\"true\"><rect class=\"bar\" rx=\"4\" width=\"{}%\" \
                height=\"16\"/></svg><span>{}</span></li>",
                range.label(),
                value.unwrap_or(0) * 100 / largest,
                shown(value)
            ),
        );
    }
    page.push_str("</ul>");
}

/// Versions of the Last Seven Days; Small Groups Are Joined, and Hidden While Their Sum Is Small Too.
fn versions(page: &mut String, versions: &[(String, u32)]) {
    if versions.iter().map(|(_, installations)| installations).sum::<u32>() < SMALLEST_GROUP {
        return;
    }
    let split = versions.partition_point(|(_, installations)| *installations >= SMALLEST_GROUP);
    let others: u32 = versions[split..].iter().map(|(_, installations)| installations).sum();
    // Joining the Smallest Shown Version Keeps a Small Rest From Being Found by Subtraction.
    let split = if (1..SMALLEST_GROUP).contains(&others) { split.saturating_sub(1) } else { split };
    let (shown, joined) = versions.split_at(split);
    page.push_str(
        "<h3>Versions in the last 7 days</h3><table class=\"small\"><tr><th scope=\"col\">Version<th scope=\"col\">Installations",
    );
    for (version, installations) in shown {
        push(page, format_args!("<tr><th scope=\"row\">{version}<td>{installations}"));
    }
    if !joined.is_empty() {
        let sum: u32 = joined.iter().map(|(_, installations)| installations).sum();
        push(page, format_args!("<tr><th scope=\"row\">Other versions<td>{sum}"));
    }
    page.push_str("</table>");
}

fn table(page: &mut String, app: App, weeks: &[(i32, Figures, bool)], today: i32) {
    push(
        page,
        format_args!(
            "<h3>Every week</h3><div class=\"scroll\"><table><thead><tr><th scope=\"col\">Week of<th scope=\"col\">Active\
            <th scope=\"col\">New<th scope=\"col\">Back after 1 day<th scope=\"col\">Back after 7 days<th scope=\"col\">Back after 30 days\
            <th scope=\"col\">{}<th scope=\"col\">Installations with any",
            capitalized(app.counts())
        ),
    );
    for range in ActiveTime::ALL {
        push(page, format_args!("<th scope=\"col\">Longest day {}", range.label()));
    }
    page.push_str("<th scope=\"col\">Status</thead><tbody>");
    for (week, figures, last) in weeks {
        let value = |measure| figures.get(&measure).copied();
        push(
            page,
            format_args!("<tr><th scope=\"row\">{}<td>{}<td>{}", date(*week), shown(value(Measure::Active)), shown(value(Measure::New))),
        );
        for (measure, _, until) in RETURNS {
            // The Window of the Week's Last Day Has to Be Over.
            if !last && week + 6 + until >= today {
                page.push_str("<td>too early");
                continue;
            }
            match (value(measure), value(Measure::New)) {
                (Some(returned), Some(new)) => push(page, format_args!("<td>{returned} ({}%)", returned * 100 / new)),
                _ => push(page, format_args!("<td>{}", shown(None))),
            }
        }
        push(page, format_args!("<td>{}<td>{}", shown(value(Measure::Count)), shown(value(Measure::Counting))));
        for range in ActiveTime::ALL {
            push(page, format_args!("<td>{}", shown(value(Measure::Longest(range)))));
        }
        let status = if *last {
            "final"
        } else if *week == monday(today) {
            "running"
        } else {
            "open"
        };
        push(page, format_args!("<td>{status}"));
    }
    page.push_str("</tbody></table></div>");
}

fn shown(value: Option<u64>) -> String {
    value.map_or_else(|| "left out".into(), |value| value.to_string())
}

/// The Smallest Even Axis End at or Above a Value.
fn scale(value: u64) -> u64 {
    let mut step = 10;
    loop {
        for factor in [1, 2, 4, 6, 8] {
            if step * factor >= value {
                return step * factor;
            }
        }
        step *= 10;
    }
}

fn name(app: App) -> String {
    capitalized(app.id())
}

fn counts(app: App) -> &'static str {
    match app {
        App::Dokime => "Completed test runs last week",
        App::Kastalia => "Sessions with edits last week",
    }
}

fn capitalized(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map_or_else(String::new, |first| first.to_uppercase().chain(letters).collect())
}

fn push(page: &mut String, text: std::fmt::Arguments<'_>) {
    page.write_fmt(text).expect("a string accepts every write");
}
