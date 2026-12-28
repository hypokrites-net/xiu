//! The sites that Xiu shows itself, in a tab. Every other web address belongs to the browser. A site is a host and
//! nothing more: `www.a.test` is not `a.test`, and another port is another site.
use url::{Host, Url};

/// The most sites in the list.
pub const MOST: usize = 32;
/// What is kept for a list without a site. No host is called so.
const NONE: &str = "-";

/// The list begins empty: which sites Xiu asks is for the person at the window to say.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sites(Vec<String>);

/// Whether the text begins with a scheme. A `://` further on belongs to what is asked of the site.
fn has_scheme(text: &str) -> bool {
    let start = text.split_once("://").map(|(start, _)| start);
    start.is_some_and(|start| !start.contains(['/', '?', '#']))
}

/// The host that `text` names, alone or in an https address, as a connection would name it.
fn host(text: &str) -> Option<String> {
    let whole = match has_scheme(text) {
        true => text.to_owned(),
        false => format!("https://{text}"),
    };
    let url = plain(&whole)?;
    let host = url.host_str()?;
    // `1` is an address in numbers for a URL. Nobody means that.
    let numbers = matches!(url.host(), Some(Host::Ipv4(_)));
    (!numbers || whole.contains(&format!("//{host}"))).then(|| host.to_owned())
}

/// An https address on the usual port, without a name or a password in it.
fn plain(text: &str) -> Option<Url> {
    let (_, rest) = text.split_once("://")?;
    let place = rest.split(['/', '?', '#']).next()?;
    if text.len() > 2048 || text.contains('\\') || place.contains('@') {
        return None;
    }
    if text.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let url = Url::parse(text).ok()?;
    // A URL lets quotes and other signs stand in a host. No name of a computer has them, and the kept words end there.
    let sign = |b: u8| b.is_ascii_alphanumeric() || b"._-".contains(&b);
    let named = match url.host() {
        Some(Host::Domain(name)) => name.bytes().all(sign),
        host => matches!(host, Some(Host::Ipv4(_))),
    };
    (url.scheme() == "https" && url.port().is_none() && named).then_some(url)
}

impl Sites {
    /// The list as somebody types it, with commas or spaces between the hosts. An empty text is an empty list.
    pub fn typed(text: &str) -> Result<Self, &'static str> {
        let mut sites = Vec::new();
        let parts = text.split(|c: char| c == ',' || c.is_whitespace());
        for part in parts.filter(|part| !part.is_empty()) {
            let host = host(part).ok_or("Enter hosts such as demo.example.org")?;
            if !sites.contains(&host) {
                sites.push(host);
            }
        }
        if sites.len() > MOST {
            return Err("At most 32 sites");
        }
        // The registry's value has an end, too.
        if sites.iter().map(|host| host.len() + 1).sum::<usize>() > 2048 {
            return Err("These names are too long together");
        }
        Ok(Self(sites))
    }

    /// The words that are kept.
    pub fn words(&self) -> String {
        match self.0.is_empty() {
            true => NONE.into(),
            false => self.0.join(" "),
        }
    }

    /// The list that these words were kept for.
    pub fn from_words(words: &str) -> Option<Self> {
        if words == NONE {
            return Some(Self(Vec::new()));
        }
        Self::typed(words)
            .ok()
            .filter(|sites| sites.words() == words)
    }

    pub fn hosts(&self) -> &[String] {
        &self.0
    }

    /// The address if Xiu shows it itself.
    pub fn shows(&self, address: &str) -> Option<Url> {
        let url = plain(address)?;
        let host = url.host_str()?;
        self.0.iter().any(|site| site == host).then_some(url)
    }

    /// The same for what somebody typed, who may leave the `https://` out.
    pub fn shows_typed(&self, text: &str) -> Option<Url> {
        match has_scheme(text) {
            true => self.shows(text),
            false => self.shows(&format!("https://{text}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only the hosts in the list are Xiu's. Whatever only looks like one of them stays with the browser.
    #[test]
    fn a_site_is_its_host_and_nothing_that_looks_like_it() {
        assert!(
            Sites::default().hosts().is_empty(),
            "the first start asks no site"
        );
        assert!(
            Sites::default()
                .shows("https://demo.example.org/")
                .is_none()
        );
        let sites = Sites::typed("demo.example.org").unwrap();
        for yes in [
            "https://demo.example.org",
            "https://demo.example.org/builds.html?a=b#c",
            "https://DEMO.example.org:443/",
            "https://demo.example.org/@ada?to=b@c.test",
        ] {
            assert!(sites.shows(yes).is_some(), "{yes}");
        }
        for typed in [
            "demo.example.org",
            "demo.example.org/builds.html",
            "demo.example.org/?u=https://a.test",
        ] {
            let url = sites.shows_typed(typed).unwrap();
            assert!(url.as_str().starts_with("https://demo.example.org/"));
            assert!(sites.shows(typed).is_none(), "not an address by itself");
        }
        for no in [
            "http://demo.example.org/",
            "https://demo.example.org:8443/",
            "https://demo.example.org.evil.test/",
            "https://demo.example.org@evil.test/",
            "https://ada:key@demo.example.org/",
            "https://evil.test/demo.example.org",
            "https://evil.test\\demo.example.org",
            "https://example.org/",
            "https://www.demo.example.org/",
            "https://demo.example.org/a b",
            "ssh://demo.example.org",
            "file://demo.example.org/a",
            "demo.example.org:22",
            "",
        ] {
            assert!(sites.shows_typed(no).is_none(), "{no}");
        }
    }

    /// Hosts are added and removed as text. An emptied list is kept as one.
    #[test]
    fn the_list_is_typed_and_kept() {
        let sites = Sites::typed("a.test, https://B.test/page,,a.test 10.0.0.2").unwrap();
        assert_eq!(sites.hosts(), ["a.test", "b.test", "10.0.0.2"]);
        assert_eq!(sites.words(), "a.test b.test 10.0.0.2");
        assert_eq!(Sites::from_words(&sites.words()), Some(sites));
        let none = Sites::typed(" ").unwrap();
        assert!(none.hosts().is_empty());
        assert_eq!(Sites::from_words(&none.words()), Some(none));
        // Letters of other scripts are seen as what a connection names, not as what they look like.
        let other = Sites::typed("dem\u{43e}.example.org").unwrap();
        assert!(other.hosts()[0].starts_with("xn--"));
        for bad in [
            "http://a.test",
            "a.test:8443",
            "ada@a.test",
            "1",
            "[::1]",
            "a\"b",
            "a.test\\b",
        ] {
            assert!(Sites::typed(bad).is_err(), "{bad}");
        }
        let many: Vec<_> = (0..=MOST).map(|n| format!("a{n}.test")).collect();
        assert!(Sites::typed(&many.join(",")).is_err());
        for words in ["", "A.test", "a.test\nx = 1", "a.test,b.test", "a.test\""] {
            assert_eq!(Sites::from_words(words), None, "{words:?}");
        }
    }
}
