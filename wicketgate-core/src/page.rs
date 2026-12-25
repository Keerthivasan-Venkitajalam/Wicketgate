//! The small, no-JavaScript waiting page a gated stranger is shown.

/// The self-refreshing HTML served with a 503 in protect mode.
///
/// It carries a `<meta http-equiv="refresh">` so the browser retries on its own
/// after `retry_after_secs` — no JavaScript, no puzzle, no account. The copy and
/// styling mirror the TS/Python cores byte for byte so every engine shows the
/// same page.
pub fn waiting_page(retry_after_secs: u64) -> String {
    let plural = if retry_after_secs == 1 { "" } else { "s" };
    format!(
        "<!doctype html>\n\
<html lang=\"en\">\n<head>\n\
<meta charset=\"utf-8\">\n\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
<meta http-equiv=\"refresh\" content=\"{retry}\">\n\
<title>One moment, please</title>\n\
<style>\n\
:root{{color-scheme:light dark}}\n\
body{{margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;\
font:16px/1.5 system-ui,-apple-system,Segoe UI,Roboto,sans-serif;background:#f6f7f9;color:#1a1a1a}}\n\
@media (prefers-color-scheme:dark){{body{{background:#0f1115;color:#e7e9ee}}}}\n\
main{{max-width:30rem;padding:2rem;text-align:center}}\n\
h1{{font-size:1.4rem;margin:0 0 .75rem}}\n\
p{{margin:.5rem 0}}\n\
.small{{opacity:.65;font-size:.85rem}}\n\
</style>\n</head>\n<body>\n<main>\n\
<h1>One moment, please</h1>\n\
<p>This site is busy, so visitors are taking turns. This page will continue by itself \
in about {retry} second{plural} \u{2014} no need to do anything.</p>\n\
<p class=\"small\">No JavaScript, no puzzle. If it does not continue, reload the page.</p>\n\
</main>\n</body>\n</html>\n",
        retry = retry_after_secs,
        plural = plural,
    )
}
