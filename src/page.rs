//! The pages Wicketgate shows itself. No JavaScript, no external files, works in a text browser.

const STYLE: &str = r#"
:root{color-scheme:light dark;--bg:#fafafa;--ink:#1a1a1a;--soft:#5f5f5f;--line:#e2e2e2;--gate:#1d6fd0;--card:#fff}
@media (prefers-color-scheme:dark){:root{--bg:#0c0c0c;--ink:#f2f2f2;--soft:#a3a3a3;--line:#303030;--gate:#4a9cf0;--card:#191919}}
*{box-sizing:border-box}
body{margin:0;min-height:100vh;display:grid;place-items:center;padding:24px;background:var(--bg);color:var(--ink);
font:17px/1.6 Inter,ui-sans-serif,system-ui,-apple-system,"Segoe UI",sans-serif}
main{width:100%;max-width:30rem;text-align:center}
svg{display:block;margin:0 auto 28px;overflow:visible}
h1{margin:0 0 10px;font-size:clamp(1.7rem,6vw,2.15rem);line-height:1.15;letter-spacing:-.025em;font-weight:650;text-wrap:balance}
p{margin:0 auto;color:var(--soft);text-wrap:pretty}
b{color:var(--ink);font-weight:600}
a{color:var(--gate)}
.bar{height:4px;margin:30px auto 28px;max-width:16rem;border-radius:4px;background:var(--line);overflow:hidden}
.bar i{display:block;height:100%;border-radius:4px;background:var(--gate);transform-origin:left;animation:fill linear both}
.door{transform-origin:58px 0;animation:open 1.1s cubic-bezier(.3,.8,.3,1) both}
details{margin-top:30px;text-align:left;border-top:1px solid var(--line);padding-top:16px;font-size:.93rem}
summary{cursor:pointer;color:var(--soft)}
summary:focus-visible,a:focus-visible{outline:2px solid var(--gate);outline-offset:3px;border-radius:3px}
details p{margin-top:10px}
@keyframes fill{from{transform:scaleX(0)}to{transform:scaleX(1)}}
@keyframes open{from{transform:scaleX(1)}to{transform:scaleX(.42)}}
@media (prefers-reduced-motion:reduce){.bar i{animation-timing-function:steps(4)!important}.door{animation:none}}
"#;

/// A castle gate with a small door in it.
fn gate(seconds: u32) -> String {
    format!(
        r#"<svg width="116" height="124" viewBox="0 0 116 124" fill="none" aria-hidden="true">
<path d="M6 122V52a52 46 0 0 1 104 0v70z" fill="var(--card)" stroke="var(--ink)" stroke-width="3"/>
<path d="M58 7v115M26 20v102M90 20v102M7 50h102M6 86h104" stroke="var(--line)" stroke-width="2"/>
<path d="M40 122V84a18 18 0 0 1 36 0v38z" fill="var(--gate)" opacity=".22"/>
<g class="door" style="transform-origin:40px 0;animation-delay:{:.1}s"><path d="M40 122V84a18 18 0 0 1 36 0v38z" fill="var(--gate)"/><circle cx="69" cy="101" r="2.6" fill="var(--card)"/></g>
<path d="M0 122.500h116" stroke="var(--ink)" stroke-width="3" stroke-linecap="round"/></svg>"#,
        f64::from(seconds) - 0.9
    )
}

fn shell(title: &str, head: &str, body: &str) -> String {
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
<meta name=\"robots\" content=\"noindex\">{head}<title>{title}</title><style>{STYLE}</style></head><body><main>{body}</main></body></html>"
    )
}

/// Continues by itself after `seconds`. `trap`, if given, is a path meant only for something
/// that extracts every link on the page without rendering it: a plain visitor never sees or
/// reaches it, by sight or by keyboard.
pub fn waiting(seconds: u32, trap: Option<&str>) -> String {
    let unit = if seconds == 1 { "second" } else { "seconds" };
    let trap = trap
        .map(|t| format!(r#"<a href="{t}" tabindex="-1" aria-hidden="true" style="position:absolute;width:1px;height:1px;overflow:hidden"></a>"#))
        .unwrap_or_default();
    shell(
        "One moment…",
        &format!("<meta http-equiv=\"refresh\" content=\"{seconds}\">"),
        &format!(
            r#"{art}<h1>One moment, please</h1>
<p role="status">This site is busy, so visitors are taking turns. The page opens by itself in about <b>{seconds} {unit}</b>.</p>
<div class="bar"><i style="animation-duration:{seconds}s"></i></div>
<details><summary>Why am I seeing this?</summary>
<p>Automated crawlers are asking for many of this site’s slower pages at once. Instead of testing whether you are human, the site asks newcomers to wait a moment. After that you can usually browse normally.</p>
<p>There is nothing to solve. A small cookie remembers that you have waited; it holds no information about you. If the page keeps coming back, check that cookies are allowed for this site.</p>
</details>{trap}"#,
            art = gate(seconds)
        ),
    )
}

pub fn unreachable() -> String {
    shell("Site not answering", "", "<h1>The site is not answering</h1><p>Its server may be restarting. Please try again in a minute.</p>")
}

/// Shown at the hidden link in `waiting`'s page: nothing a person following a visible link
/// would ever see.
pub fn crawl_politely() -> String {
    shell(
        "Not meant for you",
        "",
        "<h1>This link was not meant to be followed</h1>\
<p>It exists only to find something that reads every link on a page without rendering it. If you are a search engine, index the real pages instead; if you are gathering data to train a model, this site has not agreed to that. Either way, please respect <code>robots.txt</code>.</p>",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_waiting_page_needs_nothing_but_html() {
        let p = waiting(4, None);
        assert!(p.contains(r#"http-equiv="refresh" content="4""#));
        assert!(p.contains("4 seconds") && waiting(1, None).contains("1 second<"));
        for absent in ["<script", "http://", "https://", "url("] {
            assert!(!p.contains(absent), "{absent}");
        }
        assert!(p.len() < 6000, "{} bytes", p.len());
        assert!(!p.contains("<a "), "no trap link when none is given");
    }

    #[test]
    fn the_trap_link_is_reachable_by_a_raw_scan_but_not_by_sight_or_keyboard() {
        let p = waiting(4, Some("/t-abc123"));
        assert!(p.contains(r#"href="/t-abc123""#), "the href itself must be there for a raw link scan to find");
        assert!(p.contains(r#"tabindex="-1""#), "never in the keyboard tab order");
        assert!(p.contains(r#"aria-hidden="true""#), "never announced to a screen reader");
        assert!(p.contains("width:1px") || p.contains("height:1px"), "never visible by sight");
    }

    #[test]
    fn the_polite_crawling_page_says_what_it_is() {
        let p = crawl_politely();
        assert!(p.contains("robots.txt"));
        for absent in ["<script", "http://", "https://"] {
            assert!(!p.contains(absent), "{absent}");
        }
    }
}
