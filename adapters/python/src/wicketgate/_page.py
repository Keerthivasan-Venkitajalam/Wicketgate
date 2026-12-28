"""The waiting page, letter for letter the one of ``wicketgate-core/src/page.rs``. No JavaScript,
no external files, works in a text browser."""

BUSY = "This site is busy. Please try again in a moment.\n"

_STYLE = """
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
"""

_GATE = """<svg width="116" height="124" viewBox="0 0 116 124" fill="none" aria-hidden="true">
<path d="M6 122V52a52 46 0 0 1 104 0v70z" fill="var(--card)" stroke="var(--ink)" stroke-width="3"/>
<path d="M58 7v115M26 20v102M90 20v102M7 50h102M6 86h104" stroke="var(--line)" stroke-width="2"/>
<path d="M40 122V84a18 18 0 0 1 36 0v38z" fill="var(--gate)" opacity=".22"/>
<g class="door" style="transform-origin:40px 0;animation-delay:DELAYs"><path d="M40 122V84a18 18 0 0 1 36 0v38z" fill="var(--gate)"/><circle cx="69" cy="101" r="2.6" fill="var(--card)"/></g>
<path d="M0 122.500h116" stroke="var(--ink)" stroke-width="3" stroke-linecap="round"/></svg>"""

_BODY = """<h1>One moment, please</h1>
<p role="status">This site is busy, so visitors are taking turns. The page opens by itself in about <b>ABOUT</b>.</p>
<div class="bar"><i style="animation-duration:SECONDSs"></i></div>
<details><summary>Why am I seeing this?</summary>
<p>Automated crawlers are asking for many of this site’s slower pages at once. Instead of testing whether you are human, the site asks newcomers to wait a moment. After that you can usually browse normally.</p>
<p>There is nothing to solve. A small cookie remembers that you have waited; it holds no information about you. If the page keeps coming back, check that cookies are allowed for this site.</p>
</details>"""


def refused(why: str) -> str:
    return "Not allowed: {}.\nCrawlers may read /robots.txt.\n".format(why)


def waiting(seconds: int) -> str:
    """Continues by itself after ``seconds``."""
    about = "{} second{}".format(seconds, "" if seconds == 1 else "s")
    return (
        '<!doctype html><html lang="en"><head><meta charset="utf-8">'
        '<meta name="viewport" content="width=device-width,initial-scale=1"><meta name="robots" content="noindex">'
        '<meta http-equiv="refresh" content="{}"><title>One moment…</title><style>'.format(seconds)
        + _STYLE
        + "</style></head><body><main>"
        + _GATE.replace("DELAY", "{:.1f}".format(seconds - 0.9))
        + _BODY.replace("ABOUT", about).replace("SECONDS", str(seconds))
        + "</main></body></html>"
    )
