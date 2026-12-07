//! Which links point to a network's picture and video servers. Links come in messages from
//! anyone: they are parsed as URLs (never matched as text, which `?`, `#` or `@` would fool)
//! and only `https` to a known host is let through.

/// The host of an `https://` link (lowercase), when it names a domain with no user, password
/// or port of its own.
pub(crate) fn https_host(url: &str) -> Option<String> {
    let u = reqwest::Url::parse(url).ok()?;
    if u.scheme() != "https" || !u.username().is_empty() || u.password().is_some() || u.port().is_some() {
        return None;
    }
    u.domain().map(str::to_ascii_lowercase)
}

/// Whether `url` is an `https` link to one of `domains` or one of their subdomains.
pub(crate) fn on(url: &str, domains: &[&str]) -> bool {
    https_host(url).is_some_and(|h| domains.iter().any(|d| h == *d || h.strip_suffix(d).is_some_and(|rest| rest.ends_with('.'))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_real_host_counts() {
        let fb = ["fbcdn.net"];
        assert!(on("https://scontent.xx.fbcdn.net/v/a.jpg?x=1", &fb));
        assert!(on("https://fbcdn.net/a.jpg", &fb));
        assert!(on("https://SCONTENT.FBCDN.NET/a.jpg", &fb));
        for bad in [
            "https://evil.example?x.fbcdn.net/a.jpg",
            "https://evil.example#.fbcdn.net",
            "https://evil.example/.fbcdn.net",
            "https://x.fbcdn.net@evil.example/a.jpg",
            "https://user@x.fbcdn.net/a.jpg",
            "https://evilfbcdn.net/a.jpg",
            "https://x.fbcdn.net.evil.example/a.jpg",
            "https://x.fbcdn.net:8443/a.jpg",
            "http://x.fbcdn.net/a.jpg",
            "https://127.0.0.1/a.jpg",
            "x.fbcdn.net/a.jpg",
        ] {
            assert!(!on(bad, &fb), "{bad}");
        }
        assert_eq!(https_host("https://cdn.discordapp.com/a.png").as_deref(), Some("cdn.discordapp.com"));
        assert_eq!(https_host("https://evil.example#cdn.discordapp.com").as_deref(), Some("evil.example"));
    }
}
