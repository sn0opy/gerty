use axum::extract::Path;
use axum::http::StatusCode;
use axum::http::header::CONTENT_TYPE;
use axum::response::{IntoResponse, Response};

const SCRIPTS: &[(&str, &str)] = &[
    ("api.js", include_str!("static/js/api.js")),
    ("chart.js", include_str!("static/js/chart.js")),
    ("cluster.js", include_str!("static/js/cluster.js")),
    ("devices.js", include_str!("static/js/devices.js")),
    ("dom.js", include_str!("static/js/dom.js")),
    ("editor.js", include_str!("static/js/editor.js")),
    ("filters.js", include_str!("static/js/filters.js")),
    ("form.js", include_str!("static/js/form.js")),
    ("leases.js", include_str!("static/js/leases.js")),
    ("login.js", include_str!("static/js/login.js")),
    ("main.js", include_str!("static/js/main.js")),
    ("node.js", include_str!("static/js/node.js")),
    (
        "notifications.js",
        include_str!("static/js/notifications.js"),
    ),
    ("ntp.js", include_str!("static/js/ntp.js")),
    ("pages.js", include_str!("static/js/pages.js")),
    ("queries.js", include_str!("static/js/queries.js")),
    ("reservations.js", include_str!("static/js/reservations.js")),
    ("servers.js", include_str!("static/js/servers.js")),
    ("settings.js", include_str!("static/js/settings.js")),
    ("sort.js", include_str!("static/js/sort.js")),
    ("status.js", include_str!("static/js/status.js")),
    ("table.js", include_str!("static/js/table.js")),
    ("util.js", include_str!("static/js/util.js")),
    ("validate.js", include_str!("static/js/validate.js")),
];

macro_rules! icons {
    ($($name:literal,)*) => {
        &[$(($name, include_str!(concat!("static/icons/", $name, ".svg"))),)*]
    };
}

/// Lucide icons (ISC, see static/icons/LICENSE).
const ICONS: &[(&str, &str)] = icons![
    "activity",
    "ban",
    "bell",
    "bookmark",
    "bookmark-plus",
    "chart-column",
    "check",
    "chevron-down",
    "circle-check",
    "clock",
    "file-code",
    "gauge",
    "globe",
    "house",
    "layers",
    "list",
    "list-filter",
    "log-out",
    "menu",
    "monitor-smartphone",
    "network",
    "pause",
    "pencil",
    "play",
    "plus",
    "power",
    "refresh-cw",
    "replace",
    "rotate-ccw",
    "save",
    "search",
    "send",
    "server",
    "settings",
    "shield",
    "shield-x",
    "sliders-horizontal",
    "split",
    "trash-2",
    "triangle-alert",
    "undo-2",
    "unlink",
    "x",
];

pub async fn index() -> impl IntoResponse {
    (
        [(CONTENT_TYPE, "text/html; charset=utf-8")],
        include_str!("static/index.html"),
    )
}

pub fn login_page() -> impl IntoResponse {
    (
        [(CONTENT_TYPE, "text/html; charset=utf-8")],
        include_str!("static/login.html"),
    )
}

pub async fn stylesheet() -> impl IntoResponse {
    (
        [(CONTENT_TYPE, "text/css")],
        include_str!("static/style.css"),
    )
}

pub async fn script(Path(name): Path<String>) -> Response {
    match SCRIPTS.iter().find(|(file, _)| *file == name) {
        Some((_, source)) => ([(CONTENT_TYPE, "text/javascript")], *source).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// gerty's own logo, drawn in the same style as the Lucide icons.
const LOGO: (&str, &str) = ("gerty", include_str!("static/gerty.svg"));

pub async fn favicon() -> impl IntoResponse {
    (
        [(CONTENT_TYPE, "image/svg+xml")],
        include_str!("static/favicon.svg"),
    )
}

pub async fn icon(Path(file): Path<String>) -> Response {
    let name = file.strip_suffix(".svg").unwrap_or_default();
    match ICONS.iter().chain([&LOGO]).find(|(icon, _)| *icon == name) {
        Some((_, svg)) => ([(CONTENT_TYPE, "image/svg+xml")], *svg).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}
