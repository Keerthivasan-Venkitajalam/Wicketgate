//! The pages only the proxy shows, in the style of the waiting page.

pub use wicketgate_core::page::{BUSY, refused, waiting};

use wicketgate_core::page::shell;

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
    fn the_polite_crawling_page_says_what_it_is() {
        let p = crawl_politely();
        assert!(p.contains("robots.txt"));
        for absent in ["<script", "http://", "https://"] {
            assert!(!p.contains(absent), "{absent}");
        }
    }
}
